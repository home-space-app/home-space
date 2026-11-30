use protocol::WebAuthnKind;
use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

#[cfg(test)]
use crate::SecondFactorState;
use crate::second_factors::{has_totp, has_webauthn, remove_factors, replace_codes};
use crate::{
    Db, DbError, TenantId, UserId,
    backend::Either,
    params::{DbTime, JsonText, TextList},
};

pub const MAX_WEBAUTHN_CREDENTIALS: u16 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum CeremonyKind {
    AddPasskey,
    AddSecurityKey,
    SignIn,
    Reauthenticate,
}

impl CeremonyKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::AddPasskey => "add_passkey",
            Self::AddSecurityKey => "add_security_key",
            Self::SignIn => "sign_in",
            Self::Reauthenticate => "reauthenticate",
        }
    }
}

macro_rules! take_ceremony {
    ($backend:ident) => {
        concat!(
            "DELETE FROM webauthn_ceremonies \
             WHERE id = $1 AND tenant_id = $2 AND kind ",
            in_texts!($backend, "$3"),
            " AND expires_at > $4 \
             RETURNING kind, user_id, origin, CAST(state AS TEXT) AS state"
        )
    };
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct StoredCredential {
    pub id: Uuid,
    pub user_id: UserId,
    pub credential_id: Vec<u8>,
    pub credential: String,
    pub kind: WebAuthnKind,
    pub rp_id: String,
    pub name: String,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug)]
pub struct NewCredential<'a> {
    pub id: Uuid,
    pub credential_id: &'a [u8],
    pub credential: &'a str,
    pub kind: WebAuthnKind,
    pub rp_id: &'a str,
    pub name: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub struct NewCeremony<'a> {
    pub id: Uuid,
    pub user: Option<UserId>,
    pub kind: CeremonyKind,
    pub origin: &'a str,
    pub state: &'a str,
    pub expires_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Ceremony {
    pub kind: CeremonyKind,
    pub user_id: Option<UserId>,
    pub origin: String,
    pub state: String,
}

macro_rules! credential_select {
    () => {
        "SELECT id, user_id, credential_id, CAST(credential AS TEXT) AS credential, kind, rp_id, \
         name, \
         created_at, last_used_at FROM user_webauthn"
    };
}

impl Db {
    pub async fn webauthn_handle(&self, user: UserId, new: Uuid) -> Result<Uuid, DbError> {
        let handle = on_backend!(self.backend.writer(), |pool| sqlx::query_scalar::<_, Uuid>(
            "UPDATE users SET webauthn_handle = COALESCE(webauthn_handle, $2) \
             WHERE id = $1 RETURNING webauthn_handle",
        )
        .bind(user)
        .bind(new)
        .fetch_optional(pool)
        .await)?;
        handle.ok_or(DbError::NotFound)
    }

    pub async fn user_by_webauthn_handle(
        &self,
        tenant: TenantId,
        handle: Uuid,
    ) -> Result<Option<UserId>, DbError> {
        let user = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_scalar::<_, UserId>(
                "SELECT id FROM users WHERE tenant_id = $1 AND webauthn_handle = $2",
            )
            .bind(tenant)
            .bind(handle)
            .fetch_optional(pool)
            .await
        })?;
        Ok(user)
    }

    pub async fn webauthn_credentials(
        &self,
        user: UserId,
    ) -> Result<Vec<StoredCredential>, DbError> {
        let credentials = on_backend!(self.backend.writer(), |pool| sqlx::query_as::<
            _,
            StoredCredential,
        >(concat!(
            credential_select!(),
            " WHERE user_id = $1 \
             ORDER BY created_at, id"
        ))
        .bind(user)
        .fetch_all(pool)
        .await)?;
        Ok(credentials)
    }

    pub async fn webauthn_credential_by_id(
        &self,
        tenant: TenantId,
        credential_id: &[u8],
    ) -> Result<Option<StoredCredential>, DbError> {
        let credential = on_backend!(self.backend.writer(), |pool| sqlx::query_as::<
            _,
            StoredCredential,
        >(concat!(
            credential_select!(),
            " \
             WHERE tenant_id = $1 AND credential_id = $2"
        ))
        .bind(tenant)
        .bind(credential_id)
        .fetch_optional(pool)
        .await)?;
        Ok(credential)
    }

    pub async fn tenant_has_passkeys(
        &self,
        tenant: TenantId,
        rp_id: &str,
    ) -> Result<bool, DbError> {
        let found = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM user_webauthn \
             WHERE tenant_id = $1 AND kind = 'passkey' AND rp_id = $2)",
        )
        .bind(tenant)
        .bind(rp_id)
        .fetch_one(pool)
        .await)?;
        Ok(found)
    }

    pub async fn add_webauthn_credential(
        &self,
        tenant: TenantId,
        user: UserId,
        credential: NewCredential<'_>,
        recovery_codes: &[Vec<u8>],
    ) -> Result<bool, DbError> {
        let mut tx = self.begin().await?;
        if let Either::Postgres(conn) = tx.conn() {
            sqlx::query("SELECT id FROM users WHERE id = $1 FOR UPDATE")
                .bind(user)
                .execute(conn)
                .await?;
        }
        let count: i64 = on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_webauthn WHERE user_id = $1"
        )
        .bind(user)
        .fetch_one(conn)
        .await)?;
        if count >= i64::from(MAX_WEBAUTHN_CREDENTIALS) {
            return Err(DbError::Conflict);
        }
        let first = count == 0 && !has_totp(tx.conn(), user).await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO user_webauthn \
             (id, tenant_id, user_id, credential_id, credential, kind, rp_id, name) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(credential.id)
        .bind(tenant)
        .bind(user)
        .bind(credential.credential_id)
        .bind(JsonText(credential.credential))
        .bind(credential.kind)
        .bind(credential.rp_id)
        .bind(credential.name)
        .execute(conn)
        .await
        .map(drop))?;
        if first {
            replace_codes(tx.conn(), tenant, user, recovery_codes).await?;
        }
        tx.commit().await?;
        Ok(first)
    }

    pub async fn rename_webauthn_credential(
        &self,
        user: UserId,
        id: Uuid,
        name: &str,
    ) -> Result<(), DbError> {
        let renamed = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE user_webauthn SET name = $3 WHERE user_id = $1 AND id = $2"
        )
        .bind(user)
        .bind(id)
        .bind(name)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        if renamed == 0 {
            return Err(DbError::NotFound);
        }
        Ok(())
    }

    pub async fn remove_webauthn_credential(&self, user: UserId, id: Uuid) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let removed = on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM user_webauthn WHERE user_id = $1 AND id = $2"
        )
        .bind(user)
        .bind(id)
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        if removed == 0 {
            return Err(DbError::NotFound);
        }
        if !has_webauthn(tx.conn(), user).await? && !has_totp(tx.conn(), user).await? {
            remove_factors(tx.conn(), user).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn touch_webauthn_credential(
        &self,
        id: Uuid,
        credential: Option<&str>,
        counter: u32,
    ) -> Result<bool, DbError> {
        let touched = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE user_webauthn SET last_used_at = $4, \
             credential = COALESCE($2, credential) \
             WHERE id = $1 AND (CAST(credential->>'counter' AS BIGINT) < $3 \
             OR ($3 = 0 AND CAST(credential->>'counter' AS BIGINT) = 0))",
        )
        .bind(id)
        .bind(credential.map(JsonText))
        .bind(i64::from(counter))
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(touched == 1)
    }

    pub async fn insert_webauthn_ceremony(
        &self,
        tenant: TenantId,
        ceremony: NewCeremony<'_>,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| {
            sqlx::query(
            "INSERT INTO webauthn_ceremonies (id, tenant_id, user_id, kind, origin, state, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ceremony.id)
        .bind(tenant)
        .bind(ceremony.user)
        .bind(ceremony.kind)
        .bind(ceremony.origin)
        .bind(JsonText(ceremony.state))
        .bind(DbTime(ceremony.expires_at))
        .execute(pool)
.await
.map(drop)
        })?;
        Ok(())
    }

    pub async fn take_webauthn_ceremony(
        &self,
        tenant: TenantId,
        id: Uuid,
        kinds: &[CeremonyKind],
    ) -> Result<Option<Ceremony>, DbError> {
        let kinds = kinds.iter().map(|kind| kind.as_str()).collect::<TextList>();
        let ceremony = on_backend!(
            self.backend.writer(),
            postgres: take_ceremony!(postgres),
            sqlite: take_ceremony!(sqlite),
            |pool, sql| sqlx::query_as::<_, Ceremony>(sql)
                .bind(id)
                .bind(tenant)
                .bind(&kinds)
                .bind(DbTime::now())
                .fetch_optional(pool)
                .await
        )?;
        Ok(ceremony)
    }
}

#[cfg(test)]
mod tests;
