use protocol::{FolderLock, ProtectionState, UnlockerKind};
use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{DbError, NodeId};

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct StoredUnlocker {
    pub id: Uuid,
    pub kind: UnlockerKind,
    pub name: Option<String>,
    pub credential_id: Option<Vec<u8>>,
    pub rp_id: Option<String>,
    pub prf_salt: Option<Vec<u8>>,
    pub wrapped_vault_key: Vec<u8>,
    pub created_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredVault {
    pub epoch: i32,
    pub unlockers: Vec<StoredUnlocker>,
}

#[derive(Clone, Copy, Debug)]
pub struct FolderKey<'a> {
    pub name: &'a str,
    pub credential_id: &'a [u8],
    pub rp_id: &'a str,
    pub prf_salt: &'a [u8],
}

#[derive(Clone, Copy, Debug)]
pub struct DeviceKey<'a> {
    pub name: &'a str,
    pub credential_id: &'a [u8],
    pub prf_salt: &'a [u8],
}

#[derive(Clone, Copy, Debug)]
pub enum UnlockerSource<'a> {
    SecurityKey(FolderKey<'a>),
    Device(DeviceKey<'a>),
    Recovery,
}

#[derive(Clone, Copy, Debug)]
pub struct NewUnlocker<'a> {
    pub id: Uuid,
    pub source: UnlockerSource<'a>,
    pub wrapped_vault_key: &'a [u8],
    pub epoch: i32,
}

#[derive(Clone, Debug)]
pub struct Rewrapped {
    pub id: Uuid,
    pub prf_salt: Option<Vec<u8>>,
    pub wrapped: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct StoredProtection {
    pub node_id: NodeId,
    pub lock: FolderLock,
    pub wrapped_secret: Vec<u8>,
    pub epoch: Option<i32>,
    pub recovery_wrapped_secret: Option<Vec<u8>>,
    pub kdf_salt: Option<Vec<u8>>,
    pub kdf_memory_kib: Option<i32>,
    pub kdf_iterations: Option<i32>,
    pub kdf_parallelism: Option<i32>,
    pub recipient: String,
    pub format: i32,
    pub state: ProtectionState,
    pub created_at: OffsetDateTime,
}

impl StoredProtection {
    pub fn kdf(&self) -> Option<StoredKdf> {
        Some(StoredKdf {
            salt: self.kdf_salt.clone()?,
            memory_kib: self.kdf_memory_kib?,
            iterations: self.kdf_iterations?,
            parallelism: self.kdf_parallelism?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredKdf {
    pub salt: Vec<u8>,
    pub memory_kib: i32,
    pub iterations: i32,
    pub parallelism: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct KeyLock<'a> {
    pub wrapped_secret: &'a [u8],
    pub epoch: i32,
    pub recipient: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub struct PasswordLock<'a> {
    pub wrapped_secret: &'a [u8],
    pub recovery_wrapped_secret: &'a [u8],
    pub kdf: &'a StoredKdf,
    pub recipient: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub struct NewPassword<'a> {
    pub wrapped_secret: &'a [u8],
    pub kdf: &'a StoredKdf,
    pub recovery_wrapped_secret: Option<&'a [u8]>,
}

#[derive(Clone, Copy, Debug)]
pub enum NewProtection<'a> {
    SecurityKey(KeyLock<'a>),
    Password(PasswordLock<'a>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProtectRefusal {
    #[error("not a folder of the user")]
    NotFound,
    #[error("a special folder or one holding it")]
    SpecialFolder,
    #[error("overlaps another protection")]
    Overlaps,
    #[error("the vault changed")]
    VaultChanged,
}

#[derive(Debug, thiserror::Error)]
pub enum ProtectError {
    #[error("folder not protected: {0}")]
    Refused(#[from] ProtectRefusal),
    #[error(transparent)]
    Db(#[from] DbError),
}

impl From<sqlx::Error> for ProtectError {
    fn from(err: sqlx::Error) -> Self {
        Self::Db(err.into())
    }
}
