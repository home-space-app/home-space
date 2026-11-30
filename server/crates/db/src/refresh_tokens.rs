use uuid::Uuid;

use crate::{Db, DbError, RefreshToken, TenantId, params::DbTime};

macro_rules! token_columns {
    () => {
        "t.id, t.user_id, t.family_id, t.token_hash, t.expires_at, t.revoked_at"
    };
}

impl Db {
    pub async fn find_refresh_token(
        &self,
        tenant: TenantId,
        token_hash: &[u8],
    ) -> Result<Option<RefreshToken>, DbError> {
        let token = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            RefreshToken,
        >(concat!(
            "SELECT ",
            token_columns!(),
            " FROM refresh_tokens t JOIN users u ON u.id = t.user_id \
             WHERE t.token_hash = $1 AND u.tenant_id = $2"
        ))
        .bind(token_hash)
        .bind(tenant)
        .fetch_optional(pool)
        .await)?;
        Ok(token)
    }

    pub async fn revoke_refresh_token(&self, id: Uuid) -> Result<bool, DbError> {
        let updated = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE refresh_tokens SET revoked_at = $2 WHERE id = $1 AND revoked_at IS NULL",
        )
        .bind(id)
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(updated == 1)
    }
}
