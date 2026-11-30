use sqlx::FromRow;
use time::OffsetDateTime;

use crate::{Db, DbError, TenantId, params::DbTime};

#[derive(Clone, Debug, FromRow)]
pub struct OidcPending {
    pub nonce: String,
    pub idp_pkce_verifier: String,
    pub client_redirect: String,
    pub client_challenge: String,
}

impl Db {
    pub async fn insert_oidc_pending(
        &self,
        tenant: TenantId,
        state_hash: &[u8],
        pending: &OidcPending,
        expires_at: OffsetDateTime,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO oidc_pending \
             (tenant_id, state_hash, nonce, idp_pkce_verifier, client_redirect, client_challenge, \
             expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(tenant)
        .bind(state_hash)
        .bind(&pending.nonce)
        .bind(&pending.idp_pkce_verifier)
        .bind(&pending.client_redirect)
        .bind(&pending.client_challenge)
        .bind(DbTime(expires_at))
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn take_oidc_pending(
        &self,
        tenant: TenantId,
        state_hash: &[u8],
    ) -> Result<Option<OidcPending>, DbError> {
        let pending = on_backend!(self.backend.writer(), |pool| {
            sqlx::query_as::<_, OidcPending>(
                "DELETE FROM oidc_pending \
             WHERE tenant_id = $1 AND state_hash = $2 AND expires_at > $3 \
             RETURNING nonce, idp_pkce_verifier, client_redirect, client_challenge",
            )
            .bind(tenant)
            .bind(state_hash)
            .bind(DbTime::now())
            .fetch_optional(pool)
            .await
        })?;
        Ok(pending)
    }

    pub async fn prune_sign_ins(&self) -> Result<u64, DbError> {
        let now = DbTime::now();
        let mut removed = 0;
        for query in [
            "DELETE FROM oidc_pending WHERE expires_at <= $1",
            "DELETE FROM browser_logins WHERE expires_at <= $1",
            "DELETE FROM login_codes WHERE expires_at <= $1",
            "DELETE FROM pending_logins WHERE expires_at <= $1",
            "DELETE FROM webauthn_ceremonies WHERE expires_at <= $1",
        ] {
            removed += on_backend!(self.backend.writer(), |pool| sqlx::query(query)
                .bind(now)
                .execute(pool)
                .await
                .map(|done| done.rows_affected()))?;
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::*;

    #[db::test]
    async fn a_pending_sign_in_comes_back_only_to_its_tenant(db: Db) {
        let other = crate::tenants::add_test_tenant(&db).await;
        let pending = OidcPending {
            nonce: "nonce".to_owned(),
            idp_pkce_verifier: "verifier".to_owned(),
            client_redirect: "https://files.example/".to_owned(),
            client_challenge: "challenge".to_owned(),
        };
        let expires_at = OffsetDateTime::now_utc() + Duration::minutes(10);
        db.insert_oidc_pending(TenantId::DEFAULT, b"state", &pending, expires_at)
            .await
            .expect("insert");
        let elsewhere = db.take_oidc_pending(other, b"state").await.expect("db");
        assert!(elsewhere.is_none());
        let here = db
            .take_oidc_pending(TenantId::DEFAULT, b"state")
            .await
            .expect("db")
            .expect("still there for its own tenant");
        assert_eq!(here.nonce, "nonce");
    }
}
