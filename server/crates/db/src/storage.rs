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
    pub size_bytes: i64,
    pub migrations: i64,
}

macro_rules! usage_select {
    () => {
        "CAST(COALESCE((SELECT SUM(n.size) FROM nodes n \
            WHERE n.owner_id = u.id AND n.kind = 'file' AND n.trashed_at IS NULL), 0) AS BIGINT) \
            AS files, \
         CAST(COALESCE((SELECT SUM(v.size) FROM file_versions v WHERE v.owner_id = u.id), 0) \
            AS BIGINT) AS versions, \
         CAST(COALESCE((SELECT SUM(n.size) FROM nodes n \
            WHERE n.owner_id = u.id AND n.kind = 'file' AND n.trashed_at IS NOT NULL), 0) \
            AS BIGINT) AS trash"
    };
}

macro_rules! stored_select {
    () => {
        "CAST(COALESCE((SELECT SUM(n.size) FROM nodes n \
            WHERE n.owner_id = u.id AND n.kind = 'file'), 0) AS BIGINT) \
         + CAST(COALESCE((SELECT SUM(v.size) FROM file_versions v WHERE v.owner_id = u.id), 0) \
            AS BIGINT)"
    };
}

impl Db {
    pub async fn storage_usage(&self, user: UserId) -> Result<StorageUsage, DbError> {
        let usage = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            StorageUsage,
        >(concat!(
            "SELECT ",
            usage_select!(),
            " FROM users u WHERE u.id = $1"
        ))
        .bind(user)
        .fetch_optional(pool)
        .await)?;
        Ok(usage.unwrap_or_default())
    }

    pub async fn quota_usage(
        &self,
        user: UserId,
        except: Option<Uuid>,
    ) -> Result<Option<QuotaUsage>, DbError> {
        let usage = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, QuotaUsage>(concat!(
                "SELECT u.quota_bytes AS quota, (",
                stored_select!(),
                ") AS stored, \
             CAST(COALESCE((SELECT SUM(up.size) FROM uploads up \
                WHERE up.owner_id = u.id AND up.transfer_item_id IS NULL \
                AND ($2 IS NULL OR up.id <> $2)), 0) AS BIGINT) AS reserved \
             FROM users u WHERE u.id = $1 AND u.quota_bytes IS NOT NULL"
            ))
            .bind(user)
            .bind(except)
            .fetch_optional(pool)
            .await
        })?;
        Ok(usage)
    }

    pub async fn storage_by_user(&self, tenant: TenantId) -> Result<Vec<UserStorage>, DbError> {
        let users = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, UserStorage>(concat!(
                "SELECT u.id, u.username, u.is_admin, \
             EXISTS (SELECT 1 FROM user_identities i WHERE i.user_id = u.id) AS external, ",
                usage_select!(),
                " FROM users u WHERE u.tenant_id = $1 ORDER BY ",
                name_order!("u.username")
            ))
            .bind(tenant)
            .fetch_all(pool)
            .await
        })?;
        Ok(users)
    }

    pub async fn database_info(&self) -> Result<DatabaseInfo, DbError> {
        let (version, size_bytes) = on_backend!(
            self.backend.reader(),
            postgres: "SELECT 'PostgreSQL ' || split_part(current_setting('server_version'), ' ', 1), \
                       pg_database_size(current_database())",
            sqlite: "SELECT 'SQLite ' || sqlite_version(), page_count * page_size \
                     FROM pragma_page_count(), pragma_page_size()",
            |pool, sql| sqlx::query_as::<_, (String, i64)>(sql).fetch_one(pool).await
        )?;
        let migrations = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM _sqlx_migrations WHERE success"
        )
        .fetch_one(pool)
        .await)?;
        Ok(DatabaseInfo {
            version,
            size_bytes,
            migrations,
        })
    }
}
