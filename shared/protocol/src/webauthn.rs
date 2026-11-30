use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{DeviceInfo, redact::Redacted};
pub use webauthn_rs_proto::{
    CreationChallengeResponse, PublicKeyCredential, RegisterPublicKeyCredential,
    RequestChallengeResponse,
};

pub const MAX_KEY_NAME_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
pub enum WebAuthnKind {
    Passkey,
    SecurityKey,
}

impl WebAuthnKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passkey => "passkey",
            Self::SecurityKey => "security_key",
        }
    }

    pub fn default_name(self) -> &'static str {
        match self {
            Self::Passkey => "Passkey",
            Self::SecurityKey => "Security key",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAuthnKey {
    pub id: Uuid,
    pub name: String,
    pub kind: WebAuthnKind,
    pub rp_id: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub last_used_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct WebAuthnStart {
    pub kind: WebAuthnKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegistrationChallenge {
    pub challenge_id: Uuid,
    pub options: CreationChallengeResponse,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AssertionChallenge {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge_id: Option<Uuid>,
    pub options: RequestChallengeResponse,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebAuthnFinish {
    pub challenge_id: Uuid,
    pub credential: RegisterPublicKeyCredential,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAuthnAdded {
    pub key: WebAuthnKey,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovery_codes: Vec<String>,
}

impl fmt::Debug for WebAuthnAdded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebAuthnAdded")
            .field("key", &self.key)
            .field("recovery_codes", &vec![Redacted; self.recovery_codes.len()])
            .finish()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenameWebAuthnKey {
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoginWebAuthnRequest {
    pub login_token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebAuthnAnswer {
    pub challenge_id: Uuid,
    pub credential: PublicKeyCredential,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PasskeyFinish {
    pub challenge_id: Uuid,
    pub credential: PublicKeyCredential,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceInfo>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cookie: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_sent_by_name() {
        for kind in [WebAuthnKind::Passkey, WebAuthnKind::SecurityKey] {
            assert_eq!(
                serde_json::to_value(kind).expect("json"),
                serde_json::Value::from(kind.as_str())
            );
        }
        assert!(serde_json::from_str::<WebAuthnKind>(r#""phone""#).is_err());
    }
}
