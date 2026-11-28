//! The Account screen: who is signed in, the password, two-factor sign-in and the sign-in keys,
//! as the desktop's Settings → Account has them. Encryption keys are in [`crate::vault`].
//!
//! A change the server wants confirmed first fails with
//! [`CoreError::ReauthenticationRequired`]; the app asks with [`CoreClient::confirm_with_password`]
//! or [`CoreClient::confirm_with_code`], then sends the change again.

use std::time::SystemTime;

use api_client::Confirmation;
use protocol::{Me, WebAuthnKey, WebAuthnKind, features, paths};
use qrcode::{Color, QrCode};
use uuid::Uuid;

use crate::{CoreClient, CoreError, off_ui_thread};

/// The longest name a sign-in key may have, as on the server.
const MAX_KEY_NAME_CHARS: usize = protocol::MAX_KEY_NAME_LEN;
const EMPTY_KEY_NAME: &str = "A key needs a name.";
const INVALID_CODE: &str = "invalid";

/// The signed-in account, for the Account screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Account {
    pub username: String,
    pub is_admin: bool,
    /// Signed in by the identity provider, which keeps its password and second factors: it has
    /// no password, authenticator app, recovery codes or sign-in keys here.
    pub external: bool,
    /// An authenticator app is set up.
    pub authenticator_app: bool,
    /// Passkeys and security keys that sign in.
    pub sign_in_keys: u32,
    /// Recovery codes not used yet.
    pub recovery_codes_left: u32,
    /// The server has authenticator apps and recovery codes.
    pub two_factor: bool,
    /// The server has passkeys and sign-in keys.
    pub passkeys: bool,
    /// The server has protected folders, so encryption keys.
    pub encryption: bool,
}

/// A new authenticator app, waiting for its first code.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct AppEnrolment {
    /// The secret in groups of four, for typing into the app.
    pub secret: String,
    /// The `otpauth://` address the QR code holds.
    pub uri: String,
    pub qr: QrMatrix,
}

impl std::fmt::Debug for AppEnrolment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppEnrolment").finish_non_exhaustive()
    }
}

/// A QR code as modules, row by row: `dark[y * size + x]`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QrMatrix {
    pub size: u32,
    pub dark: Vec<bool>,
}

/// A passkey or security key that signs in.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignInKey {
    pub id: String,
    pub name: String,
    /// A passkey signs in on its own; a security key only after the password.
    pub passkey: bool,
    pub added_at: SystemTime,
    pub last_used_at: Option<SystemTime>,
    /// The site it was made for.
    pub rp_id: String,
    /// It was made for this server's address, so it works here. Browsers offer a key only on
    /// the site it was made for.
    pub works_here: bool,
}

/// How the user can confirm it is them, as the server asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ConfirmMethod {
    /// Their current password.
    Password,
    /// A code from their authenticator app.
    Code,
    /// A passkey or security key, which only the web app can ask for.
    Passkey,
}

impl ConfirmMethod {
    pub(crate) fn from_auth(method: protocol::AuthMethod) -> Option<Self> {
        match method {
            protocol::AuthMethod::Password => Some(Self::Password),
            protocol::AuthMethod::Totp => Some(Self::Code),
            protocol::AuthMethod::Webauthn => Some(Self::Passkey),
            protocol::AuthMethod::Recovery => None,
        }
    }
}

#[uniffi::export]
impl CoreClient {
    /// The signed-in account and what the server offers for it.
    pub async fn account(&self) -> Result<Account, CoreError> {
        let inner = self.inner.clone();
        let me = off_ui_thread(async move { inner.me().await }).await?;
        Ok(self.account_of(&me))
    }

    /// Changes the password. Other sessions end; this one carries on.
    pub async fn change_password(&self, current: String, new: String) -> Result<(), CoreError> {
        let inner = self.inner.clone();
        off_ui_thread(async move { inner.change_password(&current, &new).await }).await?;
        Ok(())
    }

    /// Confirms it is the user with their password, for the next few minutes.
    pub async fn confirm_with_password(&self, password: String) -> Result<(), CoreError> {
        let inner = self.inner.clone();
        off_ui_thread(async move {
            inner
                .reauthenticate(Confirmation::Password(&password))
                .await
        })
        .await?;
        Ok(())
    }

    /// Confirms it is the user with a code from their authenticator app.
    pub async fn confirm_with_code(&self, code: String) -> Result<(), CoreError> {
        let code = code_digits(&code)?;
        let inner = self.inner.clone();
        off_ui_thread(async move { inner.reauthenticate(Confirmation::Code(&code)).await }).await?;
        Ok(())
    }

    /// Starts adding an authenticator app: its secret and QR code.
    pub async fn start_authenticator_app(&self) -> Result<AppEnrolment, CoreError> {
        let inner = self.inner.clone();
        let enrolment = off_ui_thread(async move { inner.start_totp().await }).await?;
        Ok(AppEnrolment {
            secret: grouped(&enrolment.secret),
            qr: qr_matrix(&enrolment.uri)?,
            uri: enrolment.uri,
        })
    }

    /// Finishes adding the authenticator app with its first code. Returns the recovery codes,
    /// shown only now; empty when the account had a second factor already.
    pub async fn confirm_authenticator_app(&self, code: String) -> Result<Vec<String>, CoreError> {
        let code = code_digits(&code)?;
        let inner = self.inner.clone();
        let codes = off_ui_thread(async move { inner.confirm_totp(&code).await }).await?;
        Ok(codes.codes)
    }

    /// Removes the authenticator app.
    pub async fn remove_authenticator_app(&self) -> Result<(), CoreError> {
        let inner = self.inner.clone();
        off_ui_thread(async move { inner.remove_totp().await }).await?;
        Ok(())
    }

    /// New recovery codes, which replace the old ones; shown only now.
    pub async fn new_recovery_codes(&self) -> Result<Vec<String>, CoreError> {
        let inner = self.inner.clone();
        let codes = off_ui_thread(async move { inner.new_recovery_codes().await }).await?;
        Ok(codes.codes)
    }

    /// The passkeys and security keys that sign in, as the server lists them.
    pub async fn sign_in_keys(&self) -> Result<Vec<SignInKey>, CoreError> {
        let inner = self.inner.clone();
        let keys = off_ui_thread(async move { inner.webauthn_keys().await }).await?;
        let host = self.host();
        Ok(keys
            .into_iter()
            .map(|key| sign_in_key(key, host.as_deref()))
            .collect())
    }

    /// Renames a sign-in key. The name is trimmed; fails without asking the server when it is
    /// empty or too long.
    pub async fn rename_sign_in_key(&self, id: String, name: String) -> Result<(), CoreError> {
        let id = key_id(&id)?;
        let name = key_name(&name)?;
        let inner = self.inner.clone();
        off_ui_thread(async move { inner.rename_webauthn(id, &name).await }).await?;
        Ok(())
    }

    /// Removes a sign-in key.
    pub async fn remove_sign_in_key(&self, id: String) -> Result<(), CoreError> {
        let id = key_id(&id)?;
        let inner = self.inner.clone();
        off_ui_thread(async move { inner.remove_webauthn(id).await }).await?;
        Ok(())
    }

    /// The web app's settings, where passkeys and sign-in keys are added.
    pub fn web_settings_url(&self) -> String {
        self.inner.url(paths::WEB_SETTINGS)
    }
}

impl CoreClient {
    fn account_of(&self, me: &Me) -> Account {
        Account {
            username: me.username.clone(),
            is_admin: me.is_admin,
            external: me.external,
            authenticator_app: me.second_factors.totp,
            sign_in_keys: me.second_factors.webauthn,
            recovery_codes_left: me.second_factors.recovery_codes_left,
            two_factor: self.inner.supports(features::TWO_FACTOR),
            passkeys: self.inner.supports(features::PASSKEYS),
            encryption: self.inner.supports(features::PROTECTED_FOLDERS),
        }
    }

    /// The host of the server's address, which security keys are made for.
    pub(crate) fn host(&self) -> Option<String> {
        url::Url::parse(self.inner.base_url())
            .ok()?
            .host_str()
            .map(str::to_owned)
    }
}

fn sign_in_key(key: WebAuthnKey, host: Option<&str>) -> SignInKey {
    SignInKey {
        id: key.id.to_string(),
        works_here: host.is_none_or(|host| host.eq_ignore_ascii_case(&key.rp_id)),
        name: key.name,
        passkey: key.kind == WebAuthnKind::Passkey,
        added_at: key.created_at.into(),
        last_used_at: key.last_used_at.map(Into::into),
        rp_id: key.rp_id,
    }
}

/// The key in groups of four, as apps show them, so it is easier to type.
fn grouped(secret: &str) -> String {
    secret
        .as_bytes()
        .chunks(4)
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

fn qr_matrix(data: &str) -> Result<QrMatrix, CoreError> {
    let code = QrCode::new(data.as_bytes()).map_err(|err| CoreError::Failed {
        code: INVALID_CODE.to_owned(),
        detail: err.to_string(),
    })?;
    let size = u32::try_from(code.width()).unwrap_or_default();
    let dark = code
        .to_colors()
        .into_iter()
        .map(|color| color == Color::Dark)
        .collect();
    Ok(QrMatrix { size, dark })
}

/// A code as typed, without the spaces apps show in it.
fn code_digits(code: &str) -> Result<String, CoreError> {
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.is_empty() {
        return Err(CoreError::Failed {
            code: INVALID_CODE.to_owned(),
            detail: "Enter the code from your authenticator app.".to_owned(),
        });
    }
    Ok(digits)
}

fn key_id(id: &str) -> Result<Uuid, CoreError> {
    Uuid::parse_str(id).map_err(|_| CoreError::InvalidId { id: id.to_owned() })
}

pub(crate) fn key_name(name: &str) -> Result<String, CoreError> {
    let name = name.trim();
    let invalid = |detail: String| CoreError::Failed {
        code: INVALID_CODE.to_owned(),
        detail,
    };
    if name.is_empty() {
        return Err(invalid(EMPTY_KEY_NAME.to_owned()));
    }
    if name.chars().count() > MAX_KEY_NAME_CHARS {
        return Err(invalid(format!(
            "A key's name has at most {MAX_KEY_NAME_CHARS} characters."
        )));
    }
    Ok(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_secret_shows_in_groups_of_four() {
        assert_eq!(grouped("GEZDGNBVGY3TQOJQ"), "GEZD GNBV GY3T QOJQ");
        assert_eq!(grouped("GEZDG"), "GEZD G");
    }

    #[test]
    fn a_qr_code_is_square() {
        let qr = qr_matrix("otpauth://totp/Home%20Space:alice?secret=GEZDGNBVGY3TQOJQ").unwrap();
        assert!(qr.size >= 21);
        assert_eq!(qr.dark.len(), (qr.size * qr.size) as usize);
        // The finder pattern's corner is dark.
        assert!(qr.dark[0]);
    }

    #[test]
    fn codes_lose_their_spaces() {
        assert_eq!(code_digits(" 123 456 ").unwrap(), "123456");
        assert!(code_digits("  ").is_err());
    }

    #[test]
    fn key_names_are_trimmed_and_checked() {
        assert_eq!(key_name("  YubiKey ").unwrap(), "YubiKey");
        assert!(key_name(" ").is_err());
        assert!(key_name(&"k".repeat(MAX_KEY_NAME_CHARS + 1)).is_err());
    }

    #[test]
    fn a_key_made_for_another_address_does_not_work_here() {
        let key = |rp_id: &str| WebAuthnKey {
            id: Uuid::nil(),
            name: "YubiKey".to_owned(),
            kind: WebAuthnKind::SecurityKey,
            rp_id: rp_id.to_owned(),
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            last_used_at: None,
        };
        assert!(sign_in_key(key("files.example.com"), Some("files.example.com")).works_here);
        assert!(!sign_in_key(key("old.example.com"), Some("files.example.com")).works_here);
    }

    #[tokio::test]
    async fn a_change_to_confirm_names_how() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(paths::ME_RECOVERY_CODES))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "type": "/api/v1/problems/reauthentication-required",
                "status": 403,
                "code": "forbidden",
                "detail": "Confirm it is you.",
                "methods": ["password", "totp", "webauthn"],
            })))
            .mount(&server)
            .await;
        let client = crate::tests::signed_in(&server).await;
        match client.new_recovery_codes().await {
            Err(CoreError::ReauthenticationRequired { detail, methods }) => {
                assert_eq!(detail, "Confirm it is you.");
                assert_eq!(
                    methods,
                    [
                        ConfirmMethod::Password,
                        ConfirmMethod::Code,
                        ConfirmMethod::Passkey
                    ]
                );
            }
            other => panic!("{other:?}"),
        }
    }
}
