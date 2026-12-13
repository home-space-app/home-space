use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{DiskHealthSummary, UserId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageUsage {
    pub files: u64,
    pub versions: u64,
    pub trash: u64,
}

impl StorageUsage {
    pub fn total(&self) -> u64 {
        self.files + self.versions + self.trash
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskSpace {
    pub total: u64,
    pub available: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Storage {
    pub usage: StorageUsage,
    pub disk: Option<DiskSpace>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserStorage {
    pub id: UserId,
    pub username: String,
    pub is_admin: bool,
    pub external: bool,
    pub usage: StorageUsage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskStatus {
    pub path: String,
    pub space: Option<DiskSpace>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OidcStatus {
    pub name: String,
    pub issuer: String,
    pub required_group: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerConfig {
    pub max_upload_bytes: u64,
    pub upload_chunk_bytes: u64,
    pub upload_expiry_hours: u64,
    #[serde(default)]
    pub transfer_ttl_hours: u64,
    #[serde(default)]
    pub max_transfer_bytes: Option<u64>,
    pub changes_retention_days: Option<i64>,
    #[serde(default)]
    pub user_deletion_delay_minutes: u64,
    pub password_login: bool,
    pub oidc: Option<OidcStatus>,
    pub access_ttl_secs: i64,
    pub refresh_ttl_secs: i64,
    #[serde(default)]
    pub secrets_key: bool,
    pub public_url: Option<String>,
    pub bind: String,
    #[serde(default)]
    pub published_port: Option<u16>,
    #[serde(default)]
    pub storage: StorageBackend,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageBackend {
    #[default]
    Local,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseStatus {
    pub version: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    pub migrations: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerStatus {
    pub version: String,
    #[serde(with = "time::serde::rfc3339")]
    pub started_at: OffsetDateTime,
    pub disk: DiskStatus,
    pub users: Vec<UserStorage>,
    pub config: ServerConfig,
    pub database: DatabaseStatus,
    /// Set when the server is one instance of a cluster (feature `cluster`).
    #[serde(default)]
    pub cluster: Option<ClusterStatus>,
    /// Set for the operator's administrators when the server checks its disks (feature
    /// `disk_health`).
    #[serde(default)]
    pub disk_health: Option<DiskHealthSummary>,
}

/// This instance and the others of its cluster, as this one knows them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClusterStatus {
    pub name: String,
    /// `primary` or `secondary`.
    pub role: String,
    pub epoch: i64,
    /// Whether this primary stopped taking writes: it is handing over, or was replaced.
    pub fenced: bool,
    /// The primary's last change; how far a secondary applied.
    pub head: Option<i64>,
    pub url: Option<String>,
    pub instances: Vec<ClusterInstance>,
}

/// Another instance, as the primary last heard from it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClusterInstance {
    pub name: String,
    pub url: Option<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub last_seen_at: Option<OffsetDateTime>,
    /// The last change it applied.
    pub applied_seq: Option<i64>,
    /// Files it has rows for but still copies.
    pub pending_blobs: Option<i64>,
    pub version: Option<String>,
}

impl ClusterStatus {
    /// How many changes `instance` has still to apply, when this instance is the primary.
    pub fn behind(&self, instance: &ClusterInstance) -> Option<i64> {
        match (self.role.as_str(), self.head, instance.applied_seq) {
            ("primary", Some(head), Some(applied)) => Some((head - applied).max(0)),
            _ => None,
        }
    }
}

impl ServerStatus {
    pub fn total_usage(&self) -> StorageUsage {
        self.users
            .iter()
            .fold(StorageUsage::default(), |sum, user| StorageUsage {
                files: sum.files + user.usage.files,
                versions: sum.versions + user.usage.versions,
                trash: sum.trash + user.usage.trash,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(files: u64, versions: u64, trash: u64) -> UserStorage {
        UserStorage {
            id: UserId(uuid::Uuid::nil()),
            username: "u".to_owned(),
            is_admin: false,
            external: false,
            usage: StorageUsage {
                files,
                versions,
                trash,
            },
        }
    }

    #[test]
    fn usage_total_adds_every_part() {
        assert_eq!(user(1, 2, 3).usage.total(), 6);
    }

    #[test]
    fn total_usage_sums_users_by_part() {
        let status = ServerStatus {
            version: "0.1.0".to_owned(),
            started_at: OffsetDateTime::UNIX_EPOCH,
            disk: DiskStatus {
                path: "/data".to_owned(),
                space: None,
            },
            users: vec![user(1, 2, 3), user(10, 20, 30)],
            config: ServerConfig {
                max_upload_bytes: 0,
                upload_chunk_bytes: 0,
                upload_expiry_hours: 0,
                transfer_ttl_hours: 0,
                max_transfer_bytes: None,
                changes_retention_days: None,
                user_deletion_delay_minutes: 10,
                password_login: true,
                oidc: None,
                access_ttl_secs: 0,
                refresh_ttl_secs: 0,
                secrets_key: false,
                public_url: None,
                bind: String::new(),
                published_port: None,
                storage: StorageBackend::Local,
            },
            cluster: None,
            disk_health: None,
            database: DatabaseStatus {
                version: String::new(),
                size_bytes: None,
                migrations: 0,
            },
        };
        assert_eq!(
            status.total_usage(),
            StorageUsage {
                files: 11,
                versions: 22,
                trash: 33
            }
        );
    }
}
