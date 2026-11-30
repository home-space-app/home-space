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
         edited_on"
    };
}

macro_rules! unprotected {
    ($alias:literal) => {
        concat!("NOT in_protected_folder(", $alias, ".id)")
    };
}

#[macro_use]
mod backend;
#[cfg(any(test, feature = "testing"))]
#[macro_use]
pub mod testing;
mod accounts;
mod browser_logins;
mod changes;
mod devices;
mod duplicates;
mod error;
mod login_attempts;
mod login_codes;
mod models;
mod nodes;
mod oidc;
mod params;
mod refresh_tokens;
mod search;
mod second_factors;
mod secrets_keys;
mod sessions;
mod shares;
mod storage;
mod tenants;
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
#[cfg(feature = "testing")]
pub use db_macros::test;
pub use devices::{Device, NewDevice, TargetDevice};
pub use duplicates::OutdatedRow;
pub use error::DbError;
pub use login_codes::LoginCode;
pub use models::{FileVersion, Node, PasswordSet, RefreshToken, User};
pub use nodes::{DeletedNodes, FOLDER_MIME, FileState, NewContent, NewNode, NodeProperties};
pub use oidc::OidcPending;
pub use protocol::{NodeId, NodeKind, OnConflict, Patch, SharePermission, UserId};
pub use search::{ContentState, RankedNode};
pub use second_factors::{PendingLogin, SecondFactorState, StoredTotp};
pub use secrets_keys::{SealedSecrets, SealedTotp, SecretsRotation};
pub use sessions::{Authentication, Confirmation, LiveSession};
pub use shares::{
    NewShareLink, NewUserShare, OwnedShare, ReceivedShare, ShareLink, ShareRecipient, ShareUpdate,
    SharedAccess, SharedRoot,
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

use sqlx::{PgPool, Postgres, Transaction};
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
    pub(crate) fn from_pool(pool: PgPool) -> Self {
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

    pub(crate) async fn begin_pg(&self) -> Result<Transaction<'static, Postgres>, DbError> {
        self.pg()?;
        self.begin().await?.into_postgres()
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

    pub(crate) fn pg(&self) -> Result<&PgPool, DbError> {
        self.backend.postgres()
    }
}
