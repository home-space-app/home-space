//! Encryption keys: the security keys that open the user's vault, and its recovery key
//! (`docs/todo/protected-folders.md`), for the Account screen.
//!
//! Talking to the key is the app's: it implements [`SecurityKeys`] with the platform's FIDO2
//! library (yubikit on Android) and shows what the user has to do. The calls here run on a
//! thread of their own and block on it, so the app's implementation may wait for a key to be
//! plugged in or tapped.

use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use client_core::protected::{
    FolderKey, ProtectedError, VaultProof, enable_folder_key, folder_keys, new_vault_recovery_key,
    recovery_unlocker, with_vault,
};
use protocol::{AddUnlocker, UserId, Vault};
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

/// One of the user's encryption keys: a credential on a security key that opens the vault.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EncryptionKey {
    pub id: String,
    /// What the user called the key.
    pub name: String,
    pub added_at: SystemTime,
    /// The credential to ask the key for, with `rp_id`.
    pub credential_id: Vec<u8>,
    pub rp_id: String,
}

/// The user's encryption keys and recovery key.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EncryptionKeys {
    pub keys: Vec<EncryptionKey>,
    /// When the recovery key was made; `None` without one.
    pub recovery_key_added_at: Option<SystemTime>,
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
}

/// An encryption key or recovery key made on this phone, not sent to the server yet.
#[derive(uniffi::Object)]
pub struct PreparedUnlocker {
    request: AddUnlocker,
    recovery_key: Option<Zeroizing<String>>,
}

impl std::fmt::Debug for PreparedUnlocker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedUnlocker")
            .field("kind", &self.request.kind)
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

/// The security keys, as the app reaches them. Both calls block until the key answered.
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
        let answer = self
            .keys
            .hmac_secret(
                credential.credential_id.to_vec(),
                credential.rp_id.to_owned(),
                salt,
            )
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
        let vault = off_ui_thread(async move { inner.vault().await }).await?;
        Ok(vault
            .as_ref()
            .map(encryption_keys)
            .unwrap_or(EncryptionKeys {
                keys: Vec::new(),
                recovery_key_added_at: None,
            }))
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
            Ok(Arc::new(PreparedUnlocker {
                request,
                recovery_key: None,
            }))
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
                    Ok(Arc::new(PreparedUnlocker {
                        request,
                        recovery_key: Some(key.to_display()),
                    }))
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
    pub async fn send_unlocker(&self, prepared: Arc<PreparedUnlocker>) -> Result<(), CoreError> {
        let inner = self.inner.clone();
        off_ui_thread(async move { inner.add_unlocker(&prepared.request).await }).await?;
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

fn encryption_keys(vault: &Vault) -> EncryptionKeys {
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
            .map(|key| EncryptionKey {
                id: key.id.to_string(),
                added_at: added(key.id),
                name: key.name,
                credential_id: key.credential_id,
                rp_id: key.rp_id,
            })
            .collect(),
        recovery_key_added_at: recovery_unlocker(vault).map(|unlocker| unlocker.created_at.into()),
    }
}

/// Opens `vault` with `opener` and runs `action` with its key.
pub(crate) fn open<T>(
    vault: &Vault,
    user: UserId,
    opener: &VaultOpener,
    existing: &[FolderKey],
    asked: &mut Asked,
    action: impl FnOnce(&vault_core::VaultKey) -> Result<T, ProtectedError>,
) -> Result<T, ProtectedError> {
    let proof = match opener {
        VaultOpener::Key { id } => {
            let key = existing
                .iter()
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
