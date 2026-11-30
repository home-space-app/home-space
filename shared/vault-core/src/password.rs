use argon2::{Algorithm, Argon2, Params, Version};
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::folder::{FolderKeys, FolderSecret};
use crate::kdf::{Kek, hkdf32};
use crate::recovery::RecoveryKey;
use crate::{Error, Internal, Result};

const PASSWORD_KEK_INFO: &[u8] = b"home-space password kek v1";
const FOLDER_RECOVERY_KEK_INFO: &[u8] = b"home-space folder recovery kek v1";

pub const SALT_LEN: usize = 16;
pub const DEFAULT_MEMORY_KIB: u32 = 64 * 1024;
pub const DEFAULT_ITERATIONS: u32 = 3;
pub const DEFAULT_PARALLELISM: u32 = 1;
pub const MIN_MEMORY_KIB: u32 = 19 * 1024;
pub const MAX_MEMORY_KIB: u32 = 256 * 1024;
pub const MIN_ITERATIONS: u32 = 2;
pub const MAX_ITERATIONS: u32 = 10;
pub const MAX_PARALLELISM: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PasswordKdf {
    pub salt: [u8; SALT_LEN],
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

impl PasswordKdf {
    pub fn generate() -> Self {
        let mut salt = [0u8; SALT_LEN];
        rand::fill(&mut salt);
        Self {
            salt,
            memory_kib: DEFAULT_MEMORY_KIB,
            iterations: DEFAULT_ITERATIONS,
            parallelism: DEFAULT_PARALLELISM,
        }
    }

    pub fn check(&self) -> Result<()> {
        let within = (MIN_MEMORY_KIB..=MAX_MEMORY_KIB).contains(&self.memory_kib)
            && (MIN_ITERATIONS..=MAX_ITERATIONS).contains(&self.iterations)
            && (1..=MAX_PARALLELISM).contains(&self.parallelism);
        if within {
            Ok(())
        } else {
            Err(Error::PasswordParams)
        }
    }

    fn argon2(&self) -> Result<Argon2<'static>> {
        self.check()?;
        let params = Params::new(self.memory_kib, self.iterations, self.parallelism, Some(32))
            .map_err(|_| Error::PasswordParams)?;
        Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
    }
}

impl Kek {
    pub fn from_password(password: &str, kdf: &PasswordKdf) -> Result<Self> {
        let normalized = Zeroizing::new(password.nfc().collect::<String>());
        let mut stretched = Zeroizing::new([0u8; 32]);
        kdf.argon2()?
            .hash_password_into(normalized.as_bytes(), &kdf.salt, stretched.as_mut())
            .map_err(|_| Error::Internal(Internal::KeyDerivation))?;
        hkdf32(stretched.as_ref(), PASSWORD_KEK_INFO).map(Self::from_bytes)
    }

    pub fn from_folder_recovery(recovery: &RecoveryKey) -> Result<Self> {
        hkdf32(recovery.expose(), FOLDER_RECOVERY_KEK_INFO).map(Self::from_bytes)
    }
}

#[derive(Debug)]
pub struct PasswordWrap {
    pub kdf: PasswordKdf,
    pub wrapped_secret: Vec<u8>,
    pub recovery_wrapped_secret: Vec<u8>,
}

#[derive(Debug)]
pub struct NewPasswordFolder {
    pub wrap: PasswordWrap,
    pub recipient: String,
    pub recovery_key: RecoveryKey,
    pub keys: FolderKeys,
}

#[derive(Clone, Copy, Debug)]
pub enum PasswordUnlock<'a> {
    Password {
        password: &'a str,
        kdf: &'a PasswordKdf,
        wrapped_secret: &'a [u8],
    },
    Recovery {
        key: &'a RecoveryKey,
        recovery_wrapped_secret: &'a [u8],
    },
}

pub fn protect_with_password(password: &str, folder: &uuid::Uuid) -> Result<NewPasswordFolder> {
    protect(password, PasswordKdf::generate(), folder)
}

fn protect(password: &str, kdf: PasswordKdf, folder: &uuid::Uuid) -> Result<NewPasswordFolder> {
    let secret = FolderSecret::generate();
    let recovery_key = RecoveryKey::generate();
    let keys = secret.keys()?;
    Ok(NewPasswordFolder {
        wrap: PasswordWrap {
            kdf,
            wrapped_secret: secret.wrap(&Kek::from_password(password, &kdf)?, folder)?,
            recovery_wrapped_secret: secret
                .wrap(&Kek::from_folder_recovery(&recovery_key)?, folder)?,
        },
        recipient: keys.recipient().to_string(),
        recovery_key,
        keys,
    })
}

pub fn unlock_with_password(
    unlock: PasswordUnlock<'_>,
    folder: &uuid::Uuid,
    recipient: &str,
) -> Result<FolderKeys> {
    let keys = open_secret(unlock, folder)?.keys()?;
    keys.check_recipient(recipient)?;
    Ok(keys)
}

#[derive(Debug)]
pub struct PasswordChange {
    pub kdf: PasswordKdf,
    pub wrapped_secret: Vec<u8>,
    pub recovery: Option<NewRecoveryKey>,
}

#[derive(Debug)]
pub struct NewRecoveryKey {
    pub key: RecoveryKey,
    pub recovery_wrapped_secret: Vec<u8>,
}

pub fn change_password(
    unlock: PasswordUnlock<'_>,
    new_password: &str,
    folder: &uuid::Uuid,
    recipient: &str,
) -> Result<PasswordChange> {
    rewrap(
        unlock,
        new_password,
        PasswordKdf::generate(),
        folder,
        recipient,
    )
}

fn rewrap(
    unlock: PasswordUnlock<'_>,
    new_password: &str,
    kdf: PasswordKdf,
    folder: &uuid::Uuid,
    recipient: &str,
) -> Result<PasswordChange> {
    let secret = open_secret(unlock, folder)?;
    secret.keys()?.check_recipient(recipient)?;
    let wrapped_secret = secret.wrap(&Kek::from_password(new_password, &kdf)?, folder)?;
    let recovery = match unlock {
        PasswordUnlock::Password { .. } => None,
        PasswordUnlock::Recovery { .. } => {
            let key = RecoveryKey::generate();
            let recovery_wrapped_secret = secret.wrap(&Kek::from_folder_recovery(&key)?, folder)?;
            Some(NewRecoveryKey {
                key,
                recovery_wrapped_secret,
            })
        }
    };
    Ok(PasswordChange {
        kdf,
        wrapped_secret,
        recovery,
    })
}

fn open_secret(unlock: PasswordUnlock<'_>, folder: &uuid::Uuid) -> Result<FolderSecret> {
    match unlock {
        PasswordUnlock::Password {
            password,
            kdf,
            wrapped_secret,
        } => FolderSecret::unwrap(&Kek::from_password(password, kdf)?, folder, wrapped_secret),
        PasswordUnlock::Recovery {
            key,
            recovery_wrapped_secret,
        } => FolderSecret::unwrap(
            &Kek::from_folder_recovery(key)?,
            folder,
            recovery_wrapped_secret,
        ),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::NodeKind;

    const FOLDER: uuid::Uuid = uuid::Uuid::from_bytes([6; 16]);

    pub(crate) fn cheap(salt: [u8; SALT_LEN]) -> PasswordKdf {
        PasswordKdf {
            salt,
            memory_kib: MIN_MEMORY_KIB,
            iterations: MIN_ITERATIONS,
            parallelism: 1,
        }
    }

    fn protect_cheaply(password: &str) -> NewPasswordFolder {
        protect(password, cheap([1; SALT_LEN]), &FOLDER).unwrap()
    }

    fn by_password<'a>(folder: &'a NewPasswordFolder, password: &'a str) -> PasswordUnlock<'a> {
        PasswordUnlock::Password {
            password,
            kdf: &folder.wrap.kdf,
            wrapped_secret: &folder.wrap.wrapped_secret,
        }
    }

    #[test]
    fn the_password_opens_the_folder_and_its_names() {
        let folder = protect_cheaply("correct horse");
        let sealed = folder
            .keys
            .seal_name(&FOLDER, NodeKind::File, "tax.pdf")
            .unwrap();
        let keys = unlock_with_password(
            by_password(&folder, "correct horse"),
            &FOLDER,
            &folder.recipient,
        )
        .unwrap();
        assert_eq!(
            keys.open_name(&FOLDER, NodeKind::File, &sealed).unwrap(),
            "tax.pdf"
        );
    }

    #[test]
    fn a_wrong_password_does_not_unwrap() {
        let folder = protect_cheaply("correct horse");
        let unlocked = unlock_with_password(
            by_password(&folder, "wrong horse"),
            &FOLDER,
            &folder.recipient,
        );
        assert!(matches!(unlocked, Err(Error::Unwrap)));
    }

    #[test]
    fn the_password_is_normalized() {
        let folder = protect_cheaply("caf\u{e9}");
        let decomposed = by_password(&folder, "cafe\u{301}");
        assert!(unlock_with_password(decomposed, &FOLDER, &folder.recipient).is_ok());
    }

    #[test]
    fn the_recovery_key_opens_the_folder() {
        let folder = protect_cheaply("correct horse");
        let unlock = PasswordUnlock::Recovery {
            key: &folder.recovery_key,
            recovery_wrapped_secret: &folder.wrap.recovery_wrapped_secret,
        };
        assert!(unlock_with_password(unlock, &FOLDER, &folder.recipient).is_ok());
    }

    #[test]
    fn a_swapped_recipient_is_caught() {
        let folder = protect_cheaply("correct horse");
        let other = FolderSecret::generate().recipient().unwrap().to_string();
        let unlocked = unlock_with_password(by_password(&folder, "correct horse"), &FOLDER, &other);
        assert!(matches!(unlocked, Err(Error::RecipientMismatch)));
    }

    #[test]
    fn changing_the_password_keeps_the_recovery_key() {
        let folder = protect_cheaply("correct horse");
        let change = rewrap(
            by_password(&folder, "correct horse"),
            "battery staple",
            cheap([2; SALT_LEN]),
            &FOLDER,
            &folder.recipient,
        )
        .unwrap();
        assert!(change.recovery.is_none());
        let unlock = PasswordUnlock::Password {
            password: "battery staple",
            kdf: &change.kdf,
            wrapped_secret: &change.wrapped_secret,
        };
        assert!(unlock_with_password(unlock, &FOLDER, &folder.recipient).is_ok());
        assert_ne!(change.kdf.salt, folder.wrap.kdf.salt);
    }

    #[test]
    fn resetting_with_the_recovery_key_replaces_it() {
        let folder = protect_cheaply("correct horse");
        let unlock = PasswordUnlock::Recovery {
            key: &folder.recovery_key,
            recovery_wrapped_secret: &folder.wrap.recovery_wrapped_secret,
        };
        let change = rewrap(
            unlock,
            "battery staple",
            cheap([2; SALT_LEN]),
            &FOLDER,
            &folder.recipient,
        )
        .unwrap();
        let recovery = change.recovery.unwrap();
        let unlock = PasswordUnlock::Recovery {
            key: &recovery.key,
            recovery_wrapped_secret: &recovery.recovery_wrapped_secret,
        };
        assert!(unlock_with_password(unlock, &FOLDER, &folder.recipient).is_ok());
    }

    #[test]
    fn parameters_out_of_bounds_are_refused() {
        let weak = PasswordKdf {
            memory_kib: 1024,
            ..cheap([0; SALT_LEN])
        };
        let costly = PasswordKdf {
            iterations: 100,
            ..cheap([0; SALT_LEN])
        };
        assert!(matches!(
            Kek::from_password("x", &weak),
            Err(Error::PasswordParams)
        ));
        assert!(matches!(costly.check(), Err(Error::PasswordParams)));
        assert!(PasswordKdf::generate().check().is_ok());
    }
}
