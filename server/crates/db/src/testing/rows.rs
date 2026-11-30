use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::{Db, DbError, TenantId, UserId, params::DbTime};

const JUST_EXPIRED: Duration = Duration::minutes(1);

fn ago(duration: Duration) -> DbTime {
    DbTime(OffsetDateTime::now_utc() - duration)
}

pub async fn add_tenant(db: &Db, name: &str) -> Result<TenantId, DbError> {
    let id = sqlx::query_scalar("INSERT INTO tenants (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(db.pg()?)
        .await?;
    Ok(TenantId(id))
}

pub async fn link_identity(
    db: &Db,
    user: UserId,
    issuer: &str,
    subject: &str,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO user_identities (tenant_id, issuer, subject, user_id) \
         SELECT tenant_id, $2, $3, id FROM users WHERE id = $1",
    )
    .bind(user)
    .bind(issuer)
    .bind(subject)
    .execute(db.pg()?)
    .await?;
    Ok(())
}

pub async fn copy_password(db: &Db, from: UserId, to: UserId) -> Result<(), DbError> {
    sqlx::query(
        "UPDATE users SET password_hash = (SELECT password_hash FROM users WHERE id = $1) \
         WHERE id = $2",
    )
    .bind(from)
    .bind(to)
    .execute(db.pg()?)
    .await?;
    Ok(())
}

pub async fn remove_password(db: &Db, user: UserId) -> Result<(), DbError> {
    sqlx::query("UPDATE users SET password_hash = NULL WHERE id = $1")
        .bind(user)
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn session_auth_methods(db: &Db) -> Result<Vec<Vec<String>>, DbError> {
    let methods = sqlx::query_scalar("SELECT auth_methods FROM sessions ORDER BY created_at")
        .fetch_all(db.pg()?)
        .await?;
    Ok(methods)
}

pub async fn backdate_authentication(db: &Db, by: Duration) -> Result<(), DbError> {
    sqlx::query("UPDATE sessions SET authenticated_at = $1")
        .bind(ago(by))
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn backdate_session_authentication(
    db: &Db,
    session: Uuid,
    by: Duration,
) -> Result<(), DbError> {
    sqlx::query("UPDATE sessions SET authenticated_at = $2 WHERE id = $1")
        .bind(session)
        .bind(ago(by))
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn backdate_second_factor(db: &Db, by: Duration) -> Result<(), DbError> {
    sqlx::query("UPDATE sessions SET second_factor_at = $1")
        .bind(ago(by))
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn backdate_session_second_factor(
    db: &Db,
    session: Uuid,
    by: Duration,
) -> Result<(), DbError> {
    sqlx::query("UPDATE sessions SET second_factor_at = $2 WHERE id = $1")
        .bind(session)
        .bind(ago(by))
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn backdate_refresh_token_revocations(db: &Db, by: Duration) -> Result<(), DbError> {
    sqlx::query("UPDATE refresh_tokens SET revoked_at = revoked_at - $1")
        .bind(by)
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn expire_sessions(db: &Db) -> Result<(), DbError> {
    sqlx::query("UPDATE sessions SET expires_at = $1")
        .bind(ago(JUST_EXPIRED))
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn expire_share(db: &Db, share: Uuid) -> Result<(), DbError> {
    sqlx::query("UPDATE shares SET expires_at = $2 WHERE id = $1")
        .bind(share)
        .bind(ago(JUST_EXPIRED))
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn expire_transfers(db: &Db) -> Result<(), DbError> {
    sqlx::query("UPDATE transfers SET expires_at = $1")
        .bind(ago(JUST_EXPIRED))
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn end_login_blocks(db: &Db) -> Result<(), DbError> {
    sqlx::query("UPDATE login_attempts SET blocked_until = $1")
        .bind(ago(JUST_EXPIRED))
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn refuse_new_devices(db: &Db) -> Result<(), DbError> {
    sqlx::raw_sql(
        "CREATE FUNCTION refuse_devices() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'database unavailable'; END $$; \
         CREATE TRIGGER refuse_devices BEFORE INSERT ON devices \
         FOR EACH ROW EXECUTE FUNCTION refuse_devices();",
    )
    .execute(db.pg()?)
    .await?;
    Ok(())
}

pub async fn accept_new_devices(db: &Db) -> Result<(), DbError> {
    sqlx::raw_sql("DROP TRIGGER refuse_devices ON devices; DROP FUNCTION refuse_devices();")
        .execute(db.pg()?)
        .await?;
    Ok(())
}

pub async fn login_failures(db: &Db, username: &str, source: &str) -> Result<i32, DbError> {
    let failures = sqlx::query_scalar(
        "SELECT failures FROM login_attempts WHERE username = $1 AND source = $2",
    )
    .bind(username)
    .bind(source)
    .fetch_one(db.pg()?)
    .await?;
    Ok(failures)
}

#[derive(Clone, Copy, Debug)]
pub enum CountedTable {
    Sessions,
    LoginAttempts,
    NodeProperties,
}

impl CountedTable {
    fn count_query(self) -> &'static str {
        match self {
            Self::Sessions => "SELECT count(*) FROM sessions",
            Self::LoginAttempts => "SELECT count(*) FROM login_attempts",
            Self::NodeProperties => "SELECT count(*) FROM node_properties",
        }
    }
}

pub async fn count_rows(db: &Db, table: CountedTable) -> Result<i64, DbError> {
    let count = sqlx::query_scalar(table.count_query())
        .fetch_one(db.pg()?)
        .await?;
    Ok(count)
}
