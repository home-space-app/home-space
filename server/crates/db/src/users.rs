use uuid::Uuid;

use crate::{
    Db, DbError, FOLDER_MIME, LOST_AND_FOUND, NodeId, PasswordSet, TenantId, User, UserId,
    backend::DbTx, params::DbTime, sessions,
};

macro_rules! user_columns {
    () => {
        "id, tenant_id, username, password_hash, \
         EXISTS (SELECT 1 FROM user_identities i WHERE i.user_id = users.id) AS external, \
         created_at, is_admin, disabled_at, quota_bytes, delete_at"
    };
}

impl Db {
    pub async fn create_user(
        &self,
        tenant: TenantId,
        username: &str,
        password_hash: &str,
    ) -> Result<User, DbError> {
        let mut tx = DbTx::begin(&self.backend, None).await?;
        let user = insert_user(&mut tx, tenant, username, Some(password_hash)).await?;
        tx.commit().await?;
        Ok(user)
    }

    pub async fn create_user_with_identity(
        &self,
        tenant: TenantId,
        username: &str,
        issuer: &str,
        subject: &str,
        email: Option<&str>,
    ) -> Result<User, DbError> {
        let mut tx = DbTx::begin(&self.backend, None).await?;
        let user = insert_user(&mut tx, tenant, username, None).await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO user_identities (tenant_id, issuer, subject, user_id, email) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(tenant)
        .bind(issuer)
        .bind(subject)
        .bind(user.id)
        .bind(email)
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        Ok(User {
            external: true,
            ..user
        })
    }

    pub async fn find_user_by_identity(
        &self,
        tenant: TenantId,
        issuer: &str,
        subject: &str,
    ) -> Result<Option<User>, DbError> {
        let user = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, User>(
            concat!(
                "SELECT ",
                user_columns!(),
                " FROM users WHERE id = \
             (SELECT user_id FROM user_identities \
             WHERE tenant_id = $1 AND issuer = $2 AND subject = $3)"
            )
        )
        .bind(tenant)
        .bind(issuer)
        .bind(subject)
        .fetch_optional(pool)
        .await)?;
        Ok(user)
    }

    pub async fn find_user_by_username(
        &self,
        tenant: TenantId,
        username: &str,
    ) -> Result<Option<User>, DbError> {
        let user = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, User>(
            concat!(
                "SELECT ",
                user_columns!(),
                " FROM users WHERE tenant_id = $1 AND username = $2"
            )
        )
        .bind(tenant)
        .bind(username)
        .fetch_optional(pool)
        .await)?;
        Ok(user)
    }

    pub async fn find_user(&self, id: UserId) -> Result<Option<User>, DbError> {
        let user = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, User>(
            concat!("SELECT ", user_columns!(), " FROM users WHERE id = $1")
        )
        .bind(id)
        .fetch_optional(pool)
        .await)?;
        Ok(user)
    }

    pub async fn list_users(&self, tenant: TenantId) -> Result<Vec<User>, DbError> {
        let users = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, User>(
            concat!(
                "SELECT ",
                user_columns!(),
                " FROM users WHERE tenant_id = $1 ORDER BY ",
                name_order!("username")
            )
        )
        .bind(tenant)
        .fetch_all(pool)
        .await)?;
        Ok(users)
    }

    pub async fn set_admin(&self, id: UserId, is_admin: bool) -> Result<(), DbError> {
        let updated = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE users SET is_admin = $2 WHERE id = $1"
        )
        .bind(id)
        .bind(is_admin)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        if updated == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    pub async fn set_password_hash(
        &self,
        id: UserId,
        password_hash: &str,
    ) -> Result<PasswordSet, DbError> {
        let mut tx = self.begin().await?;
        let updated = on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE users SET password_hash = $2 WHERE id = $1"
        )
        .bind(id)
        .bind(password_hash)
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        if updated == 0 {
            return Err(DbError::NotFound);
        }
        let unlinked = on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM user_identities WHERE user_id = $1"
        )
        .bind(id)
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        for ended in [
            "DELETE FROM login_codes WHERE user_id = $1",
            "DELETE FROM pending_logins WHERE user_id = $1",
            "DELETE FROM sessions WHERE user_id = $1",
        ] {
            on_backend!(tx.conn(), |conn| sqlx::query(ended)
                .bind(id)
                .execute(conn)
                .await
                .map(drop))?;
        }
        tx.commit().await?;
        Ok(if unlinked == 0 {
            PasswordSet::Replaced
        } else {
            PasswordSet::MadeLocal
        })
    }
}

impl Db {
    pub async fn change_password_hash(
        &self,
        id: UserId,
        password_hash: &str,
        keep: Uuid,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let updated = on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE users SET password_hash = $2 WHERE id = $1 AND password_hash IS NOT NULL \
             AND NOT EXISTS (SELECT 1 FROM user_identities WHERE user_id = $1)",
        )
        .bind(id)
        .bind(password_hash)
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        if updated == 0 {
            return Err(DbError::NotFound);
        }
        sessions::end_others(tx.conn(), id, keep).await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE sessions SET authenticated_at = $3 WHERE id = $1 AND user_id = $2"
        )
        .bind(keep)
        .bind(id)
        .bind(DbTime::now())
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        Ok(())
    }
}

async fn insert_user(
    tx: &mut DbTx,
    tenant: TenantId,
    username: &str,
    password_hash: Option<&str>,
) -> Result<User, DbError> {
    let user = on_backend!(tx.conn(), |conn| sqlx::query_as::<_, User>(concat!(
        "INSERT INTO users (id, tenant_id, username, password_hash) VALUES ($1, $2, $3, $4) \
         RETURNING ",
        user_columns!(),
    ))
    .bind(UserId::new())
    .bind(tenant)
    .bind(username)
    .bind(password_hash)
    .fetch_one(conn)
    .await)?;
    let trash_id = NodeId::new();
    let lost_and_found_id = NodeId::new();
    for (id, name) in [
        (trash_id, format!(".recycle-bin-{trash_id}")),
        (lost_and_found_id, LOST_AND_FOUND.to_owned()),
    ] {
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO nodes (id, owner_id, parent_id, kind, name, mime) \
             VALUES ($1, $2, NULL, 'folder', $3, $4)",
        )
        .bind(id)
        .bind(user.id)
        .bind(&name)
        .bind(FOLDER_MIME)
        .execute(conn)
        .await
        .map(drop))?;
    }
    on_backend!(tx.conn(), |conn| sqlx::query(
        "INSERT INTO user_folders (user_id, trash_id, lost_and_found_id) VALUES ($1, $2, $3)",
    )
    .bind(user.id)
    .bind(trash_id)
    .bind(lost_and_found_id)
    .execute(conn)
    .await
    .map(drop))?;
    Ok(user)
}

#[cfg(test)]
mod tests {

    use super::*;

    #[db::test]
    async fn password_less_users_get_no_password(db: Db) {
        let user = db
            .create_user_with_identity(TenantId::DEFAULT, "sso", "https://idp.example", "sub", None)
            .await
            .expect("user");
        let result = db.change_password_hash(user.id, "hash", Uuid::nil()).await;
        assert!(matches!(result, Err(DbError::NotFound)));
        let found = db.find_user(user.id).await.expect("db").expect("user");
        assert!(found.password_hash.is_none());
        assert!(user.external && found.external);
    }

    #[db::test]
    async fn a_password_makes_a_linked_user_local(db: Db) {
        let issuer = "https://idp.example";
        let user = db
            .create_user_with_identity(TenantId::DEFAULT, "maria", issuer, "sub", None)
            .await
            .expect("user");

        let set = db.set_password_hash(user.id, "hash").await.expect("set");

        assert_eq!(set, PasswordSet::MadeLocal);
        let found = db.find_user(user.id).await.expect("db").expect("user");
        assert!(!found.external);
        assert_eq!(found.password_hash.as_deref(), Some("hash"));
        let linked = db
            .find_user_by_identity(TenantId::DEFAULT, issuer, "sub")
            .await
            .expect("db");
        assert!(linked.is_none());
        let again = db.set_password_hash(user.id, "other").await.expect("set");
        assert_eq!(again, PasswordSet::Replaced);
    }

    #[db::test]
    async fn usernames_are_unique_per_tenant(db: Db) {
        let other = crate::tenants::add_test_tenant(&db).await;
        let here = db
            .create_user(TenantId::DEFAULT, "admin", "hash")
            .await
            .expect("user");
        let there = db.create_user(other, "admin", "hash").await.expect("user");
        assert_eq!(there.tenant_id, other);
        assert!(matches!(
            db.create_user(other, "admin", "hash").await,
            Err(DbError::Conflict)
        ));
        let found = db
            .find_user_by_username(TenantId::DEFAULT, "admin")
            .await
            .expect("db")
            .expect("user");
        assert_eq!(found.id, here.id);
        let listed = db.list_users(other).await.expect("users");
        assert_eq!(
            listed.iter().map(|user| user.id).collect::<Vec<_>>(),
            [there.id]
        );
    }

    #[db::test]
    async fn identities_are_per_tenant(db: Db) {
        let other = crate::tenants::add_test_tenant(&db).await;
        let issuer = "https://idp.example";
        let here = db
            .create_user_with_identity(TenantId::DEFAULT, "maria", issuer, "sub", None)
            .await
            .expect("user");
        let there = db
            .create_user_with_identity(other, "maria", issuer, "sub", None)
            .await
            .expect("the same account may sign in to another tenant");
        let found = db
            .find_user_by_identity(other, issuer, "sub")
            .await
            .expect("db")
            .expect("user");
        assert_eq!(found.id, there.id);
        assert_ne!(found.id, here.id);
    }

    #[db::test]
    async fn an_identity_takes_its_users_tenant(db: Db) {
        let other = crate::tenants::add_test_tenant(&db).await;
        let user = db
            .create_user(TenantId::DEFAULT, "alice", "hash")
            .await
            .expect("user");
        let linked = on_backend!(db.backend.writer(), |pool| sqlx::query(
            "INSERT INTO user_identities (tenant_id, issuer, subject, user_id) \
             VALUES ($1, 'https://idp.example', 'sub', $2)",
        )
        .bind(other)
        .bind(user.id)
        .execute(pool)
        .await
        .map(drop));
        assert!(linked.is_err());
    }

    #[db::test]
    async fn new_users_must_name_their_tenant(db: Db) {
        let inserted = on_backend!(db.backend.writer(), |pool| sqlx::query(
            "INSERT INTO users (id, username) VALUES ($1, 'alice')"
        )
        .bind(UserId::new())
        .execute(pool)
        .await
        .map(drop));
        assert!(inserted.is_err());
    }
}
