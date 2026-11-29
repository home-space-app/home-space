//! Encryption keys: the security keys that open the user's vault, and its recovery key
//! (`docs/todo/protected-folders.md`), for the Account screen.
//!
//! Talking to the key is the app's: it implements [`SecurityKeys`] with the platform's FIDO2
//! library (yubikit on Android) and shows what the user has to do. The phone itself can be an
//! encryption key too, with a key in its secure hardware that answers after a fingerprint or
//! face check (feature `device_unlockers`); the same implementation reaches it. The calls here run on a
//! thread of their own and block on it, so the app's implementation may wait for a key to be
//! plugged in or tapped.

use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use client_core::protected::{
    FolderKey, ProtectedError, VaultProof, device_keys, enable_device_key, enable_folder_key,
    folder_keys, new_vault_recovery_key, recovery_unlocker, start_vault_with_recovery_key,
    with_vault,
};
use protocol::{AddUnlocker, UserId, Vault, features};
use uuid::Uuid;
use vault_core::{Authenticator, CredentialRef, PrfOutput, kdf::prf_salt_input};
use zeroize::Zeroizing;

use crate::{CoreClient, CoreError, off_ui_thread};

const KEY_CODE: &str = "security-key";
const VAULT_CODE: &str = "vault";
const NO_HOST: &str = "This server's address has no host name for a security key.";

/// Why no encryption key can be made when signed in by the IP address `address`.
fn ip_host(address: &str) -> String {
    format!(
        "Security keys need the server's name, not an IP address like {address}. \
         Sign in again with its name, such as localhost for 127.0.0.1."
    )
}
const OPEN_FIRST: &str = "Open your encryption keys with one of them or the recovery key first.";
const NO_KEYS: &str = "You have no encryption keys yet.";
const UNKNOWN_KEY: &str = "This encryption key is not registered any more. Reload and try again.";
/// The code of [`KeyFailure::PhoneKeyGone`], for the app to offer adding the phone again.
pub const PHONE_KEY_GONE_CODE: &str = "phone-key-gone";
const PHONE_KEY_GONE: &str = "This phone's encryption key no longer works: a fingerprint or face \
     was added or removed since. Remove this phone from your encryption keys and add it again.";
const KEYS_STARTED: &str = "Your encryption keys were set up on another device meanwhile, so the \
     recovery key you just saved does not open them. Close this and add this phone again.";
const PHONE_NOT_FIRST: &str =
    "Add a security key or a recovery key first: this phone opens your folders beside them.";

/// One of the user's encryption keys: a credential on a security key that opens the vault,
/// or a phone's key.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EncryptionKey {
    pub id: String,
    /// What the user called the key; a phone's name for a phone.
    pub name: String,
    pub added_at: SystemTime,
    /// The credential to ask the key for, with `rp_id`; for a phone, its key's name on it.
    pub credential_id: Vec<u8>,
    /// Empty for a phone.
    pub rp_id: String,
    /// Whether it is a phone's key, which only that phone can use.
    pub on_phone: bool,
}

/// The user's encryption keys and recovery key.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EncryptionKeys {
    pub keys: Vec<EncryptionKey>,
    /// When the recovery key was made; `None` without one.
    pub recovery_key_added_at: Option<SystemTime>,
    /// Whether the server takes a phone as an encryption key (`device_unlockers`).
    pub phones: bool,
}

/// How the user opens their encryption keys, to add another or make a recovery key.
#[derive(Clone, PartialEq, Eq, uniffi::Enum)]
pub enum VaultOpener {
    /// One of their encryption keys, by its id; [`SecurityKeys::hmac_secret`] is asked for it.
    Key { id: String },
    /// The recovery key, as typed.
    RecoveryKey { text: String },
}

impl std::fmt::Debug for VaultOpener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Key { id } => f.debug_struct("Key").field("id", id).finish(),
            Self::RecoveryKey { .. } => f.write_str("RecoveryKey"),
        }
    }
}

/// Why the app's security key call failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum KeyFailure {
    /// The user stopped it, or closed what asked for the key.
    #[error("cancelled")]
    Cancelled,
    /// Anything else, as the user reads it, such as a wrong PIN.
    #[error("{detail}")]
    Failed { detail: String },
    /// This phone's key is gone or no longer works, such as after a new fingerprint.
    #[error("{PHONE_KEY_GONE}")]
    PhoneKeyGone,
}

/// An encryption key or recovery key made on this phone, not sent to the server yet.
#[derive(uniffi::Object)]
pub struct PreparedUnlocker {
    /// What `POST /vault/unlockers` takes, in order: a first recovery key before the phone
    /// it was made for.
    requests: Vec<AddUnlocker>,
    recovery_key: Option<Zeroizing<String>>,
    /// The new vault a first recovery key opens, and its key, to add this phone to it.
    started: Option<(Vault, vault_core::VaultKey)>,
}

impl PreparedUnlocker {
    fn one(request: AddUnlocker, recovery_key: Option<Zeroizing<String>>) -> Self {
        Self {
            requests: vec![request],
            recovery_key,
            started: None,
        }
    }
}

impl std::fmt::Debug for PreparedUnlocker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedUnlocker")
            .field(
                "kinds",
                &self
                    .requests
                    .iter()
                    .map(|request| request.kind.as_str())
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl PreparedUnlocker {
    /// The new recovery key as the user writes it down, for a recovery key; shown only once.
    pub fn recovery_key(&self) -> Option<String> {
        self.recovery_key.as_ref().map(|key| key.to_string())
    }
}

/// The security keys and this phone's own key, as the app reaches them. Every call blocks
/// until the key answered.
#[uniffi::export(with_foreign)]
pub trait SecurityKeys: Send + Sync {
    /// The `hmac-secret` of the credential `credential_id` made for `rp_id`, for `salt`: 32
    /// bytes to send as they are (already turned into what a browser's PRF sends), with the
    /// PIN, so with user verification. Returns the 32-byte secret.
    fn hmac_secret(
        &self,
        credential_id: Vec<u8>,
        rp_id: String,
        salt: Vec<u8>,
    ) -> Result<Vec<u8>, KeyFailure>;

    /// Makes a credential with `hmac-secret` for `rp_id` on a key that holds none of
    /// `existing`, the user's other encryption keys: the new key. Returns its id.
    fn make_credential(&self, rp_id: String, existing: Vec<Vec<u8>>)
    -> Result<Vec<u8>, KeyFailure>;

    /// HMAC-SHA256 of `salt` with this phone's key `key_name`, after the phone checked the
    /// user's fingerprint or face: 32 bytes. [`KeyFailure::PhoneKeyGone`] when the key is not
    /// on this phone or no longer works.
    fn phone_secret(&self, key_name: Vec<u8>, salt: Vec<u8>) -> Result<Vec<u8>, KeyFailure>;

    /// Makes a new key in this phone's secure hardware that answers only right after a strong
    /// fingerprint or face check, and returns its name. Asks the user nothing.
    fn make_phone_key(&self) -> Result<Vec<u8>, KeyFailure>;
}

/// [`SecurityKeys`] as `vault-core` asks for them. It keeps the app's failure, which a
/// [`ProtectedError`] only carries as text, so a cancel stays a cancel.
pub(crate) struct Asked {
    keys: Arc<dyn SecurityKeys>,
    failure: Arc<Mutex<Option<KeyFailure>>>,
}

impl Asked {
    pub(crate) fn new(keys: Arc<dyn SecurityKeys>) -> Self {
        Self {
            keys,
            failure: Arc::new(Mutex::new(None)),
        }
    }

    fn failed(&self, failure: KeyFailure) -> vault_core::Error {
        if let Ok(mut kept) = self.failure.lock() {
            *kept = Some(failure.clone());
        }
        vault_core::Error::Authenticator(Box::new(failure))
    }

    fn make_credential(
        &self,
        rp_id: &str,
        existing: &[FolderKey],
    ) -> Result<Vec<u8>, ProtectedError> {
        let existing = existing
            .iter()
            .map(|key| key.credential_id.clone())
            .collect();
        self.keys
            .make_credential(rp_id.to_owned(), existing)
            .map_err(|failure| self.failed(failure).into())
    }

    /// What failed: the app's own failure when it had one, otherwise `error`.
    pub(crate) fn error(&self, error: ProtectedError) -> CoreError {
        match self.failure.lock().ok().and_then(|mut kept| kept.take()) {
            Some(KeyFailure::Cancelled) => CoreError::Cancelled,
            Some(KeyFailure::Failed { detail }) => failed(KEY_CODE, detail),
            Some(KeyFailure::PhoneKeyGone) => {
                failed(PHONE_KEY_GONE_CODE, PHONE_KEY_GONE.to_owned())
            }
            None => failed(VAULT_CODE, error.to_string()),
        }
    }
}

impl Authenticator for Asked {
    fn prf(
        &mut self,
        credential: CredentialRef<'_>,
        input: &[u8; 32],
    ) -> vault_core::Result<PrfOutput> {
        let salt = prf_salt_input(input).to_vec();
        // A phone's key has no RP id; only a security key's credential has one.
        let answer = if credential.rp_id.is_empty() {
            self.keys
                .phone_secret(credential.credential_id.to_vec(), salt)
        } else {
            self.keys.hmac_secret(
                credential.credential_id.to_vec(),
                credential.rp_id.to_owned(),
                salt,
            )
        }
        .map_err(|failure| self.failed(failure))?;
        let secret: [u8; 32] = answer.try_into().map_err(|_| {
            self.failed(KeyFailure::Failed {
                detail: "The security key gave an answer of the wrong length.".to_owned(),
            })
        })?;
        Ok(PrfOutput::new(secret))
    }
}

#[uniffi::export]
impl CoreClient {
    /// The user's encryption keys and whether they have a recovery key.
    pub async fn encryption_keys(&self) -> Result<EncryptionKeys, CoreError> {
        let inner = self.inner.clone();
        let phones = inner.supports(features::DEVICE_UNLOCKERS);
        let vault = off_ui_thread(async move { inner.vault().await }).await?;
        Ok(vault
            .as_ref()
            .map(|vault| encryption_keys(vault, phones))
            .unwrap_or(EncryptionKeys {
                keys: Vec::new(),
                recovery_key_added_at: None,
                phones,
            }))
    }

    /// Prepares this phone as an encryption key called `name`, such as the phone's model:
    /// `opener` opens the user's encryption keys (a security key or the recovery key), then
    /// [`SecurityKeys::make_phone_key`] makes the phone's key and
    /// [`SecurityKeys::phone_secret`] is asked for it, with one fingerprint. Refused before the
    /// user has another encryption key or a recovery key. Nothing is sent yet:
    /// [`send_unlocker`](Self::send_unlocker) sends it.
    pub async fn prepare_phone_key(
        &self,
        name: String,
        opener: VaultOpener,
        keys: Arc<dyn SecurityKeys>,
    ) -> Result<Arc<PreparedUnlocker>, CoreError> {
        let name = crate::account::key_name(&name)?;
        let inner = self.inner.clone();
        off_ui_thread(async move {
            let vault = inner
                .vault()
                .await?
                .filter(|vault| !vault.unlockers.is_empty())
                .ok_or_else(|| failed(VAULT_CODE, PHONE_NOT_FIRST.to_owned()))?;
            let user = inner.me().await?.id;
            let request = blocking(move || {
                let mut asked = Asked::new(keys.clone());
                let mut adding = Asked {
                    keys,
                    failure: asked.failure.clone(),
                };
                let existing = folder_keys(&vault);
                open(&vault, user, &opener, &existing, &mut asked, |vault_key| {
                    let made = adding
                        .keys
                        .make_phone_key()
                        .map_err(|failure| ProtectedError::from(adding.failed(failure)))?;
                    enable_device_key(&mut adding, &vault, vault_key, user, &name, &made)
                })
                .map_err(|error| asked.error(error))
            })
            .await?;
            Ok(Arc::new(PreparedUnlocker::one(request, None)))
        })
        .await
    }

    /// Prepares the first recovery key, which starts the user's encryption keys, so that this
    /// phone can be added beside it with [`prepare_phone_key_after`](Self::prepare_phone_key_after):
    /// a phone never starts them, since losing it would lose every folder. Refused once the
    /// user has encryption keys. Asks no key, and nothing is sent yet;
    /// [`PreparedUnlocker::recovery_key`] is the key to show the user before the phone is asked.
    pub async fn prepare_first_recovery_key(&self) -> Result<Arc<PreparedUnlocker>, CoreError> {
        let inner = self.inner.clone();
        off_ui_thread(async move {
            if inner
                .vault()
                .await?
                .is_some_and(|vault| !vault.unlockers.is_empty())
            {
                return Err(failed(VAULT_CODE, OPEN_FIRST.to_owned()));
            }
            let user = inner.me().await?.id;
            let (vault, vault_key, request, key) = start_vault_with_recovery_key(user)
                .map_err(|error| failed(VAULT_CODE, error.to_string()))?;
            Ok(Arc::new(PreparedUnlocker {
                requests: vec![request],
                recovery_key: Some(key.to_display()),
                started: Some((vault, vault_key)),
            }))
        })
        .await
    }

    /// Prepares this phone as the encryption key `name` beside `recovery_key`, the first
    /// recovery key [`prepare_first_recovery_key`](Self::prepare_first_recovery_key) made and
    /// the user saved: [`SecurityKeys::make_phone_key`] makes the phone's key and one
    /// fingerprint wraps the new vault's key for it. [`send_unlocker`](Self::send_unlocker)
    /// then sends both, the recovery key first.
    pub async fn prepare_phone_key_after(
        &self,
        name: String,
        recovery_key: Arc<PreparedUnlocker>,
        keys: Arc<dyn SecurityKeys>,
    ) -> Result<Arc<PreparedUnlocker>, CoreError> {
        let name = crate::account::key_name(&name)?;
        let inner = self.inner.clone();
        off_ui_thread(async move {
            // Another device may have set up the encryption keys meanwhile; only this recovery
            // key may be there, sent by an attempt that failed after it.
            let ours = |unlocker: &protocol::VaultUnlocker| {
                recovery_key.requests.iter().any(|request| {
                    request.kind == unlocker.kind
                        && request.wrapped_vault_key == unlocker.wrapped_vault_key
                })
            };
            if inner
                .vault()
                .await?
                .is_some_and(|vault| !vault.unlockers.iter().all(ours))
            {
                return Err(failed(VAULT_CODE, KEYS_STARTED.to_owned()));
            }
            let user = inner.me().await?.id;
            blocking(move || {
                let (vault, vault_key) = recovery_key
                    .started
                    .as_ref()
                    .ok_or_else(|| failed(VAULT_CODE, PHONE_NOT_FIRST.to_owned()))?;
                let mut asked = Asked::new(keys);
                let made = asked
                    .keys
                    .make_phone_key()
                    .map_err(|failure| asked.error(asked.failed(failure).into()))?;
                let phone = enable_device_key(&mut asked, vault, vault_key, user, &name, &made)
                    .map_err(|error| asked.error(error))?;
                let mut requests = recovery_key.requests.clone();
                requests.push(phone);
                Ok(Arc::new(PreparedUnlocker {
                    requests,
                    recovery_key: None,
                    started: None,
                }))
            })
            .await
        })
        .await
    }

    /// What new encryption keys are made for: the host name of the server's address. A
    /// security key makes no credential for an IP address, so signing in by one fails here,
    /// before the key is asked anything.
    pub fn encryption_key_site(&self) -> Result<String, CoreError> {
        match url::Url::parse(self.inner.base_url())
            .ok()
            .as_ref()
            .and_then(url::Url::host)
        {
            Some(url::Host::Domain(name)) => Ok(name.to_owned()),
            Some(address) => Err(failed(VAULT_CODE, ip_host(&address.to_string()))),
            None => Err(failed(VAULT_CODE, NO_HOST.to_owned())),
        }
    }

    /// Prepares a new encryption key called `name`: [`SecurityKeys::make_credential`] makes it,
    /// then [`SecurityKeys::hmac_secret`] is asked for it. With keys registered already,
    /// `opener` opens them first, so the new key opens the same folders. Nothing is sent yet:
    /// [`send_unlocker`](Self::send_unlocker) sends it, again after the user confirmed it is
    /// them, without asking the keys again.
    pub async fn prepare_encryption_key(
        &self,
        name: String,
        opener: Option<VaultOpener>,
        keys: Arc<dyn SecurityKeys>,
    ) -> Result<Arc<PreparedUnlocker>, CoreError> {
        let name = crate::account::key_name(&name)?;
        let rp_id = self.encryption_key_site()?;
        let inner = self.inner.clone();
        off_ui_thread(async move {
            let vault = inner.vault().await?;
            let user = inner.me().await?.id;
            let request = blocking(move || {
                let mut asked = Asked::new(keys.clone());
                let made = match (&vault, &opener) {
                    (Some(vault), Some(opener)) => {
                        let existing = folder_keys(vault);
                        let mut adding = Asked {
                            keys: keys.clone(),
                            failure: asked.failure.clone(),
                        };
                        open(vault, user, opener, &existing, &mut asked, |vault_key| {
                            let credential = adding.make_credential(&rp_id, &existing)?;
                            enable_folder_key(
                                &mut adding,
                                Some((vault, vault_key)),
                                user,
                                &name,
                                &credential,
                                &rp_id,
                            )
                        })
                    }
                    (Some(vault), None) if !vault.unlockers.is_empty() => {
                        return Err(failed(VAULT_CODE, OPEN_FIRST.to_owned()));
                    }
                    _ => asked.make_credential(&rp_id, &[]).and_then(|credential| {
                        let mut adding = Asked {
                            keys,
                            failure: asked.failure.clone(),
                        };
                        enable_folder_key(&mut adding, None, user, &name, &credential, &rp_id)
                    }),
                };
                made.map_err(|error| asked.error(error))
            })
            .await?;
            Ok(Arc::new(PreparedUnlocker::one(request, None)))
        })
        .await
    }

    /// Prepares a new recovery key, which replaces the one before, after `opener` opened the
    /// encryption keys. [`PreparedUnlocker::recovery_key`] is it as the user writes it down,
    /// to show once [`send_unlocker`](Self::send_unlocker) sent it.
    pub async fn prepare_recovery_key(
        &self,
        opener: VaultOpener,
        keys: Arc<dyn SecurityKeys>,
    ) -> Result<Arc<PreparedUnlocker>, CoreError> {
        let inner = self.inner.clone();
        off_ui_thread(async move {
            let vault = inner
                .vault()
                .await?
                .ok_or_else(|| failed(VAULT_CODE, NO_KEYS.to_owned()))?;
            let user = inner.me().await?.id;
            blocking(move || {
                let mut asked = Asked::new(keys);
                let existing = folder_keys(&vault);
                open(&vault, user, &opener, &existing, &mut asked, |vault_key| {
                    let (request, key) = new_vault_recovery_key(&vault, vault_key, user)?;
                    Ok(Arc::new(PreparedUnlocker::one(
                        request,
                        Some(key.to_display()),
                    )))
                })
                .map_err(|error| asked.error(error))
            })
            .await
        })
        .await
    }

    /// Sends an encryption key or recovery key [`prepare_encryption_key`](Self::prepare_encryption_key)
    /// or [`prepare_recovery_key`](Self::prepare_recovery_key) made. It may need the user to
    /// confirm it is them first ([`CoreError::ReauthenticationRequired`]); then send it again.
    /// A first recovery key and the phone after it go one after the other; sending the
    /// recovery key again replaces it with itself.
    pub async fn send_unlocker(&self, prepared: Arc<PreparedUnlocker>) -> Result<(), CoreError> {
        let inner = self.inner.clone();
        off_ui_thread(async move {
            for request in &prepared.requests {
                inner.add_unlocker(request).await?;
            }
            Ok::<_, CoreError>(())
        })
        .await?;
        Ok(())
    }

    /// Removes an encryption key or the recovery key. The server refuses the last one while
    /// folders are protected with them.
    pub async fn remove_encryption_key(&self, id: String) -> Result<(), CoreError> {
        let id = Uuid::parse_str(&id).map_err(|_| CoreError::InvalidId { id: id.clone() })?;
        let inner = self.inner.clone();
        off_ui_thread(async move { inner.remove_unlocker(id).await }).await?;
        Ok(())
    }

    /// The id of the recovery key, to remove it; `None` without one.
    pub async fn recovery_key_id(&self) -> Result<Option<String>, CoreError> {
        let inner = self.inner.clone();
        let vault = off_ui_thread(async move { inner.vault().await }).await?;
        Ok(vault
            .as_ref()
            .and_then(recovery_unlocker)
            .map(|unlocker| unlocker.id.to_string()))
    }
}

fn encryption_keys(vault: &Vault, phones: bool) -> EncryptionKeys {
    let added = |id: Uuid| {
        vault
            .unlockers
            .iter()
            .find(|unlocker| unlocker.id == id)
            .map_or(SystemTime::UNIX_EPOCH, |unlocker| {
                unlocker.created_at.into()
            })
    };
    EncryptionKeys {
        keys: folder_keys(vault)
            .into_iter()
            .chain(device_keys(vault))
            .map(|key| EncryptionKey {
                id: key.id.to_string(),
                added_at: added(key.id),
                name: key.name,
                credential_id: key.credential_id,
                rp_id: key.rp_id,
                on_phone: key.on_device,
            })
            .collect(),
        recovery_key_added_at: recovery_unlocker(vault).map(|unlocker| unlocker.created_at.into()),
        phones,
    }
}

/// Opens `vault` with `opener` and runs `action` with its key: one of `existing` or one of
/// the vault's phones' keys.
pub(crate) fn open<T>(
    vault: &Vault,
    user: UserId,
    opener: &VaultOpener,
    existing: &[FolderKey],
    asked: &mut Asked,
    action: impl FnOnce(&vault_core::VaultKey) -> Result<T, ProtectedError>,
) -> Result<T, ProtectedError> {
    let phones;
    let proof = match opener {
        VaultOpener::Key { id } => {
            phones = device_keys(vault);
            let key = existing
                .iter()
                .chain(&phones)
                .find(|key| key.id.to_string() == *id)
                .ok_or_else(|| ProtectedError::SecurityKey(UNKNOWN_KEY.to_owned()))?;
            VaultProof::Key { auth: asked, key }
        }
        VaultOpener::RecoveryKey { text } => VaultProof::RecoveryKey(text),
    };
    with_vault(vault, user, proof, action)
}

/// Runs `work`, which waits for the user's security key, on a thread that may block.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| failed(VAULT_CODE, err.to_string()))?
}

pub(crate) fn failed(code: &str, detail: String) -> CoreError {
    CoreError::Failed {
        code: code.to_owned(),
        detail,
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::tests::{signed_in, signed_in_by_name};

    /// A key that answers `SHA-256(credential || salt)`, and makes `new` as its credential.
    struct FakeKey {
        new: Vec<u8>,
        fail: Option<KeyFailure>,
        asked: Mutex<Vec<String>>,
    }

    impl FakeKey {
        fn new(new: &[u8]) -> Arc<Self> {
            Arc::new(Self {
                new: new.to_vec(),
                fail: None,
                asked: Mutex::new(Vec::new()),
            })
        }

        fn failing(failure: KeyFailure) -> Arc<Self> {
            Arc::new(Self {
                new: Vec::new(),
                fail: Some(failure),
                asked: Mutex::new(Vec::new()),
            })
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl SecurityKeys for FakeKey {
        fn hmac_secret(
            &self,
            credential_id: Vec<u8>,
            _rp_id: String,
            salt: Vec<u8>,
        ) -> Result<Vec<u8>, KeyFailure> {
            self.asked.lock().unwrap().push(format!(
                "secret {}",
                String::from_utf8_lossy(&credential_id)
            ));
            if let Some(failure) = &self.fail {
                return Err(failure.clone());
            }
            let mut hash = Sha256::new();
            hash.update(&credential_id);
            hash.update(&salt);
            Ok(hash.finalize().to_vec())
        }

        fn make_credential(
            &self,
            _rp_id: String,
            existing: Vec<Vec<u8>>,
        ) -> Result<Vec<u8>, KeyFailure> {
            self.asked
                .lock()
                .unwrap()
                .push(format!("make, not on {} keys", existing.len()));
            if let Some(failure) = &self.fail {
                return Err(failure.clone());
            }
            Ok(self.new.clone())
        }

        fn phone_secret(&self, key_name: Vec<u8>, salt: Vec<u8>) -> Result<Vec<u8>, KeyFailure> {
            self.asked.lock().unwrap().push(format!(
                "fingerprint {}",
                String::from_utf8_lossy(&key_name)
            ));
            if let Some(failure) = &self.fail {
                return Err(failure.clone());
            }
            let mut hash = Sha256::new();
            hash.update(b"phone");
            hash.update(&key_name);
            hash.update(&salt);
            Ok(hash.finalize().to_vec())
        }

        fn make_phone_key(&self) -> Result<Vec<u8>, KeyFailure> {
            self.asked.lock().unwrap().push("make phone key".to_owned());
            Ok(b"homespace-phone".to_vec())
        }
    }

    const UNLOCKER: &str = "00000000-0000-0000-0000-0000000000c1";

    async fn no_vault(server: &MockServer) {
        Mock::given(method("GET"))
            .and(path(protocol::paths::VAULT))
            .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
                "error": "not_found", "message": "no vault",
            })))
            .mount(server)
            .await;
    }

    async fn accept_unlockers(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path(protocol::paths::VAULT_UNLOCKERS))
            .respond_with(|request: &wiremock::Request| {
                let mut sent: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
                sent["id"] = UNLOCKER.into();
                sent["created_at"] = "2026-11-28T10:00:00Z".into();
                ResponseTemplate::new(200).set_body_json(sent)
            })
            .mount(server)
            .await;
    }

    async fn sent_unlocker(server: &MockServer) -> serde_json::Value {
        let requests = server.received_requests().await.unwrap();
        let sent = requests
            .iter()
            .rev()
            .find(|request| request.url.path() == protocol::paths::VAULT_UNLOCKERS)
            .expect("an unlocker was sent");
        serde_json::from_slice(&sent.body).unwrap()
    }

    /// The vault the server keeps once `unlocker` was added to a new one.
    async fn vault_with(server: &MockServer, unlocker: &serde_json::Value) {
        let mut unlocker = unlocker.clone();
        unlocker["id"] = UNLOCKER.into();
        unlocker["created_at"] = "2026-11-28T10:00:00Z".into();
        Mock::given(method("GET"))
            .and(path(protocol::paths::VAULT))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "epoch": 1, "unlockers": [unlocker],
            })))
            .mount(server)
            .await;
    }

    /// Registers the first key, `first`, and returns what the server was sent for it.
    async fn first_key() -> serde_json::Value {
        let server = MockServer::start().await;
        no_vault(&server).await;
        accept_unlockers(&server).await;
        let client = signed_in_by_name(&server).await;
        let key = FakeKey::new(b"first");
        let prepared = client
            .prepare_encryption_key("  YubiKey ".into(), None, key.clone())
            .await
            .unwrap();
        client.send_unlocker(prepared).await.unwrap();
        assert_eq!(key.asked(), ["make, not on 0 keys", "secret first"]);
        sent_unlocker(&server).await
    }

    #[tokio::test]
    async fn the_first_key_starts_the_vault() {
        let sent = first_key().await;
        assert_eq!(sent["kind"], "security_key");
        assert_eq!(sent["name"], "YubiKey");
        assert_eq!(sent["rp_id"], "localhost");
        assert_eq!(sent["epoch"], 1);
    }

    #[tokio::test]
    async fn another_key_opens_the_vault_with_one_first() {
        let first = first_key().await;
        let server = MockServer::start().await;
        vault_with(&server, &first).await;
        accept_unlockers(&server).await;
        let client = signed_in_by_name(&server).await;
        let key = FakeKey::new(b"second");
        let opener = VaultOpener::Key {
            id: UNLOCKER.into(),
        };
        let prepared = client
            .prepare_encryption_key("Spare".into(), Some(opener), key.clone())
            .await
            .unwrap();
        assert_eq!(prepared.recovery_key(), None);
        client.send_unlocker(prepared).await.unwrap();
        assert_eq!(
            key.asked(),
            ["secret first", "make, not on 1 keys", "secret second"]
        );
        assert_eq!(sent_unlocker(&server).await["name"], "Spare");

        let listed = client.encryption_keys().await.unwrap();
        assert_eq!(listed.keys.len(), 1);
        assert_eq!(listed.keys[0].name, "YubiKey");
        assert_eq!(listed.keys[0].credential_id, b"first");
        assert_eq!(listed.recovery_key_added_at, None);
    }

    #[tokio::test]
    async fn this_phone_is_added_with_a_key_and_then_opens_the_vault_alone() {
        let first = first_key().await;
        let server = MockServer::start().await;
        vault_with(&server, &first).await;
        accept_unlockers(&server).await;
        let client = signed_in_by_name(&server).await;
        let key = FakeKey::new(b"");
        let opener = VaultOpener::Key {
            id: UNLOCKER.into(),
        };
        let prepared = client
            .prepare_phone_key("Pixel 9 Pro XL".into(), opener, key.clone())
            .await
            .unwrap();
        client.send_unlocker(prepared).await.unwrap();
        assert_eq!(
            key.asked(),
            [
                "secret first",
                "make phone key",
                "fingerprint homespace-phone"
            ]
        );
        let mut phone = sent_unlocker(&server).await;
        assert_eq!(phone["kind"], "device");
        assert_eq!(phone["name"], "Pixel 9 Pro XL");
        assert!(phone.get("rp_id").is_none(), "{phone}");

        // The vault lists it; it opens the vault with one fingerprint and no security key.
        let phone_id = "00000000-0000-0000-0000-0000000000c2";
        phone["id"] = phone_id.into();
        phone["created_at"] = "2026-11-28T11:00:00Z".into();
        let mut key_one = first.clone();
        key_one["id"] = UNLOCKER.into();
        key_one["created_at"] = "2026-11-28T10:00:00Z".into();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(protocol::paths::VAULT))
            .and(wiremock::matchers::query_param("devices", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "epoch": 1, "unlockers": [key_one, phone],
            })))
            .mount(&server)
            .await;
        accept_unlockers(&server).await;
        let client = signed_in_by_name(&server).await;
        let listed = client.encryption_keys().await.unwrap();
        assert_eq!(listed.keys.len(), 2);
        assert!(listed.keys[1].on_phone);
        assert_eq!(listed.keys[1].credential_id, b"homespace-phone");
        let key = FakeKey::new(b"");
        let opener = VaultOpener::Key {
            id: phone_id.into(),
        };
        client
            .prepare_recovery_key(opener, key.clone())
            .await
            .unwrap();
        assert_eq!(key.asked(), ["fingerprint homespace-phone"]);
    }

    #[tokio::test]
    async fn a_phone_is_never_the_first_encryption_key_and_says_when_its_key_is_gone() {
        let server = MockServer::start().await;
        no_vault(&server).await;
        let client = signed_in_by_name(&server).await;
        let opener = VaultOpener::RecoveryKey { text: "x".into() };
        let err = client
            .prepare_phone_key("Pixel".into(), opener, FakeKey::new(b""))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), PHONE_NOT_FIRST);

        let first = first_key().await;
        let server = MockServer::start().await;
        vault_with(&server, &first).await;
        let client = signed_in_by_name(&server).await;
        let opener = VaultOpener::Key {
            id: UNLOCKER.into(),
        };
        let gone = client
            .prepare_phone_key(
                "Pixel".into(),
                opener,
                FakeKey::failing(KeyFailure::PhoneKeyGone),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&gone, CoreError::Failed { code, .. } if code == PHONE_KEY_GONE_CODE),
            "{gone:?}"
        );
    }

    #[tokio::test]
    async fn a_first_phone_comes_after_a_recovery_key_that_opens_the_vault_too() {
        let server = MockServer::start().await;
        no_vault(&server).await;
        accept_unlockers(&server).await;
        let client = signed_in_by_name(&server).await;
        let first = client.prepare_first_recovery_key().await.unwrap();
        let text = first.recovery_key().unwrap();
        let key = FakeKey::new(b"");
        let prepared = client
            .prepare_phone_key_after("Pixel".into(), first, key.clone())
            .await
            .unwrap();
        assert_eq!(prepared.recovery_key(), None);
        assert_eq!(
            key.asked(),
            ["make phone key", "fingerprint homespace-phone"]
        );
        client.send_unlocker(prepared).await.unwrap();
        let sent: Vec<serde_json::Value> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == protocol::paths::VAULT_UNLOCKERS)
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["kind"], "recovery");
        assert_eq!(sent[1]["kind"], "device");
        assert_eq!(sent[0]["epoch"], 1);
        assert_eq!(sent[1]["epoch"], 1);

        // Both open the vault the server then keeps.
        let unlockers: Vec<serde_json::Value> = sent
            .into_iter()
            .enumerate()
            .map(|(i, mut unlocker)| {
                unlocker["id"] = format!("00000000-0000-0000-0000-0000000000d{i}").into();
                unlocker["created_at"] = "2026-11-28T10:00:00Z".into();
                unlocker
            })
            .collect();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(protocol::paths::VAULT))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "epoch": 1, "unlockers": unlockers,
            })))
            .mount(&server)
            .await;
        let client = signed_in_by_name(&server).await;
        let key = FakeKey::new(b"");
        let phone = VaultOpener::Key {
            id: "00000000-0000-0000-0000-0000000000d1".into(),
        };
        client
            .prepare_recovery_key(phone, key.clone())
            .await
            .unwrap();
        assert_eq!(key.asked(), ["fingerprint homespace-phone"]);
        let recovery = VaultOpener::RecoveryKey { text };
        client
            .prepare_recovery_key(recovery, FakeKey::new(b""))
            .await
            .unwrap();
        // Set up already, they start no other vault.
        let err = client.prepare_first_recovery_key().await.unwrap_err();
        assert_eq!(err.to_string(), OPEN_FIRST);
    }

    #[tokio::test]
    async fn a_phone_after_its_recovery_key_tries_again_but_not_over_other_keys() {
        let server = MockServer::start().await;
        no_vault(&server).await;
        let client = signed_in_by_name(&server).await;
        let first = client.prepare_first_recovery_key().await.unwrap();

        // Only the recovery key reached the server: adding the phone again works.
        let mut recovery = serde_json::to_value(&first.requests[0]).unwrap();
        recovery["id"] = UNLOCKER.into();
        recovery["created_at"] = "2026-11-28T10:00:00Z".into();
        let server = MockServer::start().await;
        vault_with(&server, &recovery).await;
        let client = signed_in_by_name(&server).await;
        client
            .prepare_phone_key_after("Pixel".into(), first.clone(), FakeKey::new(b""))
            .await
            .unwrap();

        // Someone else's key is there: the saved recovery key would not open it.
        let other = first_key().await;
        let server = MockServer::start().await;
        vault_with(&server, &other).await;
        let client = signed_in_by_name(&server).await;
        let err = client
            .prepare_phone_key_after("Pixel".into(), first, FakeKey::new(b""))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), KEYS_STARTED);
    }

    #[tokio::test]
    async fn another_key_needs_the_vault_opened() {
        let first = first_key().await;
        let server = MockServer::start().await;
        vault_with(&server, &first).await;
        let client = signed_in_by_name(&server).await;
        let err = client
            .prepare_encryption_key("Spare".into(), None, FakeKey::new(b"second"))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), OPEN_FIRST);
    }

    #[tokio::test]
    async fn a_recovery_key_is_made_with_a_key_and_shown_once() {
        let first = first_key().await;
        let server = MockServer::start().await;
        vault_with(&server, &first).await;
        accept_unlockers(&server).await;
        let client = signed_in_by_name(&server).await;
        let opener = VaultOpener::Key {
            id: UNLOCKER.into(),
        };
        let prepared = client
            .prepare_recovery_key(opener, FakeKey::new(b""))
            .await
            .unwrap();
        let text = prepared.recovery_key().unwrap();
        client.send_unlocker(prepared).await.unwrap();
        assert!(vault_core::RecoveryKey::parse(&text).is_ok(), "{text}");
        let sent = sent_unlocker(&server).await;
        assert_eq!(sent["kind"], "recovery");
        assert_eq!(sent["epoch"], 1);
    }

    #[tokio::test]
    async fn a_key_that_does_not_hold_it_does_not_open_the_vault() {
        let mut first = first_key().await;
        // Another key answers for the same credential with another secret.
        first["credential_id"] = "b3RoZXI".into();
        let server = MockServer::start().await;
        vault_with(&server, &first).await;
        let client = signed_in_by_name(&server).await;
        let opener = VaultOpener::Key {
            id: UNLOCKER.into(),
        };
        let err = client
            .prepare_recovery_key(opener, FakeKey::new(b""))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), ProtectedError::KeyDoesNotOpen.to_string());
    }

    #[tokio::test]
    async fn the_apps_failure_is_what_fails() {
        let server = MockServer::start().await;
        no_vault(&server).await;
        let client = signed_in_by_name(&server).await;
        let cancelled = client
            .prepare_encryption_key("Key".into(), None, FakeKey::failing(KeyFailure::Cancelled))
            .await
            .unwrap_err();
        assert!(matches!(cancelled, CoreError::Cancelled), "{cancelled:?}");
        let wrong_pin = KeyFailure::Failed {
            detail: "Wrong PIN. 7 tries left.".into(),
        };
        let failed = client
            .prepare_encryption_key("Key".into(), None, FakeKey::failing(wrong_pin))
            .await
            .unwrap_err();
        assert_eq!(failed.to_string(), "Wrong PIN. 7 tries left.");
    }

    #[tokio::test]
    async fn an_ip_address_makes_no_encryption_key() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        let key = FakeKey::new(b"new");

        let err = client
            .prepare_encryption_key("YubiKey".into(), None, key.clone())
            .await
            .unwrap_err();

        assert!(
            err.to_string().contains("not an IP address like 127.0.0.1"),
            "{err}"
        );
        assert!(key.asked().is_empty());
    }
}
