use zeroize::Zeroize;

use crate::Result;
use crate::authenticator::{Authenticator, CredentialRef};
use crate::folder::{FolderKeys, FolderSecret, FolderWrappingKey};
use crate::kdf::Kek;
use crate::recovery::RecoveryKey;
use crate::secret::secret32;
use crate::wrap::{self, Purpose};

secret32! {
    pub struct VaultKey;
}

impl VaultKey {
    pub fn generate() -> Self {
        Self::random()
    }

    pub fn wrap(&self, kek: &Kek, user: &uuid::Uuid) -> Result<Vec<u8>> {
        wrap::wrap(kek.expose(), self.expose(), Purpose::VaultKey, user)
    }

    pub fn unwrap(kek: &Kek, user: &uuid::Uuid, wrapped: &[u8]) -> Result<Self> {
        let mut bytes = wrap::unwrap(kek.expose(), wrapped, Purpose::VaultKey, user)?;
        let key = Self::from_bytes(bytes);
        bytes.zeroize();
        Ok(key)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Unlocker<'a> {
    SecurityKey {
        credential: CredentialRef<'a>,
        prf_salt: &'a [u8; 32],
        wrapped_vault_key: &'a [u8],
    },
    Recovery {
        key: &'a RecoveryKey,
        wrapped_vault_key: &'a [u8],
    },
}

#[derive(Debug)]
pub struct EnabledKey {
    pub prf_salt: [u8; 32],
    pub wrapped_vault_key: Vec<u8>,
}

pub fn enable_security_key(
    auth: &mut impl Authenticator,
    credential: CredentialRef<'_>,
    user: &uuid::Uuid,
    vault_key: &VaultKey,
) -> Result<EnabledKey> {
    let mut prf_salt = [0u8; 32];
    rand::fill(&mut prf_salt);
    let kek = Kek::from_prf(&auth.prf(credential, &prf_salt)?)?;
    Ok(EnabledKey {
        prf_salt,
        wrapped_vault_key: vault_key.wrap(&kek, user)?,
    })
}

pub fn enable_another_key(
    auth: &mut impl Authenticator,
    user: &uuid::Uuid,
    existing: Unlocker<'_>,
    new: CredentialRef<'_>,
) -> Result<EnabledKey> {
    let vault_key = open_vault(auth, user, existing)?;
    enable_security_key(auth, new, user, &vault_key)
}

pub fn wrap_for_recovery(
    recovery: &RecoveryKey,
    user: &uuid::Uuid,
    vault_key: &VaultKey,
) -> Result<Vec<u8>> {
    vault_key.wrap(&Kek::from_recovery(recovery)?, user)
}

pub fn with_vault_key<T>(
    auth: &mut impl Authenticator,
    user: &uuid::Uuid,
    unlocker: Unlocker<'_>,
    action: impl FnOnce(&VaultKey) -> Result<T>,
) -> Result<T> {
    action(&open_vault(auth, user, unlocker)?)
}

fn open_vault(
    auth: &mut impl Authenticator,
    user: &uuid::Uuid,
    unlocker: Unlocker<'_>,
) -> Result<VaultKey> {
    let (kek, wrapped) = match unlocker {
        Unlocker::SecurityKey {
            credential,
            prf_salt,
            wrapped_vault_key,
        } => (
            Kek::from_prf(&auth.prf(credential, prf_salt)?)?,
            wrapped_vault_key,
        ),
        Unlocker::Recovery {
            key,
            wrapped_vault_key,
        } => (Kek::from_recovery(key)?, wrapped_vault_key),
    };
    VaultKey::unwrap(&kek, user, wrapped)
}

#[derive(Clone, Copy, Debug)]
pub struct ProtectedFolder<'a> {
    pub node_id: &'a uuid::Uuid,
    pub wrapped_secret: &'a [u8],
    pub recipient: &'a str,
}

pub fn unlock_folder(
    auth: &mut impl Authenticator,
    user: &uuid::Uuid,
    unlocker: Unlocker<'_>,
    folder: ProtectedFolder<'_>,
) -> Result<FolderKeys> {
    with_vault_key(auth, user, unlocker, |vault_key| {
        open_folder(vault_key, folder)
    })
}

pub fn open_folder(vault_key: &VaultKey, folder: ProtectedFolder<'_>) -> Result<FolderKeys> {
    let keys = FolderSecret::unwrap(vault_key, folder.node_id, folder.wrapped_secret)?.keys()?;
    keys.check_recipient(folder.recipient)?;
    Ok(keys)
}

#[derive(Debug)]
pub struct NewFolder {
    pub wrapped_secret: Vec<u8>,
    pub recipient: String,
}

pub fn protect_with_vault_key<T>(
    vault_key: &VaultKey,
    folder: &uuid::Uuid,
    action: impl FnOnce(&FolderKeys) -> Result<T>,
) -> Result<(NewFolder, T)> {
    let secret = FolderSecret::generate();
    let keys = secret.keys()?;
    let new = NewFolder {
        wrapped_secret: secret.wrap(vault_key, folder)?,
        recipient: keys.recipient().to_string(),
    };
    drop(secret);
    let result = action(&keys)?;
    Ok((new, result))
}

pub fn rewrap_folder_secret(
    from: &impl FolderWrappingKey,
    to: &impl FolderWrappingKey,
    folder: &uuid::Uuid,
    wrapped: &[u8],
) -> Result<Vec<u8>> {
    FolderSecret::unwrap(from, folder, wrapped)?.wrap(to, folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NodeKind, SoftAuthenticator, content};

    const USER: uuid::Uuid = uuid::Uuid::from_bytes([1; 16]);
    const FOLDER: uuid::Uuid = uuid::Uuid::from_bytes([2; 16]);
    const RP: &str = "files.example.org";

    #[test]
    fn whole_flow_with_two_keys_and_recovery() {
        let mut auth = SoftAuthenticator::new();
        let id_a = auth.register(RP);
        let id_b = auth.register(RP);
        let a = CredentialRef {
            credential_id: &id_a,
            rp_id: RP,
        };
        let b = CredentialRef {
            credential_id: &id_b,
            rp_id: RP,
        };

        let vault_key = VaultKey::generate();
        let enabled_a = enable_security_key(&mut auth, a, &USER, &vault_key).unwrap();
        let (folder, sealed) = protect_with_vault_key(&vault_key, &FOLDER, |keys| {
            keys.seal_name(&FOLDER, NodeKind::File, "passport.pdf")
        })
        .unwrap();
        let recovery = RecoveryKey::generate();
        let wrapped_recovery = wrap_for_recovery(&recovery, &USER, &vault_key).unwrap();
        drop(vault_key);
        let unlocker_a = Unlocker::SecurityKey {
            credential: a,
            prf_salt: &enabled_a.prf_salt,
            wrapped_vault_key: &enabled_a.wrapped_vault_key,
        };

        auth.touches = 0;
        let enabled_b = enable_another_key(&mut auth, &USER, unlocker_a, b).unwrap();
        assert_eq!(auth.touches, 2);
        let unlocker_b = Unlocker::SecurityKey {
            credential: b,
            prf_salt: &enabled_b.prf_salt,
            wrapped_vault_key: &enabled_b.wrapped_vault_key,
        };

        let recipient: age::x25519::Recipient = folder.recipient.parse().unwrap();
        let blob = content::encrypt_bytes(&recipient, b"scan").unwrap();

        let listed = ProtectedFolder {
            node_id: &FOLDER,
            wrapped_secret: &folder.wrapped_secret,
            recipient: &folder.recipient,
        };
        for unlocker in [
            unlocker_a,
            unlocker_b,
            Unlocker::Recovery {
                key: &recovery,
                wrapped_vault_key: &wrapped_recovery,
            },
        ] {
            auth.touches = 0;
            let keys = unlock_folder(&mut auth, &USER, unlocker, listed).unwrap();
            let name = keys.open_name(&FOLDER, NodeKind::File, &sealed).unwrap();
            let plain = content::decrypt_bytes(keys.identity(), &blob).unwrap();
            assert_eq!(name, "passport.pdf");
            assert_eq!(plain, b"scan");
            assert!(auth.touches <= 1);
        }

        let other = FolderSecret::generate().recipient().unwrap().to_string();
        let swapped = ProtectedFolder {
            recipient: &other,
            ..listed
        };
        assert!(unlock_folder(&mut auth, &USER, unlocker_a, swapped).is_err());
    }

    #[test]
    fn rotation_rewraps_without_changing_the_recipient() {
        let old = VaultKey::generate();
        let (folder, ()) = protect_with_vault_key(&old, &FOLDER, |_| Ok(())).unwrap();
        let new = VaultKey::generate();
        let rewrapped = rewrap_folder_secret(&old, &new, &FOLDER, &folder.wrapped_secret).unwrap();
        let secret = FolderSecret::unwrap(&new, &FOLDER, &rewrapped).unwrap();
        assert_eq!(secret.recipient().unwrap().to_string(), folder.recipient);
        assert!(FolderSecret::unwrap(&old, &FOLDER, &rewrapped).is_err());
    }
}
