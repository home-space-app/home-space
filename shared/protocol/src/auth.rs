use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    DeviceInfo, NodeId, PublicKeyCredential, UserId, WebAuthnAnswer,
    redact::{Redacted, redacted},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMethod {
    Password,
    Totp,
    Webauthn,
    Recovery,
}

impl AuthMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Totp => "totp",
            Self::Webauthn => "webauthn",
            Self::Recovery => "recovery",
        }
    }
}

pub(crate) fn known_methods<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<AuthMethod>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Named {
        Known(AuthMethod),
        Other(serde::de::IgnoredAny),
    }
    let named = Vec::<Named>::deserialize(deserializer)?;
    Ok(named
        .into_iter()
        .filter_map(|method| match method {
            Named::Known(method) => Some(method),
            Named::Other(_) => None,
        })
        .collect())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceInfo>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cookie: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub two_step: bool,
}

impl fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginRequest")
            .field("username", &self.username)
            .field("password", &Redacted)
            .field("device", &self.device)
            .field("cookie", &self.cookie)
            .field("two_step", &self.two_step)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LoginVerifyRequest {
    pub login_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webauthn: Option<PublicKeyCredential>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceInfo>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cookie: bool,
}

impl fmt::Debug for LoginVerifyRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginVerifyRequest")
            .field("login_token", &Redacted)
            .field("code", &redacted(self.code.as_ref()))
            .field("recovery_code", &redacted(self.recovery_code.as_ref()))
            .field("webauthn", &self.webauthn)
            .field("device", &self.device)
            .field("cookie", &self.cookie)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TotpEnrolment {
    pub secret: String,
    pub uri: String,
}

impl fmt::Debug for TotpEnrolment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TotpEnrolment")
            .field("secret", &Redacted)
            .field("uri", &Redacted)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TotpConfirmRequest {
    pub code: String,
}

impl fmt::Debug for TotpConfirmRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TotpConfirmRequest")
            .field("code", &Redacted)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryCodes {
    pub codes: Vec<String>,
}

impl fmt::Debug for RecoveryCodes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecoveryCodes")
            .field("codes", &vec![Redacted; self.codes.len()])
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondFactors {
    pub totp: bool,
    #[serde(default)]
    pub webauthn: u32,
    pub recovery_codes_left: u32,
}

impl SecondFactors {
    pub fn enabled(&self) -> bool {
        self.totp || self.webauthn > 0
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

impl fmt::Debug for ChangePasswordRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChangePasswordRequest")
            .field("current_password", &Redacted)
            .field("new_password", &Redacted)
            .finish()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ReauthenticateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webauthn: Option<WebAuthnAnswer>,
}

impl fmt::Debug for ReauthenticateRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReauthenticateRequest")
            .field("password", &redacted(self.password.as_ref()))
            .field("code", &redacted(self.code.as_ref()))
            .field("webauthn", &self.webauthn)
            .finish()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RefreshRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cookie: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceSessionRequest {
    pub label: String,
}

pub const DEVICE_SESSION_LABELS: [&str; 2] = ["files", "share"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenPair {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refresh_token: String,
    pub expires_in: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Me {
    pub id: UserId,
    pub username: String,
    pub lost_and_found_id: NodeId,
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub external: bool,
    #[serde(default)]
    pub second_factors: SecondFactors,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Providers {
    pub password: bool,
    pub oidc: Option<OidcProvider>,
    #[serde(default)]
    pub browser_login: bool,
    #[serde(default)]
    pub passkeys: bool,
}

impl Providers {
    pub fn identity_provider(&self) -> Option<&OidcProvider> {
        self.oidc.as_ref().filter(|oidc| !oidc.browser)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OidcProvider {
    pub name: String,
    #[serde(default)]
    pub browser: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OidcStartQuery {
    pub redirect_uri: String,
    pub code_challenge: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct OidcCallbackQuery {
    pub state: Option<String>,
    pub code: Option<String>,
    pub error: Option<String>,
}

impl fmt::Debug for OidcCallbackQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OidcCallbackQuery")
            .field("state", &self.state)
            .field("code", &redacted(self.code.as_ref()))
            .field("error", &self.error)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct OidcExchangeRequest {
    pub code: String,
    pub code_verifier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceInfo>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cookie: bool,
}

impl fmt::Debug for OidcExchangeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OidcExchangeRequest")
            .field("code", &Redacted)
            .field("code_verifier", &Redacted)
            .field("device", &self.device)
            .field("cookie", &self.cookie)
            .finish()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BrowserLoginStartQuery {
    pub redirect_uri: String,
    pub code_challenge: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserLoginApp {
    Desktop,
    Mobile,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserLoginFlow {
    pub app: BrowserLoginApp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BrowserLoginDecision {
    pub flow: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserLoginRedirect {
    pub redirect: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct BrowserLoginExchangeRequest {
    pub code: String,
    pub code_verifier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceInfo>,
}

impl fmt::Debug for BrowserLoginExchangeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserLoginExchangeRequest")
            .field("code", &Redacted)
            .field("code_verifier", &Redacted)
            .field("device", &self.device)
            .finish()
    }
}
