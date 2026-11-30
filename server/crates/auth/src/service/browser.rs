use std::net::IpAddr;

use uuid::Uuid;

use db::UserId;
use protocol::{BrowserLoginFlow, DeviceInfo, TokenPair};

use super::AuthService;
use crate::{
    AuthError,
    browser_login::require_app_redirect,
    throttle::{Counter, attempt_source},
};

impl AuthService {
    pub async fn browser_start(
        &self,
        redirect_uri: &str,
        code_challenge: &str,
        device_name: Option<&str>,
        host: Option<&str>,
        address: Option<IpAddr>,
    ) -> Result<String, AuthError> {
        self.count_sign_in_start(address).await?;
        if let (false, Some(oidc)) = (self.password_login, &self.oidc)
            && !self.passkeys_at(host).await?
        {
            require_app_redirect(redirect_uri)?;
            return oidc.start(redirect_uri, code_challenge).await;
        }
        self.browser
            .start(redirect_uri, code_challenge, device_name)
            .await
    }

    async fn passkeys_at(&self, host: Option<&str>) -> Result<bool, AuthError> {
        let Some(host) = host else {
            return Ok(false);
        };
        let rp_id = host.to_ascii_lowercase();
        Ok(self.db.tenant_has_passkeys(self.tenant, &rp_id).await?)
    }

    pub(super) async fn count_sign_in_start(
        &self,
        address: Option<IpAddr>,
    ) -> Result<(), AuthError> {
        let Some(address) = address else {
            return Ok(());
        };
        let counters = vec![Counter::sign_in_starts(attempt_source(address))];
        self.throttle.admit(counters).await?.keep();
        Ok(())
    }

    pub async fn browser_flow(&self, flow: &str) -> Result<BrowserLoginFlow, AuthError> {
        self.browser.describe(flow).await
    }

    pub async fn browser_approve(
        &self,
        flow: &str,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<String, AuthError> {
        self.browser
            .approve(&self.sessions, flow, user_id, session_id)
            .await
    }

    pub async fn browser_deny(&self, flow: &str) -> Result<String, AuthError> {
        self.browser.deny(flow).await
    }

    pub async fn browser_exchange(
        &self,
        code: &str,
        code_verifier: &str,
        device: Option<&DeviceInfo>,
        address: Option<IpAddr>,
    ) -> Result<TokenPair, AuthError> {
        let counters = address
            .map(|address| vec![Counter::address(attempt_source(address))])
            .unwrap_or_default();
        let attempt = self.throttle.admit(counters).await?;
        let redeemed = self.browser.exchange(code, code_verifier).await;
        let (user_id, authentication) = attempt
            .settle(redeemed, |err| matches!(err, AuthError::LoginCodeInvalid))
            .await?;
        self.sessions.start(user_id, device, &authentication).await
    }
}
