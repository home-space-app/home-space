use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use std::fmt;

use db::{Confirmation, SecondFactorState, User, UserId};
use protocol::{AuthMethod, PublicKeyCredential, redact::Redacted};

use super::AuthService;
use crate::{
    AuthError,
    password::MAX_PASSWORD_LEN,
    throttle::{Counter, session_source},
};

const RECENT: Duration = Duration::minutes(10);
#[derive(Clone, Copy)]
pub enum ReauthProof<'a> {
    Password(&'a str),
    Code(&'a str),
    WebAuthn {
        challenge_id: Uuid,
        answer: &'a PublicKeyCredential,
    },
}

impl fmt::Debug for ReauthProof<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password(_) => f.debug_tuple("Password").field(&Redacted).finish(),
            Self::Code(_) => f.debug_tuple("Code").field(&Redacted).finish(),
            Self::WebAuthn {
                challenge_id,
                answer,
            } => f
                .debug_struct("WebAuthn")
                .field("challenge_id", challenge_id)
                .field("answer", answer)
                .finish(),
        }
    }
}

impl AuthService {
    pub async fn reauthenticate(
        &self,
        user_id: UserId,
        session_id: Uuid,
        proof: ReauthProof<'_>,
    ) -> Result<(), AuthError> {
        if self.user(user_id).await?.external {
            return Err(AuthError::ExternalAccount);
        }
        let with = match proof {
            ReauthProof::Password(password) => {
                self.check_current_password(user_id, session_id, password)
                    .await?;
                Confirmation::Password
            }
            ReauthProof::Code(code) => {
                self.check_current_code(user_id, session_id, code).await?;
                Confirmation::SecondFactor
            }
            ReauthProof::WebAuthn {
                challenge_id,
                answer,
            } => {
                self.check_current_key(user_id, session_id, challenge_id, answer)
                    .await?;
                Confirmation::SecondFactor
            }
        };
        self.sessions.confirm(session_id, user_id, with).await
    }

    pub async fn require_recent_sign_in(
        &self,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<(), AuthError> {
        let authentication = self.sessions.authentication(session_id, user_id).await?;
        if is_recent(authentication.authenticated_at) {
            return Ok(());
        }
        let user = self
            .db
            .find_user(user_id)
            .await?
            .ok_or(AuthError::InvalidCredentials)?;
        let mut methods = Vec::with_capacity(3);
        if user.external {
            return Err(AuthError::ReauthenticationRequired { methods });
        }
        if user.password_hash.is_some() {
            methods.push(AuthMethod::Password);
        }
        let factors = self.db.second_factors(user_id).await?;
        methods.extend(factor_proofs(factors));
        Err(AuthError::ReauthenticationRequired { methods })
    }

    pub async fn require_recent_second_factor(
        &self,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<(), AuthError> {
        let factors = self.db.second_factors(user_id).await?;
        if !factors.any() {
            return self.require_recent_sign_in(user_id, session_id).await;
        }
        self.recent_second_factor(user_id, session_id, factors)
            .await
    }

    pub(super) async fn require_second_factor_if_enrolled(
        &self,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<(), AuthError> {
        let factors = self.db.second_factors(user_id).await?;
        if !factors.any() {
            return Ok(());
        }
        self.recent_second_factor(user_id, session_id, factors)
            .await
    }

    async fn recent_second_factor(
        &self,
        user_id: UserId,
        session_id: Uuid,
        factors: SecondFactorState,
    ) -> Result<(), AuthError> {
        let authentication = self.sessions.authentication(session_id, user_id).await?;
        if authentication.second_factor_at.is_some_and(is_recent) {
            return Ok(());
        }
        let methods = if self.user(user_id).await?.external {
            Vec::new()
        } else {
            factor_proofs(factors).collect()
        };
        Err(AuthError::ReauthenticationRequired { methods })
    }

    async fn check_current_code(
        &self,
        user_id: UserId,
        session_id: Uuid,
        code: &str,
    ) -> Result<(), AuthError> {
        let user = self.user(user_id).await?;
        let attempt = self
            .throttle
            .admit(vec![session_counter(&user, session_id)])
            .await?;
        let checked = self.check_totp(&user, code).await;
        attempt
            .settle(checked, |err| matches!(err, AuthError::InvalidCode))
            .await
    }

    async fn check_current_key(
        &self,
        user_id: UserId,
        session_id: Uuid,
        challenge_id: Uuid,
        answer: &PublicKeyCredential,
    ) -> Result<(), AuthError> {
        let user = self.user(user_id).await?;
        let attempt = self
            .throttle
            .admit(vec![session_counter(&user, session_id)])
            .await?;
        let checked = self
            .check_reauth_webauthn(user_id, challenge_id, answer)
            .await;
        attempt
            .settle(checked, |err| matches!(err, AuthError::WebAuthnFailed))
            .await
    }

    pub(super) async fn check_current_password(
        &self,
        user_id: UserId,
        session_id: Uuid,
        current: &str,
    ) -> Result<(), AuthError> {
        let user = self
            .db
            .find_user(user_id)
            .await?
            .ok_or(AuthError::InvalidCredentials)?;
        let counter = session_counter(&user, session_id);
        let hash = user.password_hash.ok_or(AuthError::NoPassword)?;
        if current.len() > MAX_PASSWORD_LEN {
            return Err(AuthError::WrongPassword);
        }
        let attempt = self.throttle.admit(vec![counter]).await?;
        let checked = match self.hasher.verify(current, hash).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(AuthError::WrongPassword),
            Err(err) => Err(err),
        };
        attempt
            .settle(checked, |err| matches!(err, AuthError::WrongPassword))
            .await
    }
}

fn is_recent(at: OffsetDateTime) -> bool {
    OffsetDateTime::now_utc() - at <= RECENT
}

fn session_counter(user: &User, session_id: Uuid) -> Counter {
    Counter::key(
        user.tenant_id,
        user.username.as_str(),
        session_source(session_id),
    )
}

fn factor_proofs(factors: SecondFactorState) -> impl Iterator<Item = AuthMethod> {
    [
        (factors.totp, AuthMethod::Totp),
        (factors.webauthn > 0, AuthMethod::Webauthn),
    ]
    .into_iter()
    .filter_map(|(has, name)| has.then_some(name))
}
