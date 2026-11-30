use protocol::{
    BrowserLoginDecision, BrowserLoginExchangeRequest, BrowserLoginFlow, BrowserLoginRedirect, Me,
    TokenPair, paths,
};

use crate::{ApiError, Client, Pkce, client::decode_sign_in};

impl Client {
    pub fn browser_login_start_url(
        &self,
        redirect_uri: &str,
        pkce: &Pkce,
    ) -> Result<String, ApiError> {
        let mut params = vec![
            ("redirect_uri", redirect_uri),
            ("code_challenge", pkce.challenge()),
        ];
        if let Some(device) = self.device() {
            params.push(("device_name", device.name.as_str()));
        }
        reqwest::Url::parse_with_params(&self.url(paths::BROWSER_LOGIN_START), params)
            .map(String::from)
            .map_err(|err| ApiError::Transport(format!("invalid server address: {err}")))
    }

    pub async fn browser_login_exchange(&self, code: &str, pkce: &Pkce) -> Result<Me, ApiError> {
        let request = BrowserLoginExchangeRequest {
            code: code.to_owned(),
            code_verifier: pkce.verifier().to_owned(),
            device: self.device().cloned(),
        };
        let response = self
            .http()
            .post(self.url(paths::BROWSER_LOGIN_EXCHANGE))
            .json(&request)
            .send()
            .await?;
        let pair: TokenPair = decode_sign_in(response).await?;
        self.store(pair);
        self.signed_in().await
    }

    pub async fn browser_login_flow(&self, flow: &str) -> Result<BrowserLoginFlow, ApiError> {
        self.send_json(|| self.http().get(self.url(&paths::browser_login_flow(flow))))
            .await
    }

    pub async fn browser_login_approve(&self, flow: &str) -> Result<String, ApiError> {
        self.decide(paths::BROWSER_LOGIN_APPROVE, flow).await
    }

    pub async fn browser_login_deny(&self, flow: &str) -> Result<String, ApiError> {
        self.decide(paths::BROWSER_LOGIN_DENY, flow).await
    }

    async fn decide(&self, path: &str, flow: &str) -> Result<String, ApiError> {
        let request = BrowserLoginDecision {
            flow: flow.to_owned(),
        };
        let answer: BrowserLoginRedirect = self
            .send_json(|| self.http().post(self.url(path)).json(&request))
            .await?;
        Ok(answer.redirect)
    }
}
