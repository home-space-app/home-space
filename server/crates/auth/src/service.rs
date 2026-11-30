use std::{net::IpAddr, sync::Arc};

use time::Duration;
use tokio::sync::broadcast;
use uuid::Uuid;

use db::{Db, PasswordSet, TenantId, User, UserId};
use protocol::{
    DeviceInfo, OidcProvider, Providers, TicketRequest, TicketResponse, TokenPair,
    rules::MAX_USERNAME_LEN,
};

use crate::{
    AuthError, Claims, OidcService, SecretBox, SharePasswords,
    browser_login::BrowserLogin,
    hasher::PasswordHasher,
    offline,
    oidc_login::OidcLogin,
    password::MAX_PASSWORD_LEN,
    sessions::{PASSWORD_METHOD, Sessions, signed_in_now},
    throttle::{Counter, LoginThrottle, attempt_source, device_source},
    tickets::Tickets,
    token::Keys,
};

#[derive(Clone, Debug)]
pub struct AuthConfig {
    pub tenant: TenantId,
    pub jwt_secret: Vec<u8>,
    pub access_ttl: Duration,
    pub refresh_ttl: Duration,
}

impl AuthConfig {
    fn keys(&self) -> Keys {
        Keys::new(self.tenant, self.jwt_secret.clone())
    }

    fn ttls(&self) -> (Duration, Duration) {
        (self.access_ttl, self.refresh_ttl)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Access {
    pub claims: Claims,
    pub device_id: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grant {
    pub user_id: UserId,
    pub session_id: Uuid,
    pub device_id: Option<Uuid>,
}

#[derive(Clone, Debug)]
pub struct AuthService {
    db: Db,
    tenant: TenantId,
    keys: Keys,
    hasher: PasswordHasher,
    throttle: LoginThrottle,
    sessions: Sessions,
    tickets: Tickets,
    oidc: Option<OidcLogin>,
    browser: BrowserLogin,
    password_login: bool,
    secret_box: Option<Arc<SecretBox>>,
}

impl AuthService {
    pub fn new(db: Db, config: AuthConfig) -> Result<Self, AuthError> {
        let keys = config.keys();
        Ok(Self {
            sessions: Sessions::new(db.clone(), keys.clone(), config.tenant, config.ttls()),
            tickets: Tickets::new(keys.clone()),
            hasher: PasswordHasher::new()?,
            throttle: LoginThrottle::new(db.clone()),
            tenant: config.tenant,
            keys,
            browser: BrowserLogin::new(db.clone(), config.tenant),
            db,
            oidc: None,
            password_login: true,
            secret_box: None,
        })
    }

    pub fn for_tenant(&self, config: AuthConfig) -> Self {
        let keys = config.keys();
        Self {
            sessions: self
                .sessions
                .for_tenant(keys.clone(), config.tenant, config.ttls()),
            tickets: self.tickets.for_tenant(keys.clone()),
            hasher: self.hasher.clone(),
            throttle: self.throttle.clone(),
            tenant: config.tenant,
            keys,
            db: self.db.clone(),
            browser: BrowserLogin::new(self.db.clone(), config.tenant),
            oidc: None,
            password_login: true,
            secret_box: None,
        }
    }

    pub fn with_oidc(mut self, oidc: OidcService, password_login: bool) -> Self {
        self.oidc = Some(OidcLogin::new(self.db.clone(), self.tenant, oidc));
        self.password_login = password_login;
        self
    }

    pub fn tenant(&self) -> TenantId {
        self.tenant
    }

    pub fn providers(&self) -> Providers {
        Providers {
            password: self.password_login,
            oidc: self.oidc.as_ref().map(|oidc| OidcProvider {
                name: oidc.provider.display_name().to_owned(),
                browser: false,
            }),
            browser_login: false,
            passkeys: false,
        }
    }

    pub fn share_passwords(&self) -> SharePasswords {
        SharePasswords {
            tenant: self.tenant,
            keys: self.keys.clone(),
            hasher: self.hasher.clone(),
            throttle: self.throttle.clone(),
        }
    }

    pub async fn create_user(&self, username: &str, password: &str) -> Result<User, AuthError> {
        offline::check_username(username)?;
        let hashed = self.hasher.hash_new(password).await?;
        offline::insert_user(&self.db, self.tenant, username, &hashed).await
    }

    pub async fn set_password(
        &self,
        user_id: UserId,
        password: &str,
    ) -> Result<PasswordSet, AuthError> {
        let hashed = self.hasher.hash_new(password).await?;
        let set = self.db.set_password_hash(user_id, &hashed).await?;
        self.sessions_ended(user_id);
        if set == PasswordSet::MadeLocal {
            tracing::info!(user = %user_id, "account unlinked from the identity provider");
        }
        Ok(set)
    }

    pub async fn change_password(
        &self,
        user_id: UserId,
        session_id: Uuid,
        current: &str,
        new: &str,
    ) -> Result<(), AuthError> {
        crate::password::check_new(new)?;
        if self.user(user_id).await?.external {
            return Err(AuthError::ExternalAccount);
        }
        self.require_second_factor_if_enrolled(user_id, session_id)
            .await?;
        self.check_current_password(user_id, session_id, current)
            .await?;
        let hashed = self.hasher.hash(new).await?;
        self.db
            .change_password_hash(user_id, &hashed, session_id)
            .await?;
        self.sessions_ended(user_id);
        Ok(())
    }

    pub async fn login(
        &self,
        username: &str,
        password: &str,
        device: Option<&DeviceInfo>,
    ) -> Result<TokenPair, AuthError> {
        self.login_from(username, password, device, None).await
    }

    pub async fn login_from(
        &self,
        username: &str,
        password: &str,
        device: Option<&DeviceInfo>,
        address: Option<IpAddr>,
    ) -> Result<TokenPair, AuthError> {
        self.login_with(username, password, device, address, false)
            .await
    }

    pub async fn login_with(
        &self,
        username: &str,
        password: &str,
        device: Option<&DeviceInfo>,
        address: Option<IpAddr>,
        two_step: bool,
    ) -> Result<TokenPair, AuthError> {
        if username.is_empty()
            || username.chars().count() > MAX_USERNAME_LEN
            || password.len() > MAX_PASSWORD_LEN
        {
            return Err(AuthError::WrongLogin);
        }
        let counters = self.login_counters(username, device, address).await?;
        let attempt = self.throttle.admit(counters).await?;
        let checked = self.check_password(username, password).await;
        let user = attempt
            .settle(checked, |err| matches!(err, AuthError::WrongLogin))
            .await?;
        self.ask_second_factor(&user, two_step).await?;
        self.sessions
            .start(user.id, device, &signed_in_now(PASSWORD_METHOD))
            .await
    }

    async fn login_counters(
        &self,
        username: &str,
        device: Option<&DeviceInfo>,
        address: Option<IpAddr>,
    ) -> Result<Vec<Counter>, AuthError> {
        let known_device = match device {
            Some(device) => {
                self.db
                    .is_device_of_username(self.tenant, username, device.id)
                    .await?
            }
            None => false,
        };
        let mut counters = Vec::with_capacity(2);
        let source = match (device, address) {
            (Some(device), _) if known_device => device_source(device.id),
            (_, Some(address)) => {
                let source = attempt_source(address);
                counters.push(Counter::address(source.clone()));
                source
            }
            (_, None) => String::new(),
        };
        counters.push(Counter::key(self.tenant, username, source));
        Ok(counters)
    }

    async fn check_password(&self, username: &str, password: &str) -> Result<User, AuthError> {
        let user = self.db.find_user_by_username(self.tenant, username).await?;
        let hash = user
            .as_ref()
            .and_then(|user| user.password_hash.clone())
            .filter(|_| self.password_login);
        let verified = self.hasher.verify_or_pretend(password, hash).await?;
        let user = user.filter(|_| verified).ok_or(AuthError::WrongLogin)?;
        if user.external {
            return Err(AuthError::ExternalAccount);
        }
        Ok(user)
    }

    pub async fn refresh(&self, refresh_token: &str) -> Result<TokenPair, AuthError> {
        self.sessions.refresh(refresh_token, false).await
    }

    pub async fn refresh_shared(&self, refresh_token: &str) -> Result<TokenPair, AuthError> {
        self.sessions.refresh(refresh_token, true).await
    }

    pub async fn start_device_session(
        &self,
        user_id: UserId,
        parent: Uuid,
        label: &str,
    ) -> Result<TokenPair, AuthError> {
        self.sessions
            .start_for_extension(user_id, parent, label)
            .await
    }

    pub async fn logout(&self, refresh_token: &str) -> Result<(), AuthError> {
        self.sessions.logout(refresh_token).await
    }

    pub fn sessions_ended(&self, user_id: UserId) {
        self.sessions.ended(user_id);
    }

    pub fn ended_sessions(&self) -> broadcast::Receiver<UserId> {
        self.sessions.ended_sessions()
    }

    pub async fn is_live(&self, grant: &Grant) -> Result<bool, AuthError> {
        self.sessions.is_live(grant).await
    }

    pub async fn verify_access(&self, token: &str) -> Result<Access, AuthError> {
        self.sessions.verify_access(token).await
    }

    pub fn access_ttl(&self) -> Duration {
        self.sessions.access_ttl()
    }

    pub fn refresh_ttl(&self) -> Duration {
        self.sessions.refresh_ttl()
    }

    pub fn issue_ticket(
        &self,
        user_id: UserId,
        session_id: Uuid,
        request: &TicketRequest,
    ) -> Result<TicketResponse, AuthError> {
        self.tickets.issue(user_id, session_id, request)
    }

    pub async fn verify_ticket(
        &self,
        ticket: &str,
        request: &TicketRequest,
    ) -> Result<Grant, AuthError> {
        let ticketed = self.tickets.redeem(ticket, request)?;
        let session = self
            .sessions
            .require(ticketed.session_id, ticketed.user_id)
            .await?;
        Ok(Grant {
            user_id: ticketed.user_id,
            session_id: ticketed.session_id,
            device_id: session.device_id,
        })
    }

    pub async fn session_device(
        &self,
        grant: &Grant,
        device: &DeviceInfo,
    ) -> Result<Uuid, AuthError> {
        self.sessions.device(grant, device).await
    }

    pub async fn oidc_start(
        &self,
        redirect_uri: &str,
        code_challenge: &str,
        address: Option<IpAddr>,
    ) -> Result<String, AuthError> {
        let oidc = self.oidc()?;
        self.count_sign_in_start(address).await?;
        oidc.start(redirect_uri, code_challenge).await
    }

    pub async fn oidc_callback(
        &self,
        state: Option<&str>,
        code: Option<&str>,
    ) -> Result<String, AuthError> {
        self.oidc()?.callback(&self.sessions, state, code).await
    }

    pub async fn oidc_exchange(
        &self,
        code: &str,
        code_verifier: &str,
        device: Option<&DeviceInfo>,
    ) -> Result<TokenPair, AuthError> {
        let (user_id, authentication) = self.oidc()?.exchange(code, code_verifier).await?;
        self.sessions.start(user_id, device, &authentication).await
    }

    fn oidc(&self) -> Result<&OidcLogin, AuthError> {
        self.oidc.as_ref().ok_or(AuthError::OidcDisabled)
    }
}

mod browser;
mod reauth;
mod second_factor;
mod webauthn;

pub use reauth::ReauthProof;
pub use second_factor::SecondFactorProof;
#[cfg(test)]
mod tests;
