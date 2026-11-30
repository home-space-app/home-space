use sqlx::FromRow;
use uuid::Uuid;

use crate::{Db, DbError, TenantId, UserId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, FromRow)]
pub struct StorageUsage {
    pub files: i64,
    pub versions: i64,
    pub trash: i64,
}

impl StorageUsage {
    pub fn total(&self) -> i64 {
        self.files + self.versions + self.trash
    }
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct UserStorage {
    pub id: UserId,
    pub username: String,
    pub is_admin: bool,
    pub external: bool,
    #[sqlx(flatten)]
    pub usage: StorageUsage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, FromRow)]
pub struct QuotaUsage {
    pub quota: i64,
    pub stored: i64,
    pub reserved: i64,
}

impl QuotaUsage {
    pub fn room(&self) -> u64 {
        u64::try_from(self.quota - self.stored - self.reserved).unwrap_or(0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatabaseInfo {
    pub version: String,
    pub migrations: i64,
}

macro_rules! usage_select {
    () => {
        "COALESCE((SELECT SUM(n.size) FROM nodes n \
            WHERE n.owner_id = u.id AND n.kind = 'file' AND n.trashed_at IS NULL), 0)::BIGINT AS files, \
         COALESCE((SELECT SUM(v.size) FROM file_versions v WHERE v.owner_id = u.id), 0)::BIGINT AS versions, \
         COALESCE((SELECT SUM(n.size) FROM nodes n \
            WHERE n.owner_id = u.id AND n.kind = 'file' AND n.trashed_at IS NOT NULL), 0)::BIGINT AS trash"
    };
}

macro_rules! stored_select {
    () => {
        "COALESCE((SELECT SUM(n.size) FROM nodes n \
            WHERE n.owner_id = u.id AND n.kind = 'file'), 0)::BIGINT \
         + COALESCE((SELECT SUM(v.size) FROM file_versions v WHERE v.owner_id = u.id), 0)::BIGINT"
    };
}

impl Db {
    pub async fn storage_usage(&self, user: UserId) -> Result<StorageUsage, DbError> {
        let usage = sqlx::query_as::<_, StorageUsage>(concat!(
            "SELECT ",
            usage_select!(),
            " FROM users u WHERE u.id = $1"
        ))
        .bind(user)
        .fetch_optional(self.pool())
        .await?;
        Ok(usage.unwrap_or_default())
    }

    pub async fn quota_usage(
        &self,
        user: UserId,
        except: Option<Uuid>,
    ) -> Result<Option<QuotaUsage>, DbError> {
        let usage = sqlx::query_as::<_, QuotaUsage>(concat!(
            "SELECT u.quota_bytes AS quota, (",
            stored_select!(),
            ") AS stored, \
             COALESCE((SELECT SUM(up.size) FROM uploads up \
                WHERE up.owner_id = u.id AND up.transfer_item_id IS NULL \
                AND ($2::uuid IS NULL OR up.id <> $2)), 0)::BIGINT AS reserved \
             FROM users u WHERE u.id = $1 AND u.quota_bytes IS NOT NULL"
        ))
        .bind(user)
        .bind(except)
        .fetch_optional(self.pool())
        .await?;
        Ok(usage)
    }

    pub async fn storage_by_user(&self, tenant: TenantId) -> Result<Vec<UserStorage>, DbError> {
        let users = sqlx::query_as::<_, UserStorage>(concat!(
            "SELECT u.id, u.username, u.is_admin, \
             EXISTS (SELECT 1 FROM user_identities i WHERE i.user_id = u.id) AS external, ",
            usage_select!(),
            " FROM users u WHERE u.tenant_id = $1 ORDER BY u.username"
        ))
        .bind(tenant)
        .fetch_all(self.pool())
        .await?;
        Ok(users)
    }

    pub async fn database_info(&self) -> Result<DatabaseInfo, DbError> {
        let version: String = sqlx::query_scalar("SHOW server_version")
            .fetch_one(self.pool())
            .await?;
        let migrations: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations WHERE success")
                .fetch_one(self.pool())
                .await?;
        let version = version.split_whitespace().next().unwrap_or_default();
        Ok(DatabaseInfo {
            version: format!("PostgreSQL {version}"),
            migrations,
        })
    }
}
