use std::{fmt, net::IpAddr, sync::Arc};

use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use db::{DbError, PendingLogin, SecondFactorState, User, UserId};
use protocol::{
    AuthMethod, DeviceInfo, PublicKeyCredential, RecoveryCodes, TokenPair, TotpEnrolment,
    redact::Redacted,
};

use super::AuthService;
use crate::{
    AuthError, SecretBox,
    login_codes::random_token,
    recovery_codes,
    sessions::{OTP_METHOD, PASSWORD_METHOD, RECOVERY_METHOD, signed_in_now_with},
    throttle::{Counter, attempt_source},
    token::hash_refresh_token,
    totp,
};

const LOGIN_TOKEN_TTL: Duration = Duration::minutes(5);
const MAX_CODE_FAILURES: i32 = 5;
const SECOND_FACTOR_SOURCE: &str = "2fa";
const TOTP_ISSUER: &str = "Home Space";

#[derive(Clone, Copy)]
pub enum SecondFactorProof<'a> {
    Totp(&'a str),
    Recovery(&'a str),
    WebAuthn(&'a PublicKeyCredential),
}

impl fmt::Debug for SecondFactorProof<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Totp(_) => f.debug_tuple("Totp").field(&Redacted).finish(),
            Self::Recovery(_) => f.debug_tuple("Recovery").field(&Redacted).finish(),
            Self::WebAuthn(answer) => f.debug_tuple("WebAuthn").field(answer).finish(),
        }
    }
}

impl AuthService {
    #[must_use]
    pub fn with_secrets_key(mut self, keys: Option<Arc<SecretBox>>) -> Self {
        self.secret_box = keys;
        self
    }

    pub(super) async fn ask_second_factor(
        &self,
        user: &User,
        two_step: bool,
    ) -> Result<(), AuthError> {
        let factors = self.db.second_factors(user.id).await?;
        if !factors.any() {
            return Ok(());
        }
        if !user.may_sign_in() {
            return Err(AuthError::AccountDisabled);
        }
        let login_token = if two_step {
            let token = random_token();
            let expires_at = OffsetDateTime::now_utc() + LOGIN_TOKEN_TTL;
            self.db
                .insert_pending_login(
                    self.tenant,
                    &hash_refresh_token(&token),
                    user.id,
                    expires_at,
                )
                .await?;
            Some(token)
        } else {
            None
        };
        Err(AuthError::SecondFactorRequired {
            login_token,
            methods: factor_names(factors),
        })
    }

    pub async fn login_verify(
        &self,
        login_token: &str,
        proof: SecondFactorProof<'_>,
        device: Option<&DeviceInfo>,
        address: Option<IpAddr>,
    ) -> Result<TokenPair, AuthError> {
        let token_hash = hash_refresh_token(login_token);
        let pending = self
            .db
            .pending_login(self.tenant, &token_hash)
            .await?
            .ok_or(AuthError::LoginExpired)?;
        let user = self
            .db
            .find_user(pending.user_id)
            .await?
            .ok_or(AuthError::LoginExpired)?;
        let mut counters = Vec::with_capacity(2);
        if let Some(address) = address {
            counters.push(Counter::address(attempt_source(address)));
        }
        counters.push(Counter::key(
            self.tenant,
            &user.username,
            SECOND_FACTOR_SOURCE,
        ));
        let attempt = self.throttle.admit(counters).await?;
        let checked = self.check_second_factor(&user, &pending, proof).await;
        let method = match attempt.settle(checked, is_wrong_factor).await {
            Ok(method) => method,
            Err(err) if is_wrong_factor(&err) => {
                let failures = self.db.count_pending_login_failure(&token_hash).await?;
                if failures.is_none_or(|failures| failures >= MAX_CODE_FAILURES) {
                    self.db.take_pending_login(&token_hash).await?;
                    return Err(AuthError::LoginExpired);
                }
                return Err(err);
            }
            Err(err) => return Err(err),
        };
        if !self.db.take_pending_login(&token_hash).await? {
            return Err(AuthError::LoginExpired);
        }
        let authentication = signed_in_now_with(&[PASSWORD_METHOD, method]);
        self.sessions.start(user.id, device, &authentication).await
    }

    async fn check_second_factor(
        &self,
        user: &User,
        pending: &PendingLogin,
        proof: SecondFactorProof<'_>,
    ) -> Result<&'static str, AuthError> {
        match proof {
            SecondFactorProof::WebAuthn(answer) => {
                self.check_login_webauthn(user, pending, answer).await
            }
            SecondFactorProof::Totp(code) => {
                self.check_totp(user, code).await?;
                Ok(OTP_METHOD)
            }
            SecondFactorProof::Recovery(code) => {
                if !self
                    .db
                    .use_recovery_code(user.id, &recovery_codes::hash(code))
                    .await?
                {
                    return Err(AuthError::InvalidCode);
                }
                let left = self.db.second_factors(user.id).await?.recovery_codes_left;
                tracing::info!(user = %user.id, left, "recovery code used to sign in");
                Ok(RECOVERY_METHOD)
            }
        }
    }

    pub(super) async fn check_totp(&self, user: &User, code: &str) -> Result<(), AuthError> {
        let stored = self
            .db
            .totp(user.id)
            .await?
            .filter(|stored| stored.confirmed_at.is_some())
            .ok_or(AuthError::InvalidCode)?;
        let keys = self.secret_box()?;
        let secret = keys.open(self.tenant, user.id, &stored.secret)?;
        let step = totp::matching_step(&secret, code, OffsetDateTime::now_utc())
            .filter(|&step| step > stored.last_step)
            .ok_or(AuthError::InvalidCode)?;
        if !self.db.accept_totp_step(user.id, step).await? {
            return Err(AuthError::InvalidCode);
        }
        Ok(())
    }

    pub async fn start_totp(
        &self,
        user_id: UserId,
        session_id: Uuid,
        account: &str,
    ) -> Result<TotpEnrolment, AuthError> {
        self.require_recent_second_factor(user_id, session_id)
            .await?;
        self.local_user(user_id).await?;
        let keys = self.secret_box()?;
        let secret = totp::new_secret();
        let sealed = keys.seal(self.tenant, user_id, &secret)?;
        match self.db.start_totp(self.tenant, user_id, &sealed).await {
            Err(DbError::Conflict) => return Err(AuthError::TotpExists),
            other => other?,
        }
        Ok(TotpEnrolment {
            secret: totp::encode_secret(&secret),
            uri: totp::otpauth_uri(TOTP_ISSUER, account, &secret),
        })
    }

    pub async fn confirm_totp(
        &self,
        user_id: UserId,
        session_id: Uuid,
        code: &str,
    ) -> Result<RecoveryCodes, AuthError> {
        self.require_recent_second_factor(user_id, session_id)
            .await?;
        let stored = self.db.totp(user_id).await?.ok_or(AuthError::InvalidCode)?;
        if stored.confirmed_at.is_some() {
            return Err(AuthError::TotpExists);
        }
        let secret = self
            .secret_box()?
            .open(self.tenant, user_id, &stored.secret)?;
        let step = totp::matching_step(&secret, code, OffsetDateTime::now_utc())
            .ok_or(AuthError::InvalidCode)?;
        let codes = recovery_codes::new_set();
        let hashes = hashes(&codes);
        let first = match self
            .db
            .confirm_totp(self.tenant, user_id, step, &hashes)
            .await
        {
            Err(DbError::NotFound) => return Err(AuthError::InvalidCode),
            other => other?,
        };
        tracing::info!(user = %user_id, "authenticator app added");
        Ok(RecoveryCodes {
            codes: if first { codes } else { Vec::new() },
        })
    }

    pub async fn remove_totp(&self, user_id: UserId, session_id: Uuid) -> Result<(), AuthError> {
        self.require_recent_second_factor(user_id, session_id)
            .await?;
        self.db.remove_totp(user_id).await?;
        self.sessions.end_others(user_id, session_id).await?;
        tracing::info!(user = %user_id, "authenticator app removed");
        Ok(())
    }

    pub async fn new_recovery_codes(
        &self,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<RecoveryCodes, AuthError> {
        self.require_recent_second_factor(user_id, session_id)
            .await?;
        self.local_user(user_id).await?;
        if !self.db.second_factors(user_id).await?.any() {
            return Err(AuthError::InvalidInput(
                "recovery codes need a second factor",
            ));
        }
        let codes = recovery_codes::new_set();
        self.db
            .replace_recovery_codes(self.tenant, user_id, &hashes(&codes))
            .await?;
        tracing::info!(user = %user_id, "new recovery codes");
        Ok(RecoveryCodes { codes })
    }

    pub async fn reset_second_factors(&self, user_id: UserId) -> Result<(), AuthError> {
        self.db.reset_second_factors(self.tenant, user_id).await?;
        self.sessions_ended(user_id);
        tracing::info!(user = %user_id, "second factors reset by an administrator");
        Ok(())
    }

    pub(super) fn secret_box(&self) -> Result<&SecretBox, AuthError> {
        self.secret_box
            .as_deref()
            .ok_or(AuthError::SecretsKeyMissing)
    }

    pub(super) async fn user(&self, user_id: UserId) -> Result<User, AuthError> {
        self.db
            .find_user(user_id)
            .await?
            .filter(|user| user.tenant_id == self.tenant)
            .ok_or(AuthError::InvalidCredentials)
    }

    pub(super) async fn local_user(&self, user_id: UserId) -> Result<User, AuthError> {
        let user = self.user(user_id).await?;
        if user.external {
            return Err(AuthError::ExternalAccount);
        }
        if user.password_hash.is_none() {
            return Err(AuthError::NoPassword);
        }
        Ok(user)
    }
}

fn is_wrong_factor(err: &AuthError) -> bool {
    matches!(err, AuthError::InvalidCode | AuthError::WebAuthnFailed)
}

fn factor_names(factors: SecondFactorState) -> Vec<AuthMethod> {
    [
        (factors.totp, AuthMethod::Totp),
        (factors.webauthn > 0, AuthMethod::Webauthn),
        (factors.recovery_codes_left > 0, AuthMethod::Recovery),
    ]
    .into_iter()
    .filter_map(|(has, name)| has.then_some(name))
    .collect()
}

fn hashes(codes: &[String]) -> Vec<Vec<u8>> {
    codes
        .iter()
        .map(|code| recovery_codes::hash(code))
        .collect()
}
