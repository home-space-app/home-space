use axum::{extract::FromRequestParts, http::request::Parts};

use db::UserId;
use uuid::Uuid;

use super::{AuthUser, Tenant};
use crate::{ApiError, AppState};

#[derive(Clone, Copy, Debug)]
pub struct AdminUser {
    pub id: UserId,
    pub session_id: Uuid,
}

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state).await?;
        let tenant = Tenant::from_request_parts(parts, state).await?;
        tenant.accounts.require_admin(user.id).await?;
        Ok(Self {
            id: user.id,
            session_id: user.session_id,
        })
    }
}
