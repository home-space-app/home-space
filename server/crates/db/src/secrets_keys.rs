use crate::{
    Db, DbError, TenantId, UserId,
    backend::{Conn, DbTx, Either},
    params::DbTime,
};

#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct SealedTotp {
    pub user: UserId,
    pub sealed: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SealedSecrets {
    pub totp: Vec<SealedTotp>,
}

impl SealedSecrets {
    pub fn is_empty(&self) -> bool {
        self.totp.is_empty()
    }
}

pub struct SecretsRotation {
    tx: DbTx,
    tenant: TenantId,
    pub check: Option<Vec<u8>>,
    pub sealed: SealedSecrets,
}

impl Db {
    pub async fn secrets_key_check(&self, tenant: TenantId) -> Result<Option<Vec<u8>>, DbError> {
        let check = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_scalar::<_, Vec<u8>>(SECRETS_KEY_CHECK)
                .bind(tenant)
                .fetch_optional(pool)
                .await
        })?;
        Ok(check)
    }

    pub async fn record_secrets_key_check(
        &self,
        tenant: TenantId,
        sealed: &[u8],
    ) -> Result<bool, DbError> {
        let recorded = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO secrets_key_checks (tenant_id, sealed) VALUES ($1, $2) \
             ON CONFLICT (tenant_id) DO NOTHING",
        )
        .bind(tenant)
        .bind(sealed)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(recorded == 1)
    }

    pub async fn sealed_secrets(&self, tenant: TenantId) -> Result<SealedSecrets, DbError> {
        let totp = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, SealedTotp>(SEALED_TOTP)
                .bind(tenant)
                .fetch_all(pool)
                .await
        })?;
        Ok(SealedSecrets { totp })
    }

    pub async fn end_tenant_sessions(&self, tenant: TenantId) -> Result<u64, DbError> {
        let ended = on_backend!(self.backend.writer(), |pool| sqlx::query(
            END_TENANT_SESSIONS
        )
        .bind(tenant)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(ended)
    }

    pub async fn begin_secrets_rotation(
        &self,
        tenant: TenantId,
    ) -> Result<SecretsRotation, DbError> {
        let mut tx = self.begin().await?;
        if let Either::Postgres(conn) = tx.conn() {
            sqlx::query(
                "LOCK TABLE user_totp, secrets_key_checks \
                 IN SHARE ROW EXCLUSIVE MODE",
            )
            .execute(conn)
            .await?;
        }
        let check = on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, Vec<u8>>(
            SECRETS_KEY_CHECK
        )
        .bind(tenant)
        .fetch_optional(conn)
        .await)?;
        let sealed = read_sealed(tx.conn(), tenant).await?;
        Ok(SecretsRotation {
            tx,
            tenant,
            check,
            sealed,
        })
    }
}

impl SecretsRotation {
    pub async fn finish(mut self, check: &[u8], resealed: &SealedSecrets) -> Result<u64, DbError> {
        if !same_rows(&self.sealed, resealed) {
            return Err(DbError::Stale);
        }
        for totp in &resealed.totp {
            on_backend!(self.tx.conn(), |conn| sqlx::query(
                "UPDATE user_totp SET secret = $3 WHERE tenant_id = $1 AND user_id = $2"
            )
            .bind(self.tenant)
            .bind(totp.user)
            .bind(&totp.sealed)
            .execute(conn)
            .await
            .map(drop))?;
        }
        on_backend!(self.tx.conn(), |conn| sqlx::query(
            "INSERT INTO secrets_key_checks (tenant_id, sealed) VALUES ($1, $2) \
             ON CONFLICT (tenant_id) DO UPDATE SET sealed = EXCLUDED.sealed, created_at = $3",
        )
        .bind(self.tenant)
        .bind(check)
        .bind(DbTime::now())
        .execute(conn)
        .await
        .map(drop))?;
        let ended = on_backend!(self.tx.conn(), |conn| sqlx::query(END_TENANT_SESSIONS)
            .bind(self.tenant)
            .execute(conn)
            .await
            .map(|done| done.rows_affected()))?;
        self.tx.commit().await?;
        Ok(ended)
    }
}

fn same_rows(sealed: &SealedSecrets, resealed: &SealedSecrets) -> bool {
    let totp = sealed.totp.iter().map(|row| row.user);
    totp.eq(resealed.totp.iter().map(|row| row.user))
}

const SECRETS_KEY_CHECK: &str = "SELECT sealed FROM secrets_key_checks WHERE tenant_id = $1";

const SEALED_TOTP: &str = "SELECT user_id AS user, secret AS sealed FROM user_totp \
     WHERE tenant_id = $1 ORDER BY user_id";

const END_TENANT_SESSIONS: &str =
    "DELETE FROM sessions WHERE user_id IN (SELECT id FROM users WHERE tenant_id = $1)";

async fn read_sealed(conn: Conn<'_>, tenant: TenantId) -> Result<SealedSecrets, DbError> {
    let totp = on_backend!(conn, |conn| sqlx::query_as::<_, SealedTotp>(SEALED_TOTP)
        .bind(tenant)
        .fetch_all(conn)
        .await)?;
    Ok(SealedSecrets { totp })
}

#[cfg(test)]
mod tests;
