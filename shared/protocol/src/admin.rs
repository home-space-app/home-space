use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{AuthMethod, Patch, StorageUsage, UserId, auth::known_methods, redact::Redacted};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: UserId,
    pub username: String,
    pub is_admin: bool,
    pub external: bool,
    #[serde(default)]
    pub two_factor: bool,
    #[serde(default, deserialize_with = "known_methods")]
    pub factors: Vec<AuthMethod>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    pub disabled: bool,
    pub quota_bytes: Option<u64>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub delete_at: Option<OffsetDateTime>,
    pub usage: StorageUsage,
    pub devices: u32,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub last_seen_at: Option<OffsetDateTime>,
}

impl Account {
    pub fn active(&self) -> bool {
        !self.disabled
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateAccount {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub quota_bytes: Option<u64>,
}

impl fmt::Debug for CreateAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateAccount")
            .field("username", &self.username)
            .field("password", &Redacted)
            .field("is_admin", &self.is_admin)
            .field("quota_bytes", &self.quota_bytes)
            .finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAccount {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_admin: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub quota_bytes: Patch<u64>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetPassword {
    pub password: String,
}

impl fmt::Debug for SetPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetPassword")
            .field("password", &Redacted)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountDevice {
    pub id: uuid::Uuid,
    pub name: String,
    pub platform: String,
    #[serde(with = "time::serde::rfc3339")]
    pub last_seen_at: OffsetDateTime,
    pub signed_in: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_null_quota_removes_it_and_a_missing_one_keeps_it() {
        let remove: UpdateAccount = serde_json::from_str(r#"{"quota_bytes":null}"#).expect("json");
        assert_eq!(remove.quota_bytes, Patch::Clear);
        let keep: UpdateAccount = serde_json::from_str(r#"{"disabled":true}"#).expect("json");
        assert_eq!(keep.quota_bytes, Patch::Keep);
        assert_eq!(keep.disabled, Some(true));
    }

    #[test]
    fn removing_a_quota_is_sent_as_null() {
        let update = UpdateAccount {
            quota_bytes: Patch::Clear,
            ..UpdateAccount::default()
        };
        assert_eq!(
            serde_json::to_string(&update).expect("json"),
            r#"{"quota_bytes":null}"#
        );
    }
}
