use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, header::AUTHORIZATION, request::Parts},
};
use uuid::Uuid;

use db::UserId;

use super::Tenant;
use crate::{ApiError, AppState};

const BEARER_PREFIX: &str = "Bearer ";

#[derive(Clone, Copy, Debug)]
pub struct AuthUser {
    pub id: UserId,
    pub session_id: Uuid,
    pub device_id: Option<Uuid>,
    pub token_exp: i64,
}

impl AuthUser {
    pub fn actor(&self) -> files::Actor {
        files::Actor::new(self.id, self.device_id)
    }

    pub async fn from_headers(headers: &HeaderMap, tenant: &Tenant) -> Result<Self, ApiError> {
        let token = headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix(BEARER_PREFIX))
            .ok_or(ApiError::Unauthorized)?;
        let access = tenant
            .auth
            .verify_access(token)
            .await
            .map_err(|_| ApiError::Unauthorized)?;
        Ok(Self {
            id: access.claims.sub,
            session_id: access.claims.sid,
            device_id: access.device_id,
            token_exp: access.claims.exp,
        })
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let tenant = Tenant::from_request_parts(parts, state).await?;
        Self::from_headers(&parts.headers, &tenant).await
    }
}
