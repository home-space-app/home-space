use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{NodeId, encoding::Base64Url};

pub const WRAPPED_LEN: usize = 73;
pub const PRF_SALT_LEN: usize = 32;
pub const MAX_CREDENTIAL_ID_LEN: usize = 1023;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
pub enum UnlockerKind {
    SecurityKey,
    Recovery,
    Device,
}

impl UnlockerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SecurityKey => "security_key",
            Self::Recovery => "recovery",
            Self::Device => "device",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultUnlocker {
    pub id: Uuid,
    pub kind: UnlockerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<Base64Url>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rp_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prf_salt: Option<Base64Url>,
    pub wrapped_vault_key: Base64Url,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vault {
    pub epoch: i32,
    pub unlockers: Vec<VaultUnlocker>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VaultQuery {
    #[serde(default)]
    pub devices: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AddUnlocker {
    pub kind: UnlockerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<Base64Url>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rp_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prf_salt: Option<Base64Url>,
    pub wrapped_vault_key: Base64Url,
    pub epoch: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RewrappedUnlocker {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prf_salt: Option<Base64Url>,
    pub wrapped_vault_key: Base64Url,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RewrappedFolder {
    pub node_id: NodeId,
    pub wrapped_secret: Base64Url,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RotateVault {
    pub epoch: i32,
    pub unlockers: Vec<RewrappedUnlocker>,
    #[serde(default)]
    pub folders: Vec<RewrappedFolder>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
pub enum FolderLock {
    SecurityKey,
    Password,
}

impl FolderLock {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SecurityKey => "security_key",
            Self::Password => "password",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
pub enum ProtectionState {
    Protecting,
    Protected,
    Unprotecting,
}

impl ProtectionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Protecting => "protecting",
            Self::Protected => "protected",
            Self::Unprotecting => "unprotecting",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasswordKdf {
    pub salt: Base64Url,
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

pub const PASSWORD_SALT_LEN: usize = 16;
pub const PASSWORD_MEMORY_KIB: std::ops::RangeInclusive<u32> = 19 * 1024..=256 * 1024;
pub const PASSWORD_ITERATIONS: std::ops::RangeInclusive<u32> = 2..=10;
pub const PASSWORD_PARALLELISM: std::ops::RangeInclusive<u32> = 1..=4;

impl PasswordKdf {
    pub fn is_valid(&self) -> bool {
        self.salt.len() == PASSWORD_SALT_LEN
            && PASSWORD_MEMORY_KIB.contains(&self.memory_kib)
            && PASSWORD_ITERATIONS.contains(&self.iterations)
            && PASSWORD_PARALLELISM.contains(&self.parallelism)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectedFolder {
    pub node_id: NodeId,
    pub lock: FolderLock,
    pub wrapped_secret: Base64Url,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdf: Option<PasswordKdf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_wrapped_secret: Option<Base64Url>,
    pub recipient: String,
    pub format: i32,
    pub state: ProtectionState,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProtectFolder {
    pub node_id: NodeId,
    pub lock: FolderLock,
    pub wrapped_secret: Base64Url,
    pub recipient: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdf: Option<PasswordKdf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_wrapped_secret: Option<Base64Url>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChangeFolderPassword {
    pub wrapped_secret: Base64Url,
    pub kdf: PasswordKdf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_wrapped_secret: Option<Base64Url>,
}

pub fn is_age_recipient(recipient: &str) -> bool {
    const CHARSET: &str = "qpzry9x8gf2tvdw0s3jn54khce6mua7l";
    recipient.len() == 62
        && recipient
            .strip_prefix("age1")
            .is_some_and(|data| data.chars().all(|c| CHARSET.contains(c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipients_are_checked_for_shape() {
        assert!(is_age_recipient(
            "age1fauk43xvke3myu0vg0syaflnwhlslwxd2504jfdjwejkjc50pcysgcf5gf"
        ));
        assert!(!is_age_recipient(
            "age1fauk43xvke3myu0vg0syaflnwhlslwxd2504jfdjwejkjc50pcysgcf5gb"
        ));
        assert!(!is_age_recipient("age1short"));
        assert!(!is_age_recipient(
            "AGE1FAUK43XVKE3MYU0VG0SYAFLNWHLSLWXD2504JFDJWEJKJC50PCYSGCF5GF"
        ));
    }
}
