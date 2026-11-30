use sqlx::FromRow;
use time::OffsetDateTime;

use crate::{
    Db, DbError, TenantId, UserId,
    backend::{Conn, Either},
    params::{DbTime, JsonText},
};

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct StoredTotp {
    pub secret: Vec<u8>,
    pub last_step: i64,
    pub confirmed_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, FromRow)]
pub struct SecondFactorState {
    pub totp: bool,
    pub webauthn: i64,
    pub recovery_codes_left: i64,
}

impl SecondFactorState {
    pub fn any(&self) -> bool {
        self.totp || self.webauthn > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct PendingLogin {
    pub user_id: UserId,
    pub attempts: i32,
    pub webauthn_state: Option<String>,
    pub webauthn_origin: Option<String>,
}

impl Db {
    pub async fn start_totp(
        &self,
        tenant: TenantId,
        user: UserId,
        secret: &[u8],
    ) -> Result<(), DbError> {
        let stored = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO user_totp (tenant_id, user_id, secret) VALUES ($1, $2, $3) \
             ON CONFLICT (user_id) DO UPDATE \
             SET secret = EXCLUDED.secret, last_step = 0, created_at = $4 \
             WHERE user_totp.confirmed_at IS NULL",
        )
        .bind(tenant)
        .bind(user)
        .bind(secret)
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        if stored == 0 {
            return Err(DbError::Conflict);
        }
        Ok(())
    }

    pub async fn totp(&self, user: UserId) -> Result<Option<StoredTotp>, DbError> {
        let totp = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, StoredTotp>(
                "SELECT secret, last_step, confirmed_at FROM user_totp WHERE user_id = $1",
            )
            .bind(user)
            .fetch_optional(pool)
            .await
        })?;
        Ok(totp)
    }

    pub async fn confirm_totp(
        &self,
        tenant: TenantId,
        user: UserId,
        step: i64,
        recovery_codes: &[Vec<u8>],
    ) -> Result<bool, DbError> {
        let mut tx = self.begin().await?;
        let confirmed = on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE user_totp SET confirmed_at = $3, last_step = $2 \
             WHERE user_id = $1 AND confirmed_at IS NULL AND last_step < $2",
        )
        .bind(user)
        .bind(step)
        .bind(DbTime::now())
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        if confirmed == 0 {
            return Err(DbError::NotFound);
        }
        let first = !has_webauthn(tx.conn(), user).await?;
        if first {
            replace_codes(tx.conn(), tenant, user, recovery_codes).await?;
        }
        tx.commit().await?;
        Ok(first)
    }

    pub async fn accept_totp_step(&self, user: UserId, step: i64) -> Result<bool, DbError> {
        let accepted = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE user_totp SET last_step = $2 \
             WHERE user_id = $1 AND confirmed_at IS NOT NULL AND last_step < $2",
        )
        .bind(user)
        .bind(step)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(accepted == 1)
    }

    pub async fn replace_recovery_codes(
        &self,
        tenant: TenantId,
        user: UserId,
        codes: &[Vec<u8>],
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        replace_codes(tx.conn(), tenant, user, codes).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn use_recovery_code(&self, user: UserId, hash: &[u8]) -> Result<bool, DbError> {
        let used = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE user_recovery_codes SET used_at = $3 \
             WHERE user_id = $1 AND code_hash = $2 AND used_at IS NULL",
        )
        .bind(user)
        .bind(hash)
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(used == 1)
    }

    pub async fn second_factors(&self, user: UserId) -> Result<SecondFactorState, DbError> {
        let state = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            SecondFactorState,
        >(
            "SELECT EXISTS (SELECT 1 FROM user_totp \
                WHERE user_id = $1 AND confirmed_at IS NOT NULL) AS totp, \
             (SELECT COUNT(*) FROM user_webauthn WHERE user_id = $1) AS webauthn, \
             (SELECT COUNT(*) FROM user_recovery_codes \
                WHERE user_id = $1 AND used_at IS NULL) AS recovery_codes_left",
        )
        .bind(user)
        .fetch_one(pool)
        .await)?;
        Ok(state)
    }

    pub async fn remove_totp(&self, user: UserId) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM user_totp WHERE user_id = $1"
        )
        .bind(user)
        .execute(conn)
        .await
        .map(drop))?;
        if !has_webauthn(tx.conn(), user).await? {
            remove_factors(tx.conn(), user).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn reset_second_factors(
        &self,
        tenant: TenantId,
        user: UserId,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let exists = on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM users WHERE id = $1 AND tenant_id = $2)",
        )
        .bind(user)
        .bind(tenant)
        .fetch_one(conn)
        .await)?;
        if !exists {
            return Err(DbError::NotFound);
        }
        remove_factors(tx.conn(), user).await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM sessions WHERE user_id = $1"
        )
        .bind(user)
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn insert_pending_login(
        &self,
        tenant: TenantId,
        token_hash: &[u8],
        user: UserId,
        expires_at: OffsetDateTime,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO pending_logins (token_hash, tenant_id, user_id, expires_at) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(token_hash)
        .bind(tenant)
        .bind(user)
        .bind(DbTime(expires_at))
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn pending_login(
        &self,
        tenant: TenantId,
        token_hash: &[u8],
    ) -> Result<Option<PendingLogin>, DbError> {
        let pending = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            PendingLogin,
        >(
            "SELECT user_id, attempts, CAST(webauthn_state AS TEXT) AS webauthn_state, \
             webauthn_origin FROM pending_logins \
             WHERE tenant_id = $1 AND token_hash = $2 AND expires_at > $3",
        )
        .bind(tenant)
        .bind(token_hash)
        .bind(DbTime::now())
        .fetch_optional(pool)
        .await)?;
        Ok(pending)
    }

    pub async fn count_pending_login_failure(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<i32>, DbError> {
        let attempts = on_backend!(self.backend.writer(), |pool| sqlx::query_scalar::<_, i32>(
            "UPDATE pending_logins SET attempts = attempts + 1 WHERE token_hash = $1 \
             RETURNING attempts",
        )
        .bind(token_hash)
        .fetch_optional(pool)
        .await)?;
        Ok(attempts)
    }

    pub async fn set_pending_webauthn(
        &self,
        token_hash: &[u8],
        origin: &str,
        state: &str,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE pending_logins SET webauthn_origin = $2, webauthn_state = $3 \
             WHERE token_hash = $1",
        )
        .bind(token_hash)
        .bind(origin)
        .bind(JsonText(state))
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn take_pending_login(&self, token_hash: &[u8]) -> Result<bool, DbError> {
        let taken = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM pending_logins WHERE token_hash = $1"
        )
        .bind(token_hash)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(taken == 1)
    }
}

pub(crate) async fn replace_codes(
    mut conn: Conn<'_>,
    tenant: TenantId,
    user: UserId,
    codes: &[Vec<u8>],
) -> Result<(), DbError> {
    on_backend!(conn.reborrow(), |conn| sqlx::query(
        "DELETE FROM user_recovery_codes WHERE user_id = $1"
    )
    .bind(user)
    .execute(conn)
    .await
    .map(drop))?;
    match conn {
        Either::Postgres(conn) => {
            sqlx::query(
                "INSERT INTO user_recovery_codes (tenant_id, user_id, code_hash) \
                 SELECT $1, $2, code_hash FROM UNNEST($3::BYTEA[]) AS codes (code_hash)",
            )
            .bind(tenant)
            .bind(user)
            .bind(codes)
            .execute(conn)
            .await?;
        }
        Either::Sqlite(conn) => {
            for code in codes {
                sqlx::query(
                    "INSERT INTO user_recovery_codes (tenant_id, user_id, code_hash) \
                     VALUES ($1, $2, $3)",
                )
                .bind(tenant)
                .bind(user)
                .bind(code)
                .execute(&mut *conn)
                .await?;
            }
        }
    }
    Ok(())
}

pub(crate) async fn has_webauthn(conn: Conn<'_>, user: UserId) -> Result<bool, DbError> {
    let has = on_backend!(conn, |conn| sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM user_webauthn WHERE user_id = $1)"
    )
    .bind(user)
    .fetch_one(conn)
    .await)?;
    Ok(has)
}

pub(crate) async fn has_totp(conn: Conn<'_>, user: UserId) -> Result<bool, DbError> {
    let has = on_backend!(conn, |conn| {
        sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM user_totp WHERE user_id = $1 AND confirmed_at IS NOT NULL)",
    )
    .bind(user)
    .fetch_one(conn)
    .await
    })?;
    Ok(has)
}

pub(crate) async fn remove_factors(mut conn: Conn<'_>, user: UserId) -> Result<(), DbError> {
    for query in [
        "DELETE FROM user_totp WHERE user_id = $1",
        "DELETE FROM user_webauthn WHERE user_id = $1",
        "DELETE FROM user_recovery_codes WHERE user_id = $1",
        "DELETE FROM pending_logins WHERE user_id = $1",
        "DELETE FROM webauthn_ceremonies WHERE user_id = $1",
    ] {
        on_backend!(conn.reborrow(), |conn| sqlx::query(query)
            .bind(user)
            .execute(conn)
            .await
            .map(drop))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
