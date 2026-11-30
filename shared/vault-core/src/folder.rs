use age::x25519::{Identity, Recipient};
use zeroize::{Zeroize, Zeroizing};

use crate::kdf::{Kek, hkdf_into, hkdf32};
use crate::names::{self, NodeKind};
use crate::secret::secret32;
use crate::vault::VaultKey;
use crate::wrap::{self, Purpose};
use crate::{Error, Internal, Result};

const NAME_KEY_INFO: &[u8] = b"home-space name key v1";
const AGE_IDENTITY_INFO: &[u8] = b"home-space age identity v1";
const AGE_SECRET_KEY_HRP: &str = "AGE-SECRET-KEY-";

secret32! {
    pub struct FolderSecret;
}

pub trait FolderWrappingKey {
    #[doc(hidden)]
    fn wrapping_bytes(&self) -> &[u8; 32];
}

impl FolderWrappingKey for VaultKey {
    fn wrapping_bytes(&self) -> &[u8; 32] {
        self.expose()
    }
}

impl FolderWrappingKey for Kek {
    fn wrapping_bytes(&self) -> &[u8; 32] {
        self.expose()
    }
}

impl FolderSecret {
    pub fn generate() -> Self {
        Self::random()
    }

    pub fn wrap(&self, key: &impl FolderWrappingKey, folder: &uuid::Uuid) -> Result<Vec<u8>> {
        wrap::wrap(
            key.wrapping_bytes(),
            self.expose(),
            Purpose::FolderSecret,
            folder,
        )
    }

    pub fn unwrap(
        key: &impl FolderWrappingKey,
        folder: &uuid::Uuid,
        wrapped: &[u8],
    ) -> Result<Self> {
        let mut bytes = wrap::unwrap(key.wrapping_bytes(), wrapped, Purpose::FolderSecret, folder)?;
        let secret = Self::from_bytes(bytes);
        bytes.zeroize();
        Ok(secret)
    }

    pub fn keys(&self) -> Result<FolderKeys> {
        let mut name_key = Zeroizing::new([0u8; 64]);
        hkdf_into(self.expose(), NAME_KEY_INFO, name_key.as_mut())?;
        let identity_bytes = Zeroizing::new(hkdf32(self.expose(), AGE_IDENTITY_INFO)?);
        let identity = identity_from_bytes(&identity_bytes)?;
        Ok(FolderKeys { name_key, identity })
    }

    pub fn recipient(&self) -> Result<Recipient> {
        self.keys().map(|keys| keys.recipient())
    }
}

fn identity_from_bytes(bytes: &[u8; 32]) -> Result<Identity> {
    let hrp = bech32::Hrp::parse_unchecked(AGE_SECRET_KEY_HRP);
    let lower = Zeroizing::new(age_core::primitives::bech32_encode(hrp, bytes));
    let encoded = Zeroizing::new(lower.to_uppercase());
    encoded
        .parse()
        .map_err(|_| Error::Internal(Internal::AgeIdentity))
}

pub struct FolderKeys {
    name_key: Zeroizing<[u8; 64]>,
    identity: Identity,
}

impl std::fmt::Debug for FolderKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FolderKeys(…)")
    }
}

impl FolderKeys {
    pub fn seal_name(&self, parent: &uuid::Uuid, kind: NodeKind, name: &str) -> Result<String> {
        names::seal(&self.name_key, parent, kind, name)
    }

    pub fn open_name(&self, parent: &uuid::Uuid, kind: NodeKind, sealed: &str) -> Result<String> {
        names::open(&self.name_key, parent, kind, sealed)
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn recipient(&self) -> Recipient {
        self.identity.to_public()
    }

    pub fn check_recipient(&self, listed: &str) -> Result<Recipient> {
        let ours = self.recipient();
        if ours.to_string() == listed.trim() {
            Ok(ours)
        } else {
            Err(Error::RecipientMismatch)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOLDER: uuid::Uuid = uuid::Uuid::from_bytes([3; 16]);

    #[test]
    fn wrap_round_trip_bound_to_folder() {
        let vault = VaultKey::generate();
        let secret = FolderSecret::generate();
        let wrapped = secret.wrap(&vault, &FOLDER).unwrap();
        let back = FolderSecret::unwrap(&vault, &FOLDER, &wrapped).unwrap();
        assert_eq!(back.expose(), secret.expose());
        assert!(FolderSecret::unwrap(&vault, &uuid::Uuid::nil(), &wrapped).is_err());
        assert!(FolderSecret::unwrap(&VaultKey::generate(), &FOLDER, &wrapped).is_err());
    }

    #[test]
    fn keys_are_deterministic() {
        let a = FolderSecret::from_bytes([4; 32]);
        let b = FolderSecret::from_bytes([4; 32]);
        assert_eq!(
            a.recipient().unwrap().to_string(),
            b.recipient().unwrap().to_string()
        );
        assert!(a.recipient().unwrap().to_string().starts_with("age1"));
        assert_ne!(
            a.recipient().unwrap().to_string(),
            FolderSecret::from_bytes([5; 32])
                .recipient()
                .unwrap()
                .to_string()
        );
        let sealed = a
            .keys()
            .unwrap()
            .seal_name(&FOLDER, NodeKind::File, "x")
            .unwrap();
        assert_eq!(
            b.keys()
                .unwrap()
                .open_name(&FOLDER, NodeKind::File, &sealed)
                .unwrap(),
            "x"
        );
    }

    #[test]
    fn recipient_check() {
        let keys = FolderSecret::generate().keys().unwrap();
        let listed = keys.recipient().to_string();
        assert!(keys.check_recipient(&listed).is_ok());
        let other = FolderSecret::generate().recipient().unwrap().to_string();
        assert!(matches!(
            keys.check_recipient(&other),
            Err(Error::RecipientMismatch)
        ));
    }
}
