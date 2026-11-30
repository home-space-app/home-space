use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    Db, DbError, StorageUsage, TenantId, UserId,
    backend::{Conn, Either},
    params::DbTime,
};

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Account {
    pub id: UserId,
    pub username: String,
    pub is_admin: bool,
    pub external: bool,
    pub authenticator_app: bool,
    pub webauthn: bool,
    pub created_at: OffsetDateTime,
    pub disabled_at: Option<OffsetDateTime>,
    pub quota_bytes: Option<i64>,
    pub delete_at: Option<OffsetDateTime>,
    #[sqlx(flatten)]
    pub usage: StorageUsage,
    pub devices: i64,
    pub last_seen_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeletedAccount {
    pub transfers: Vec<Uuid>,
    pub uploads: Vec<Uuid>,
}

macro_rules! account_select {
    () => {
        "SELECT u.id, u.username, u.is_admin, \
         EXISTS (SELECT 1 FROM user_identities i WHERE i.user_id = u.id) AS external, \
         EXISTS (SELECT 1 FROM user_totp t \
            WHERE t.user_id = u.id AND t.confirmed_at IS NOT NULL) AS authenticator_app, \
         EXISTS (SELECT 1 FROM user_webauthn w WHERE w.user_id = u.id) AS webauthn, \
         u.created_at, u.disabled_at, u.quota_bytes, u.delete_at, \
         CAST(COALESCE((SELECT SUM(n.size) FROM nodes n \
            WHERE n.owner_id = u.id AND n.kind = 'file' AND n.trashed_at IS NULL), 0) AS BIGINT) \
            AS files, \
         CAST(COALESCE((SELECT SUM(v.size) FROM file_versions v WHERE v.owner_id = u.id), 0) \
            AS BIGINT) AS versions, \
         CAST(COALESCE((SELECT SUM(n.size) FROM nodes n \
            WHERE n.owner_id = u.id AND n.kind = 'file' AND n.trashed_at IS NOT NULL), 0) \
            AS BIGINT) AS trash, \
         (SELECT COUNT(*) FROM devices d WHERE d.user_id = u.id) AS devices, \
         (SELECT MAX(d.last_seen_at) FROM devices d WHERE d.user_id = u.id) AS last_seen_at \
         FROM users u"
    };
}

impl Db {
    pub async fn accounts(&self, tenant: TenantId) -> Result<Vec<Account>, DbError> {
        let accounts = on_backend!(self.backend.writer(), |pool| sqlx::query_as::<_, Account>(
            concat!(
                account_select!(),
                " WHERE u.tenant_id = $1 ORDER BY ",
                name_order!("u.username")
            )
        )
        .bind(tenant)
        .fetch_all(pool)
        .await)?;
        Ok(accounts)
    }

    pub async fn account(&self, tenant: TenantId, id: UserId) -> Result<Account, DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query_as::<_, Account>(
            concat!(account_select!(), " WHERE u.id = $1 AND u.tenant_id = $2")
        )
        .bind(id)
        .bind(tenant)
        .fetch_optional(pool)
        .await)?
        .ok_or(DbError::NotFound)
    }

    pub async fn set_quota(&self, id: UserId, quota_bytes: Option<i64>) -> Result<(), DbError> {
        let updated = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE users SET quota_bytes = $2 WHERE id = $1"
        )
        .bind(id)
        .bind(quota_bytes)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        if updated == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    pub async fn set_disabled(&self, id: UserId, disabled: bool) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let marked = on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, bool>(
            "UPDATE users SET disabled_at = CASE \
                 WHEN $2 OR delete_at IS NOT NULL THEN COALESCE(disabled_at, $3) END \
             WHERE id = $1 RETURNING delete_at IS NOT NULL",
        )
        .bind(id)
        .bind(disabled)
        .bind(DbTime::now())
        .fetch_optional(conn)
        .await)?
        .ok_or(DbError::NotFound)?;
        if marked && !disabled {
            return Err(DbError::Conflict);
        }
        if disabled {
            end_sessions(tx.conn(), id).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn mark_for_deletion(
        &self,
        id: UserId,
        delete_at: OffsetDateTime,
    ) -> Result<OffsetDateTime, DbError> {
        let mut tx = self.begin().await?;
        let due = on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, OffsetDateTime>(
            "UPDATE users SET delete_at = COALESCE(delete_at, $2), \
             disabled_at = COALESCE(disabled_at, $3) WHERE id = $1 RETURNING delete_at",
        )
        .bind(id)
        .bind(DbTime(delete_at))
        .bind(DbTime::now())
        .fetch_optional(conn)
        .await)?
        .ok_or(DbError::NotFound)?;
        end_sessions(tx.conn(), id).await?;
        tx.commit().await?;
        Ok(due)
    }

    pub async fn cancel_deletion(&self, id: UserId) -> Result<(), DbError> {
        let updated = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE users SET delete_at = NULL, \
             disabled_at = CASE WHEN delete_at IS NULL THEN disabled_at END WHERE id = $1",
        )
        .bind(id)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        if updated == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    pub async fn due_deletions(&self) -> Result<Vec<UserId>, DbError> {
        let users = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_scalar::<_, UserId>(
                "SELECT id FROM users WHERE delete_at <= $1 ORDER BY delete_at",
            )
            .bind(DbTime::now())
            .fetch_all(pool)
            .await
        })?;
        Ok(users)
    }

    pub async fn due_user_leftovers(&self, id: UserId) -> Result<Option<DeletedAccount>, DbError> {
        let due = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_scalar::<_, UserId>(
                "SELECT id FROM users WHERE id = $1 AND delete_at <= $2",
            )
            .bind(id)
            .bind(DbTime::now())
            .fetch_optional(pool)
            .await
        })?;
        if due.is_none() {
            return Ok(None);
        }
        let transfers = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM transfers WHERE sender_id = $1 OR recipient_id = $1",
        )
        .bind(id)
        .fetch_all(pool)
        .await)?;
        let uploads = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM uploads WHERE owner_id = $1"
        )
        .bind(id)
        .fetch_all(pool)
        .await)?;
        Ok(Some(DeletedAccount { transfers, uploads }))
    }

    pub async fn delete_due_user(&self, id: UserId) -> Result<bool, DbError> {
        let mut tx = self.begin().await?;
        let deleted = on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM users WHERE id = $1 AND delete_at <= $2"
        )
        .bind(id)
        .bind(DbTime::now())
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        if deleted == 0 {
            return Ok(false);
        }
        if let Either::Postgres(conn) = tx.conn() {
            sqlx::query("SET CONSTRAINTS ALL IMMEDIATE")
                .execute(conn)
                .await?;
        }
        for statement in [
            "DELETE FROM node_changes WHERE owner_id = $1",
            "DELETE FROM node_changes_pruned WHERE owner_id = $1",
        ] {
            on_backend!(tx.conn(), |conn| sqlx::query(statement)
                .bind(id)
                .execute(conn)
                .await
                .map(drop))?;
        }
        tx.commit().await?;
        Ok(true)
    }
}

macro_rules! active_user {
    (postgres) => {
        concat!(active_user!(sqlite), " FOR SHARE")
    };
    (sqlite) => {
        "SELECT id FROM users WHERE id = $1 AND disabled_at IS NULL"
    };
}

pub(crate) async fn lock_active_users(mut conn: Conn<'_>, users: &[UserId]) -> Result<(), DbError> {
    for user in users {
        on_backend!(
            conn.reborrow(),
            postgres: active_user!(postgres),
            sqlite: active_user!(sqlite),
            |conn, sql| sqlx::query_scalar::<_, UserId>(sql)
                .bind(user)
                .fetch_optional(conn)
                .await
        )?
        .ok_or(DbError::NotFound)?;
    }
    Ok(())
}

async fn end_sessions(conn: Conn<'_>, id: UserId) -> Result<(), DbError> {
    on_backend!(conn, |conn| sqlx::query(
        "DELETE FROM sessions WHERE user_id = $1"
    )
    .bind(id)
    .execute(conn)
    .await
    .map(drop))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::*;

    #[db::test]
    async fn a_marked_user_is_deleted_only_once_due(db: Db) {
        let user = db
            .create_user(TenantId::DEFAULT, "doomed", "hash")
            .await
            .expect("user");
        let later = OffsetDateTime::now_utc() + Duration::minutes(10);
        db.mark_for_deletion(user.id, later).await.expect("mark");
        assert!(db.due_deletions().await.expect("due").is_empty());
        assert_eq!(
            db.due_user_leftovers(user.id).await.expect("leftovers"),
            None
        );
        assert!(!db.delete_due_user(user.id).await.expect("delete"));

        let earlier = OffsetDateTime::now_utc() - Duration::seconds(1);
        assert_eq!(
            db.mark_for_deletion(user.id, earlier).await.expect("mark"),
            db.account(user.tenant_id, user.id)
                .await
                .expect("account")
                .delete_at
                .expect("due")
        );
        db.cancel_deletion(user.id).await.expect("cancel");
        db.mark_for_deletion(user.id, earlier).await.expect("mark");
        assert_eq!(db.due_deletions().await.expect("due"), vec![user.id]);
        assert!(
            db.due_user_leftovers(user.id)
                .await
                .expect("leftovers")
                .is_some()
        );
        assert!(db.delete_due_user(user.id).await.expect("delete"));
        assert!(db.find_user(user.id).await.expect("find").is_none());
        let journal = on_backend!(db.backend.reader(), |pool| sqlx::query_scalar::<_, i64>(
            "SELECT (SELECT count(*) FROM node_changes WHERE owner_id = $1)
                  + (SELECT count(*) FROM node_changes_pruned WHERE owner_id = $1)",
        )
        .bind(user.id)
        .fetch_one(pool)
        .await)
        .expect("journal");
        assert_eq!(journal, 0);
    }

    #[db::test]
    async fn a_disabled_user_or_one_marked_for_deletion_gets_no_new_uploads(db: Db) {
        let user = db
            .create_user(TenantId::DEFAULT, "doomed", "hash")
            .await
            .expect("user");
        let later = OffsetDateTime::now_utc() + Duration::minutes(10);
        db.mark_for_deletion(user.id, later).await.expect("mark");
        let new = crate::NewUpload {
            id: Uuid::now_v7(),
            parent_id: None,
            node_id: None,
            name: "a.txt".to_owned(),
            size: 1,
            mime: None,
            modified_at: None,
            device_id: None,
            keep_both: false,
            version_of: None,
            auto_upload: false,
            transfer_item_id: None,
        };
        assert!(matches!(
            db.create_upload(user.id, new.clone()).await,
            Err(DbError::NotFound)
        ));
        db.cancel_deletion(user.id).await.expect("cancel");
        db.set_disabled(user.id, true).await.expect("disable");
        assert!(matches!(
            db.create_upload(user.id, new.clone()).await,
            Err(DbError::NotFound)
        ));
        db.set_disabled(user.id, false).await.expect("enable");
        db.create_upload(user.id, new).await.expect("upload");
    }

    #[db::test]
    async fn disabling_keeps_the_first_time_and_enabling_clears_it(db: Db) {
        let user = db
            .create_user(TenantId::DEFAULT, "guest", "hash")
            .await
            .expect("user");
        db.set_disabled(user.id, true).await.expect("disable");
        let first = db
            .account(user.tenant_id, user.id)
            .await
            .expect("account")
            .disabled_at;
        assert!(first.is_some());
        db.set_disabled(user.id, true).await.expect("disable");
        assert_eq!(
            db.account(user.tenant_id, user.id)
                .await
                .expect("account")
                .disabled_at,
            first
        );
        db.set_disabled(user.id, false).await.expect("enable");
        assert_eq!(
            db.account(user.tenant_id, user.id)
                .await
                .expect("account")
                .disabled_at,
            None
        );
    }
}
