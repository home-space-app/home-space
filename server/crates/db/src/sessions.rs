use sqlx::FromRow;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::{
    Db, DbError, TenantId, UserId,
    backend::Conn,
    params::{DbTime, TextList},
};

const DEVICE_SEEN_EVERY: Duration = Duration::hours(1);

const END_OTHER_SESSIONS: &str = "DELETE FROM sessions WHERE user_id = $1 AND id <> $2 \
     AND parent_session_id IS DISTINCT FROM $2 \
     AND id IS DISTINCT FROM (SELECT parent_session_id FROM sessions WHERE id = $2)";

macro_rules! live_parent_device {
    (postgres) => {
        concat!(live_parent_device!(sqlite), " FOR UPDATE")
    };
    (sqlite) => {
        "SELECT device_id FROM sessions \
         WHERE id = $1 AND user_id = $2 AND label IS NULL AND expires_at > $3"
    };
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Authentication {
    #[sqlx(try_from = "TextList")]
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
        let auth_methods = TextList::from(authentication.auth_methods.clone());
        let mut tx = self.begin().await?;
        on_backend!(tx.conn(), |conn| {
            sqlx::query(
            "INSERT INTO sessions \
             (id, user_id, device_id, auth_methods, authenticated_at, second_factor_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(device_id)
        .bind(&auth_methods)
        .bind(DbTime(authentication.authenticated_at))
        .bind(authentication.second_factor_at.map(DbTime))
        .bind(DbTime(expires_at))
        .execute(conn)
        .await
        .map(drop)
        })?;
        insert_token(tx.conn(), session_id, user_id, token_hash, expires_at).await?;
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
        let now = DbTime::now();
        let mut tx = self.begin().await?;
        let extended = on_backend!(tx.conn(), |conn| {
            sqlx::query(
            "UPDATE sessions SET expires_at = $3 WHERE id = $1 AND user_id = $2 AND expires_at > $4",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(DbTime(expires_at))
        .bind(now)
        .execute(conn)
        .await
        .map(|done| done.rows_affected())
        })?;
        if extended == 0 {
            return Ok(false);
        }
        insert_token(tx.conn(), session_id, user_id, token_hash, expires_at).await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE devices SET last_seen_at = $2 \
             WHERE last_seen_at < $3 AND EXISTS (SELECT 1 FROM sessions s \
                 WHERE s.id = $1 AND s.user_id = devices.user_id AND s.device_id = devices.id)",
        )
        .bind(session_id)
        .bind(now)
        .bind(DbTime(now.0 - DEVICE_SEEN_EVERY))
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn live_session(
        &self,
        tenant: TenantId,
        session_id: Uuid,
        user_id: UserId,
    ) -> Result<Option<LiveSession>, DbError> {
        let device = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<
            _,
            Option<Uuid>,
        >(
            "SELECT s.device_id FROM sessions s JOIN users u ON u.id = s.user_id \
             WHERE s.id = $1 AND s.user_id = $2 AND s.expires_at > $4 AND u.tenant_id = $3",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(tenant)
        .bind(DbTime::now())
        .fetch_optional(pool)
        .await)?;
        Ok(device.map(|device_id| LiveSession { device_id }))
    }

    pub async fn session_authentication(
        &self,
        tenant: TenantId,
        session_id: Uuid,
        user_id: UserId,
    ) -> Result<Option<Authentication>, DbError> {
        let authentication = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            Authentication,
        >(
            "SELECT s.auth_methods, s.authenticated_at, s.second_factor_at FROM sessions s \
             JOIN users u ON u.id = s.user_id \
             WHERE s.id = $1 AND s.user_id = $2 AND s.expires_at > $4 AND u.tenant_id = $3",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(tenant)
        .bind(DbTime::now())
        .fetch_optional(pool)
        .await)?;
        Ok(authentication)
    }

    pub async fn confirm_session(
        &self,
        session_id: Uuid,
        user_id: UserId,
        with: Confirmation,
    ) -> Result<bool, DbError> {
        let second_factor = with == Confirmation::SecondFactor;
        let confirmed = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE sessions SET authenticated_at = $4, \
             second_factor_at = CASE WHEN $3 THEN $4 ELSE second_factor_at END \
             WHERE id = $1 AND user_id = $2 AND expires_at > $4",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(second_factor)
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(confirmed == 1)
    }

    pub async fn attach_device(
        &self,
        session_id: Uuid,
        user_id: UserId,
        device_id: Uuid,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE sessions SET device_id = $3 \
             WHERE id = $1 AND user_id = $2 AND device_id IS NULL",
        )
        .bind(session_id)
        .bind(user_id)
        .bind(device_id)
        .execute(pool)
        .await
        .map(drop))?;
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
        let mut tx = self.begin().await?;
        let device = on_backend!(
            tx.conn(),
            postgres: live_parent_device!(postgres),
            sqlite: live_parent_device!(sqlite),
            |conn, sql| sqlx::query_scalar::<_, Option<Uuid>>(sql)
                .bind(parent)
                .bind(user_id)
                .bind(DbTime::now())
                .fetch_optional(conn)
                .await
        )?
        .flatten();
        let Some(device) = device else {
            return Ok(None);
        };
        on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM sessions WHERE parent_session_id = $1 AND label = $2"
        )
        .bind(parent)
        .bind(label)
        .execute(conn)
        .await
        .map(drop))?;
        on_backend!(tx.conn(), |conn| sqlx::query(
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
        .bind(DbTime(expires_at))
        .bind(parent)
        .execute(conn)
        .await
        .map(drop))?;
        insert_token(tx.conn(), session_id, user_id, token_hash, expires_at).await?;
        tx.commit().await?;
        Ok(Some(device))
    }

    pub async fn end_session(&self, session_id: Uuid) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM sessions WHERE id = $1"
        )
        .bind(session_id)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn end_other_sessions(&self, user_id: UserId, keep: Uuid) -> Result<u64, DbError> {
        let ended = on_backend!(self.backend.writer(), |pool| sqlx::query(
            END_OTHER_SESSIONS
        )
        .bind(user_id)
        .bind(keep)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(ended)
    }

    pub async fn end_user_sessions(&self, user_id: UserId) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM sessions WHERE user_id = $1"
        )
        .bind(user_id)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn prune_sessions(&self) -> Result<u64, DbError> {
        let pruned = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM sessions WHERE expires_at <= $1"
        )
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(pruned)
    }
}

pub(crate) async fn end_others(
    conn: Conn<'_>,
    user_id: UserId,
    keep: Uuid,
) -> Result<u64, DbError> {
    let ended = on_backend!(conn, |conn| sqlx::query(END_OTHER_SESSIONS)
        .bind(user_id)
        .bind(keep)
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
    Ok(ended)
}

async fn insert_token(
    conn: Conn<'_>,
    session_id: Uuid,
    user_id: UserId,
    token_hash: &[u8],
    expires_at: OffsetDateTime,
) -> Result<(), DbError> {
    on_backend!(conn, |conn| sqlx::query(
        "INSERT INTO refresh_tokens (id, user_id, family_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::now_v7())
    .bind(user_id)
    .bind(session_id)
    .bind(token_hash)
    .bind(DbTime(expires_at))
    .execute(conn)
    .await
    .map(drop))?;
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
    use crate::{
        params::DbTime,
        testing::{CountedTable, count_rows},
    };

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
        let db = Db::from_pool(pool.clone());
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

    #[db::test]
    async fn an_expired_app_session_takes_its_extensions_with_it(db: Db) {
        let user = db
            .create_user(TenantId::DEFAULT, "alice", "x")
            .await
            .expect("user")
            .id;
        let device = Uuid::now_v7();
        on_backend!(db.backend.writer(), |pool| sqlx::query(
            "INSERT INTO devices (id, user_id, name, platform) VALUES ($1, $2, 'Phone', 'ios')",
        )
        .bind(device)
        .bind(user)
        .execute(pool)
        .await
        .map(drop))
        .expect("device");
        let (app, files) = (Uuid::now_v7(), Uuid::now_v7());
        let expires = OffsetDateTime::now_utc() + time::Duration::days(30);
        db.start_session(app, user, Some(device), &signed_in_now(), b"app", expires)
            .await
            .expect("start");
        db.start_device_session(app, user, "files", files, b"files", expires)
            .await
            .expect("extension")
            .expect("started");
        let a_second_ago = DbTime(OffsetDateTime::now_utc() - time::Duration::seconds(1));
        on_backend!(db.backend.writer(), |pool| sqlx::query(
            "UPDATE sessions SET expires_at = $2 WHERE id = $1"
        )
        .bind(app)
        .bind(a_second_ago)
        .execute(pool)
        .await
        .map(drop))
        .expect("expire");

        db.prune_sessions().await.expect("prune");

        assert_eq!(
            count_rows(&db, CountedTable::Sessions)
                .await
                .expect("count"),
            0
        );
        assert!(
            db.live_session(TenantId::DEFAULT, files, user)
                .await
                .expect("live")
                .is_none()
        );
    }

    #[db::test]
    async fn ending_a_session_removes_its_refresh_tokens(db: Db) {
        let user = db
            .create_user(TenantId::DEFAULT, "alice", "x")
            .await
            .expect("user")
            .id;
        let session = Uuid::now_v7();
        let expires = OffsetDateTime::now_utc() + time::Duration::days(1);
        db.start_session(session, user, None, &signed_in_now(), b"one", expires)
            .await
            .expect("start");
        assert!(
            db.continue_session(session, user, b"two", expires)
                .await
                .expect("continue")
        );

        db.end_session(session).await.expect("end");

        assert_eq!(
            count_rows(&db, CountedTable::RefreshTokens)
                .await
                .expect("count"),
            0
        );
        assert!(
            !db.continue_session(session, user, b"three", expires)
                .await
                .expect("continue")
        );
    }

    #[db::test]
    async fn a_session_and_its_refresh_token_are_found_only_in_their_tenant(db: Db) {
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
