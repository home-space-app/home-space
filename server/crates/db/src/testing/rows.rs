use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::{
    Db, DbError, TenantId, UserId,
    params::{DbTime, TextList},
};

const JUST_EXPIRED: Duration = Duration::minutes(1);

fn ago(duration: Duration) -> DbTime {
    DbTime(OffsetDateTime::now_utc() - duration)
}

pub async fn add_tenant(db: &Db, name: &str) -> Result<TenantId, DbError> {
    let id = on_backend!(db.backend.writer(), |pool| sqlx::query_scalar::<_, i32>(
        "INSERT INTO tenants (name) VALUES ($1) RETURNING id"
    )
    .bind(name)
    .fetch_one(pool)
    .await)?;
    Ok(TenantId(id))
}

pub async fn link_identity(
    db: &Db,
    user: UserId,
    issuer: &str,
    subject: &str,
) -> Result<(), DbError> {
    on_backend!(db.backend.writer(), |pool| sqlx::query(
        "INSERT INTO user_identities (tenant_id, issuer, subject, user_id) \
         SELECT tenant_id, $2, $3, id FROM users WHERE id = $1",
    )
    .bind(user)
    .bind(issuer)
    .bind(subject)
    .execute(pool)
    .await
    .map(drop))?;
    Ok(())
}

pub async fn copy_password(db: &Db, from: UserId, to: UserId) -> Result<(), DbError> {
    on_backend!(db.backend.writer(), |pool| sqlx::query(
        "UPDATE users SET password_hash = (SELECT password_hash FROM users WHERE id = $1) \
         WHERE id = $2",
    )
    .bind(from)
    .bind(to)
    .execute(pool)
    .await
    .map(drop))?;
    Ok(())
}

pub async fn remove_password(db: &Db, user: UserId) -> Result<(), DbError> {
    on_backend!(db.backend.writer(), |pool| sqlx::query(
        "UPDATE users SET password_hash = NULL WHERE id = $1"
    )
    .bind(user)
    .execute(pool)
    .await
    .map(drop))?;
    Ok(())
}

pub async fn session_auth_methods(db: &Db) -> Result<Vec<Vec<String>>, DbError> {
    let methods = on_backend!(db.backend.reader(), |pool| {
        sqlx::query_scalar::<_, TextList>("SELECT auth_methods FROM sessions ORDER BY created_at")
            .fetch_all(pool)
            .await
    })?;
    Ok(methods.into_iter().map(Vec::from).collect())
}

pub async fn backdate_authentication(db: &Db, by: Duration) -> Result<(), DbError> {
    set_every_row(db, "UPDATE sessions SET authenticated_at = $1", ago(by)).await
}

pub async fn backdate_second_factor(db: &Db, by: Duration) -> Result<(), DbError> {
    set_every_row(db, "UPDATE sessions SET second_factor_at = $1", ago(by)).await
}

pub async fn backdate_session_authentication(
    db: &Db,
    session: Uuid,
    by: Duration,
) -> Result<(), DbError> {
    set_one_session(
        db,
        "UPDATE sessions SET authenticated_at = $2 WHERE id = $1",
        session,
        by,
    )
    .await
}

pub async fn backdate_session_second_factor(
    db: &Db,
    session: Uuid,
    by: Duration,
) -> Result<(), DbError> {
    set_one_session(
        db,
        "UPDATE sessions SET second_factor_at = $2 WHERE id = $1",
        session,
        by,
    )
    .await
}

pub async fn backdate_refresh_token_revocations(db: &Db, by: Duration) -> Result<(), DbError> {
    on_backend!(
        db.backend.writer(),
        postgres: "UPDATE refresh_tokens SET revoked_at = revoked_at - make_interval(secs => $1)",
        sqlite: "UPDATE refresh_tokens \
                 SET revoked_at = strftime('%Y-%m-%dT%H:%M:%f000Z', revoked_at, -$1 || ' seconds')",
        |pool, sql| sqlx::query(sql)
            .bind(by.as_seconds_f64())
            .execute(pool)
            .await
            .map(drop)
    )?;
    Ok(())
}

pub async fn expire_sessions(db: &Db) -> Result<(), DbError> {
    set_every_row(db, "UPDATE sessions SET expires_at = $1", ago(JUST_EXPIRED)).await
}

pub async fn expire_transfers(db: &Db) -> Result<(), DbError> {
    set_every_row(
        db,
        "UPDATE transfers SET expires_at = $1",
        ago(JUST_EXPIRED),
    )
    .await
}

pub async fn end_login_blocks(db: &Db) -> Result<(), DbError> {
    set_every_row(
        db,
        "UPDATE login_attempts SET blocked_until = $1",
        ago(JUST_EXPIRED),
    )
    .await
}

pub async fn expire_share(db: &Db, share: Uuid) -> Result<(), DbError> {
    on_backend!(db.backend.writer(), |pool| sqlx::query(
        "UPDATE shares SET expires_at = $2 WHERE id = $1"
    )
    .bind(share)
    .bind(ago(JUST_EXPIRED))
    .execute(pool)
    .await
    .map(drop))?;
    Ok(())
}

pub async fn refuse_new_devices(db: &Db) -> Result<(), DbError> {
    on_backend!(
        db.backend.writer(),
        postgres: "CREATE FUNCTION refuse_devices() RETURNS trigger LANGUAGE plpgsql AS \
                   $$ BEGIN RAISE EXCEPTION 'database unavailable'; END $$; \
                   CREATE TRIGGER refuse_devices BEFORE INSERT ON devices \
                   FOR EACH ROW EXECUTE FUNCTION refuse_devices();",
        sqlite: "CREATE TRIGGER refuse_devices BEFORE INSERT ON devices \
                 BEGIN SELECT RAISE(ABORT, 'database unavailable'); END;",
        |pool, sql| sqlx::raw_sql(sql).execute(pool).await.map(drop)
    )?;
    Ok(())
}

pub async fn accept_new_devices(db: &Db) -> Result<(), DbError> {
    on_backend!(
        db.backend.writer(),
        postgres: "DROP TRIGGER refuse_devices ON devices; DROP FUNCTION refuse_devices();",
        sqlite: "DROP TRIGGER refuse_devices;",
        |pool, sql| sqlx::raw_sql(sql).execute(pool).await.map(drop)
    )?;
    Ok(())
}

pub async fn login_failures(db: &Db, username: &str, source: &str) -> Result<i32, DbError> {
    let failures = on_backend!(db.backend.reader(), |pool| sqlx::query_scalar::<_, i32>(
        "SELECT failures FROM login_attempts WHERE username = $1 AND source = $2",
    )
    .bind(username)
    .bind(source)
    .fetch_one(pool)
    .await)?;
    Ok(failures)
}

#[derive(Clone, Copy, Debug)]
pub enum CountedTable {
    Sessions,
    RefreshTokens,
    LoginAttempts,
    PendingLogins,
    WebauthnCeremonies,
    NodeProperties,
    TrashEntries,
}

impl CountedTable {
    fn count_query(self) -> &'static str {
        match self {
            Self::Sessions => "SELECT count(*) FROM sessions",
            Self::RefreshTokens => "SELECT count(*) FROM refresh_tokens",
            Self::LoginAttempts => "SELECT count(*) FROM login_attempts",
            Self::PendingLogins => "SELECT count(*) FROM pending_logins",
            Self::WebauthnCeremonies => "SELECT count(*) FROM webauthn_ceremonies",
            Self::NodeProperties => "SELECT count(*) FROM node_properties",
            Self::TrashEntries => "SELECT count(*) FROM trash_entries",
        }
    }
}

pub async fn count_rows(db: &Db, table: CountedTable) -> Result<i64, DbError> {
    let count = on_backend!(db.backend.reader(), |pool| sqlx::query_scalar::<_, i64>(
        table.count_query()
    )
    .fetch_one(pool)
    .await)?;
    Ok(count)
}

async fn set_every_row(db: &Db, sql: &'static str, time: DbTime) -> Result<(), DbError> {
    on_backend!(db.backend.writer(), |pool| sqlx::query(sql)
        .bind(time)
        .execute(pool)
        .await
        .map(drop))?;
    Ok(())
}

async fn set_one_session(
    db: &Db,
    sql: &'static str,
    session: Uuid,
    by: Duration,
) -> Result<(), DbError> {
    on_backend!(db.backend.writer(), |pool| sqlx::query(sql)
        .bind(session)
        .bind(ago(by))
        .execute(pool)
        .await
        .map(drop))?;
    Ok(())
}
