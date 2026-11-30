use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{Db, DbError, TenantId, UserId};

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Authentication {
    pub auth_methods: Vec<String>,
    pub authenticated_at: OffsetDateTime,
    pub second_factor_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    Password,
    SecondFactor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveSession {
    pub device_id: Option<Uuid>,
}

impl Db {
    pub async fn start_session(
        &self,
        session_id: Uuid,
        user_id: UserId,
        device_id: Option<Uuid>,
        authentication: &Authentication,
        token_hash: &[u8],
        expires_at: OffsetDateTime,
    ) -> Result<(), DbError> {
        let mut tx = self.pg()?.begin().await?;
        sqlx::query(
            "INSERT INTO sessions \
             (id, user_id, device_id, auth_methods, authenticated_at, second_factor_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(device_id)
        .bind(&authentication.auth_methods)
        .bind(authentication.authenticated_at)
        .bind(authentication.second_factor_at)
        .bind(expires_at)
        .execute(&mut *tx)
        .await?;
        insert_token(&mut tx, session_id, user_id, token_hash, expires_at).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn continue_session(
        &self,
        session_id: Uuid,
        user_id: UserId,
        token_hash: &[u8],
        expires_at: OffsetDateTime,
    ) -> Result<bool, DbError> {
        let mut tx = self.pg()?.begin().await?;
        let extended = sqlx::query(
            "UPDATE sessions SET expires_at = $3 WHERE id = $1 AND user_id = $2 AND expires_at > now()",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(expires_at)
        .execute(&mut *tx)
        .await?;
        if extended.rows_affected() == 0 {
            return Ok(false);
        }
        insert_token(&mut tx, session_id, user_id, token_hash, expires_at).await?;
        sqlx::query(
            "UPDATE devices d SET last_seen_at = now() FROM sessions s \
             WHERE s.id = $1 AND d.user_id = s.user_id AND d.id = s.device_id \
             AND d.last_seen_at < now() - interval '1 hour'",
        )
        .bind(session_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn live_session(
        &self,
        tenant: TenantId,
        session_id: Uuid,
        user_id: UserId,
    ) -> Result<Option<LiveSession>, DbError> {
        let device = sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT s.device_id FROM sessions s JOIN users u ON u.id = s.user_id \
             WHERE s.id = $1 AND s.user_id = $2 AND s.expires_at > now() AND u.tenant_id = $3",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(tenant)
        .fetch_optional(self.pg()?)
        .await?;
        Ok(device.map(|device_id| LiveSession { device_id }))
    }

    pub async fn session_authentication(
        &self,
        tenant: TenantId,
        session_id: Uuid,
        user_id: UserId,
    ) -> Result<Option<Authentication>, DbError> {
        let authentication = sqlx::query_as::<_, Authentication>(
            "SELECT s.auth_methods, s.authenticated_at, s.second_factor_at FROM sessions s \
             JOIN users u ON u.id = s.user_id \
             WHERE s.id = $1 AND s.user_id = $2 AND s.expires_at > now() AND u.tenant_id = $3",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(tenant)
        .fetch_optional(self.pg()?)
        .await?;
        Ok(authentication)
    }

    pub async fn confirm_session(
        &self,
        session_id: Uuid,
        user_id: UserId,
        with: Confirmation,
    ) -> Result<bool, DbError> {
        let second_factor = with == Confirmation::SecondFactor;
        let confirmed = sqlx::query(
            "UPDATE sessions SET authenticated_at = now(), \
             second_factor_at = CASE WHEN $3 THEN now() ELSE second_factor_at END \
             WHERE id = $1 AND user_id = $2 AND expires_at > now()",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(second_factor)
        .execute(self.pg()?)
        .await?;
        Ok(confirmed.rows_affected() == 1)
    }

    pub async fn attach_device(
        &self,
        session_id: Uuid,
        user_id: UserId,
        device_id: Uuid,
    ) -> Result<(), DbError> {
        sqlx::query(
            "UPDATE sessions SET device_id = $3 \
             WHERE id = $1 AND user_id = $2 AND device_id IS NULL",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(device_id)
        .execute(self.pg()?)
        .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn start_device_session(
        &self,
        parent: Uuid,
        user_id: UserId,
        label: &str,
        session_id: Uuid,
        token_hash: &[u8],
        expires_at: OffsetDateTime,
    ) -> Result<Option<Uuid>, DbError> {
        let mut tx = self.pg()?.begin().await?;
        let device = sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT device_id FROM sessions \
             WHERE id = $1 AND user_id = $2 AND label IS NULL AND expires_at > now() \
             FOR UPDATE",
        )
        .bind(parent)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        let Some(device) = device else {
            return Ok(None);
        };
        sqlx::query("DELETE FROM sessions WHERE parent_session_id = $1 AND label = $2")
            .bind(parent)
            .bind(label)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO sessions \
             (id, user_id, device_id, label, parent_session_id, auth_methods, authenticated_at, \
              second_factor_at, expires_at) \
             SELECT $1, $2, $3, $4, id, auth_methods, authenticated_at, second_factor_at, $5 \
             FROM sessions WHERE id = $6",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(device)
        .bind(label)
        .bind(expires_at)
        .bind(parent)
        .execute(&mut *tx)
        .await?;
        insert_token(&mut tx, session_id, user_id, token_hash, expires_at).await?;
        tx.commit().await?;
        Ok(Some(device))
    }

    pub async fn end_session(&self, session_id: Uuid) -> Result<(), DbError> {
        sqlx::query("DELETE FROM sessions WHERE id = $1")
            .bind(session_id)
            .execute(self.pg()?)
            .await?;
        Ok(())
    }

    pub async fn end_other_sessions(&self, user_id: UserId, keep: Uuid) -> Result<u64, DbError> {
        end_others(self.pg()?, user_id, keep).await
    }

    pub async fn end_user_sessions(&self, user_id: UserId) -> Result<(), DbError> {
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(self.pg()?)
            .await?;
        Ok(())
    }

    pub async fn prune_sessions(&self) -> Result<u64, DbError> {
        let pruned = sqlx::query("DELETE FROM sessions WHERE expires_at <= now()")
            .execute(self.pg()?)
            .await?;
        Ok(pruned.rows_affected())
    }
}

pub(crate) async fn end_others<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    user_id: UserId,
    keep: Uuid,
) -> Result<u64, DbError> {
    let ended = sqlx::query(
        "DELETE FROM sessions s WHERE s.user_id = $1 AND s.id <> $2 \
         AND s.parent_session_id IS DISTINCT FROM $2 \
         AND s.id IS DISTINCT FROM (SELECT parent_session_id FROM sessions WHERE id = $2)",
    )
    .bind(user_id)
    .bind(keep)
    .execute(executor)
    .await?;
    Ok(ended.rows_affected())
}

async fn insert_token(
    tx: &mut sqlx::PgConnection,
    session_id: Uuid,
    user_id: UserId,
    token_hash: &[u8],
    expires_at: OffsetDateTime,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO refresh_tokens (id, user_id, family_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::now_v7())
    .bind(user_id)
    .bind(session_id)
    .bind(token_hash)
    .bind(expires_at)
    .execute(tx)
    .await?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn signed_in_now() -> Authentication {
    Authentication {
        auth_methods: vec!["pwd".to_owned()],
        authenticated_at: OffsetDateTime::now_utc(),
        second_factor_at: None,
    }
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;

    const BEFORE_SESSIONS: [&str; 6] = [
        include_str!("../../../migrations/postgres/0001_init.sql"),
        include_str!("../../../migrations/postgres/0002_search.sql"),
        include_str!("../../../migrations/postgres/0003_versions.sql"),
        include_str!("../../../migrations/postgres/0004_trash.sql"),
        include_str!("../../../migrations/postgres/0005_changes.sql"),
        include_str!("../../../migrations/postgres/0006_oidc.sql"),
    ];
    const SESSIONS: &str = include_str!("../../../migrations/postgres/0007_sessions.sql");

    async fn token(pool: &PgPool, user: Uuid, family: Uuid, revoked: bool, days: i32) {
        sqlx::query(
            "INSERT INTO refresh_tokens (id, user_id, family_id, token_hash, expires_at, revoked_at) \
             VALUES ($1, $2, $3, $4, now() + make_interval(days => $5), \
                     CASE WHEN $6 THEN now() END)",
        )
        .bind(Uuid::now_v7())
        .bind(user)
        .bind(family)
        .bind(Uuid::now_v7().as_bytes().to_vec())
        .bind(days)
        .bind(revoked)
        .execute(pool)
        .await
        .expect("token");
    }

    #[sqlx::test(migrations = false)]
    async fn upgrade_says_how_existing_sessions_signed_in(pool: PgPool) {
        let mut before = sqlx::migrate!("../../migrations/postgres");
        let upto = before
            .migrations
            .iter()
            .position(|migration| migration.version == 29)
            .expect("0029");
        before.migrations = before.migrations[..upto].to_vec().into();
        before.run(&pool).await.expect("migrate");
        let (local, provider) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query(
            "INSERT INTO users (id, tenant_id, username, password_hash) \
             VALUES ($1, 1, 'alice', 'x'), ($2, 1, 'bob', NULL)",
        )
        .bind(local)
        .bind(provider)
        .execute(&pool)
        .await
        .expect("users");
        let (password, sso) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query(
            "INSERT INTO sessions (id, user_id, created_at, expires_at) VALUES \
             ($1, $2, now() - interval '3 days', now() + interval '1 day'), \
             ($3, $4, now() - interval '1 day', now() + interval '1 day')",
        )
        .bind(password)
        .bind(local)
        .bind(sso)
        .bind(provider)
        .execute(&pool)
        .await
        .expect("sessions");

        sqlx::raw_sql(include_str!(
            "../../../migrations/postgres/0029_session_auth.sql"
        ))
        .execute(&pool)
        .await
        .expect("upgrade");

        let db = Db::from_pool(pool);
        for (session, user, method, days) in
            [(password, local, "pwd", 3), (sso, provider, "oidc", 1)]
        {
            let authentication = db
                .session_authentication(TenantId::DEFAULT, session, UserId::from(user))
                .await
                .expect("db")
                .expect("still signed in");
            assert_eq!(authentication.auth_methods, [method]);
            let age = OffsetDateTime::now_utc() - authentication.authenticated_at;
            assert_eq!(age.whole_days(), days, "since it was created");
        }
    }

    #[sqlx::test(migrations = false)]
    async fn upgrade_keeps_live_logins_and_drops_dead_ones(pool: PgPool) {
        for migration in BEFORE_SESSIONS {
            sqlx::raw_sql(migration)
                .execute(&pool)
                .await
                .expect("migrate");
        }
        let user = Uuid::now_v7();
        sqlx::query("INSERT INTO users (id, username, password_hash) VALUES ($1, 'alice', 'x')")
            .bind(user)
            .execute(&pool)
            .await
            .expect("user");
        let (live, logged_out, expired) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        token(&pool, user, live, true, 30).await;
        token(&pool, user, live, false, 30).await;
        token(&pool, user, logged_out, true, 30).await;
        token(&pool, user, expired, false, -1).await;

        sqlx::raw_sql(SESSIONS)
            .execute(&pool)
            .await
            .expect("sessions");

        let sessions: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM sessions")
            .fetch_all(&pool)
            .await
            .expect("sessions");
        assert_eq!(sessions, vec![live]);
        let tokens: i64 = sqlx::query_scalar("SELECT count(*) FROM refresh_tokens")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(tokens, 2);
        let unexpired: bool = sqlx::query_scalar("SELECT expires_at > now() FROM sessions")
            .fetch_one(&pool)
            .await
            .expect("expiry");
        assert!(unexpired);
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn an_expired_app_session_takes_its_extensions_with_it(pool: PgPool) {
        let user = Uuid::now_v7();
        sqlx::query("INSERT INTO users (id, tenant_id, username, password_hash) VALUES ($1, 1, 'alice', 'x')")
            .bind(user)
            .execute(&pool)
            .await
            .expect("user");
        let device = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO devices (id, user_id, name, platform) VALUES ($1, $2, 'Phone', 'ios')",
        )
        .bind(device)
        .bind(user)
        .execute(&pool)
        .await
        .expect("device");
        let db = Db::from_pool(pool.clone());
        let (app, files) = (Uuid::now_v7(), Uuid::now_v7());
        let expires = OffsetDateTime::now_utc() + time::Duration::days(30);
        db.start_session(
            app,
            UserId::from(user),
            Some(device),
            &signed_in_now(),
            b"app",
            expires,
        )
        .await
        .expect("start");
        db.start_device_session(app, UserId::from(user), "files", files, b"files", expires)
            .await
            .expect("extension")
            .expect("started");
        sqlx::query("UPDATE sessions SET expires_at = now() - interval '1 second' WHERE id = $1")
            .bind(app)
            .execute(&pool)
            .await
            .expect("expire");

        db.prune_sessions().await.expect("prune");

        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(left, 0);
        assert!(
            db.live_session(TenantId::DEFAULT, files, UserId::from(user))
                .await
                .expect("live")
                .is_none()
        );
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn ending_a_session_removes_its_refresh_tokens(pool: PgPool) {
        let user = Uuid::now_v7();
        sqlx::query("INSERT INTO users (id, tenant_id, username, password_hash) VALUES ($1, 1, 'alice', 'x')")
            .bind(user)
            .execute(&pool)
            .await
            .expect("user");
        let db = Db::from_pool(pool.clone());
        let session = Uuid::now_v7();
        let expires = OffsetDateTime::now_utc() + time::Duration::days(1);
        db.start_session(
            session,
            UserId::from(user),
            None,
            &signed_in_now(),
            b"one",
            expires,
        )
        .await
        .expect("start");
        assert!(
            db.continue_session(session, UserId::from(user), b"two", expires)
                .await
                .expect("continue")
        );

        db.end_session(session).await.expect("end");

        let tokens: i64 = sqlx::query_scalar("SELECT count(*) FROM refresh_tokens")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(tokens, 0);
        assert!(
            !db.continue_session(session, UserId::from(user), b"three", expires)
                .await
                .expect("continue")
        );
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn a_session_and_its_refresh_token_are_found_only_in_their_tenant(pool: PgPool) {
        let db = Db::from_pool(pool);
        let other = crate::tenants::add_test_tenant(&db).await;
        let alice = db.create_user(other, "alice", "x").await.expect("alice").id;
        let session = Uuid::now_v7();
        let expires = OffsetDateTime::now_utc() + time::Duration::days(1);
        db.start_session(session, alice, None, &signed_in_now(), b"token", expires)
            .await
            .expect("start");

        assert!(
            db.live_session(TenantId::DEFAULT, session, alice)
                .await
                .expect("live")
                .is_none()
        );
        assert!(
            db.live_session(other, session, alice)
                .await
                .expect("live")
                .is_some()
        );
        assert!(
            db.find_refresh_token(TenantId::DEFAULT, b"token")
                .await
                .expect("token")
                .is_none()
        );
        let found = db
            .find_refresh_token(other, b"token")
            .await
            .expect("token")
            .expect("found in its own tenant");
        assert_eq!(found.family_id, session);
    }
}
