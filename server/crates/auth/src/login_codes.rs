use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use time::{Duration, OffsetDateTime};

use db::{Authentication, Db, LoginCode, TenantId, UserId};

use crate::{AuthError, oidc::verifier_matches, token::hash_refresh_token};

const LOGIN_CODE_TTL: Duration = Duration::seconds(60);
const RANDOM_TOKEN_BYTES: usize = 32;

#[derive(Clone, Debug)]
pub(crate) struct LoginCodes {
    db: Db,
    tenant: TenantId,
}

impl LoginCodes {
    pub(crate) fn new(db: Db, tenant: TenantId) -> Self {
        Self { db, tenant }
    }

    pub(crate) async fn issue(
        &self,
        user_id: UserId,
        challenge: &str,
        authentication: Authentication,
    ) -> Result<String, AuthError> {
        let code = random_token();
        let stored = LoginCode {
            user_id,
            client_challenge: challenge.to_owned(),
            authentication,
        };
        self.db
            .insert_login_code(
                self.tenant,
                &hash_refresh_token(&code),
                &stored,
                OffsetDateTime::now_utc() + LOGIN_CODE_TTL,
            )
            .await?;
        Ok(code)
    }

    pub(crate) async fn redeem(
        &self,
        code: &str,
        code_verifier: &str,
    ) -> Result<(UserId, Authentication), AuthError> {
        let stored = self
            .db
            .take_login_code(self.tenant, &hash_refresh_token(code))
            .await?
            .ok_or(AuthError::LoginCodeInvalid)?;
        if verifier_matches(code_verifier, &stored.client_challenge) {
            Ok((stored.user_id, stored.authentication))
        } else {
            Err(AuthError::LoginCodeInvalid)
        }
    }
}

pub(crate) fn random_token() -> String {
    let mut bytes = [0u8; RANDOM_TOKEN_BYTES];
    rand::fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
