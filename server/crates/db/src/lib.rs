macro_rules! visible {
    ($alias:literal) => {
        concat!(
            $alias,
            ".trashed_at IS NULL AND NOT EXISTS \
             (SELECT 1 FROM user_folders uf WHERE uf.trash_id = ",
            $alias,
            ".id)"
        )
    };
}

macro_rules! node_columns {
    () => {
        "id, owner_id, parent_id, kind, name, size, sha256, mime, version, created_at, updated_at, \
         edited_on, blob_id"
    };
}

macro_rules! in_texts {
    (postgres, $param:literal) => {
        concat!("= ANY(", $param, ")")
    };
    (sqlite, $param:literal) => {
        concat!("IN (SELECT value FROM json_each(", $param, "))")
    };
}

macro_rules! in_protected_folder {
    (postgres, $alias:literal) => {
        concat!("in_protected_folder(", $alias, ".id)")
    };
    (sqlite, $alias:literal) => {
        concat!(
            "EXISTS (WITH RECURSIVE protected_up(id) AS ( \
                 SELECT start.parent_id FROM nodes start WHERE start.id = ",
            $alias,
            ".id \
                 UNION ALL \
                 SELECT above.parent_id FROM nodes above \
                 JOIN protected_up ON above.id = protected_up.id \
                 WHERE above.parent_id IS NOT NULL \
             ) SELECT 1 FROM protected_up \
             JOIN protected_folders protected ON protected.node_id = protected_up.id)"
        )
    };
}

macro_rules! name_order {
    ($column:literal) => {
        concat!($column, " COLLATE \"default\"")
    };
}

macro_rules! unprotected {
    ($backend:ident, $alias:literal) => {
        concat!("NOT ", in_protected_folder!($backend, $alias))
    };
}

#[cfg(test)]
extern crate self as db;

#[macro_use]
mod backend;
mod accounts;
mod blobs;
mod browser_logins;
mod changes;
mod devices;
mod disk_health;
mod duplicates;
mod error;
mod groups;
mod login_attempts;
mod login_codes;
mod models;
mod name_order;
mod nodes;
mod oidc;
mod params;
mod refresh_tokens;
pub mod replication;
#[cfg(test)]
mod schema_parity;
mod search;
mod second_factors;
mod secrets_keys;
mod server_alerts;
mod sessions;
mod shares;
mod storage;
mod tenants;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod transfers;
mod trash;
mod tx;
mod uploads;
mod users;
mod vaults;
mod versions;
mod webauthn;

pub use accounts::{Account, DeletedAccount};
pub use browser_logins::BrowserLogin;
pub use changes::{ChangeBatch, ChangesSince, NodeChange};
#[cfg(any(test, feature = "testing"))]
pub use db_macros::test;
pub use devices::{Device, NewDevice, TargetDevice};
pub use disk_health::{CollectorRecord, DiskCheck, StoredDisk};
pub use duplicates::OutdatedRow;
pub use error::DbError;
pub use groups::{GroupMember, StoredGroup};
pub use login_codes::LoginCode;
pub use models::{FileVersion, Node, PasswordSet, RefreshToken, User};
pub use nodes::{DeletedNodes, FOLDER_MIME, FileState, NewContent, NewNode, NodeProperties};
pub use oidc::OidcPending;
pub use protocol::{GroupId, NodeId, NodeKind, OnConflict, Patch, SharePermission, UserId};
pub use search::{ContentState, IndexedContent, PrefixQuery, RankedNode};
pub use second_factors::{PendingLogin, SecondFactorState, StoredTotp};
pub use secrets_keys::{SealedSecrets, SealedTotp, SecretsRotation};
pub use server_alerts::{AlertWrite, StoredAlert};
pub use sessions::{Authentication, Confirmation, LiveSession};
pub use shares::{
    NewShareLink, NewUserShare, OwnedShare, ReceivedShare, ShareGroup, ShareLink, ShareRecipient,
    ShareUpdate, SharedAccess, SharedRoot,
};
pub use storage::{DatabaseInfo, QuotaUsage, StorageUsage, UserStorage};
pub use tenants::{Tenant, TenantDomain, TenantId};
pub use transfers::{
    ExpiredTransfer, IncomingScope, NewTransfer, SubtreeNode, Transfer, TransferItem,
};
pub use trash::{LOST_AND_FOUND, SpecialFolders, TrashedNode};
pub use tx::Tx;
pub use uploads::{NewUpload, Upload};
pub use vaults::{
    DeviceKey, FolderKey, KeyLock, NewPassword, NewProtection, NewUnlocker, PasswordLock,
    ProtectError, ProtectRefusal, Rewrapped, StoredKdf, StoredProtection, StoredUnlocker,
    StoredVault, UnlockerSource,
};
pub use webauthn::{
    Ceremony, CeremonyKind, MAX_WEBAUTHN_CREDENTIALS, NewCeremony, NewCredential, StoredCredential,
};

use uuid::Uuid;

use crate::backend::{Backend, DbTx};

pub(crate) const DEVICE_SETTING: &str = "homespace.device_id";

#[derive(Clone, Debug)]
pub struct Db {
    backend: Backend,
    device: Option<Uuid>,
}

impl Db {
    pub async fn connect(database_url: &str) -> Result<Self, DbError> {
        Self::connect_with_password(database_url, None).await
    }

    pub async fn connect_with_password(
        database_url: &str,
        password: Option<&str>,
    ) -> Result<Self, DbError> {
        Ok(Self {
            backend: Backend::connect(database_url, password).await?,
            device: None,
        })
    }

    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn from_pool(pool: sqlx::PgPool) -> Self {
        Self {
            backend: Backend::Postgres(pool),
            device: None,
        }
    }

    #[must_use]
    pub fn on_device(&self, device: Option<Uuid>) -> Self {
        Self {
            backend: self.backend.clone(),
            device,
        }
    }

    pub(crate) async fn begin(&self) -> Result<DbTx, DbError> {
        DbTx::begin(&self.backend, self.device).await
    }

    pub async fn migrate(&self) -> Result<(), DbError> {
        self.backend.migrate().await
    }

    pub async fn ping(&self) -> Result<(), DbError> {
        on_backend!(self.backend.reader(), |pool| sqlx::query("SELECT 1")
            .execute(pool)
            .await
            .map(drop))?;
        Ok(())
    }
}
