use crate::ErrorCode;

pub const PROBLEMS_BASE: &str = "/api/v1/problems/";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProblemType {
    BadRequest,
    BodyInterrupted,
    UnsupportedMediaType,
    MethodNotAllowed,
    ValidationFailed,
    Unauthorized,
    Forbidden,
    AccountDisabled,
    SsoAccessDenied,
    NotFound,
    SsoDisabled,
    UnknownHost,
    Gone,
    ChangesPruned,
    TransferGone,
    LoginExpired,
    NameTaken,
    UsernameTaken,
    LostAndFound,
    OffsetMismatch,
    TransferNotReady,
    MarkedForDeletion,
    WrongPassword,
    ReauthenticationRequired,
    NoPassword,
    ExternalAccount,
    SecondFactorRequired,
    InvalidCode,
    TotpExists,
    SecretsKeyMissing,
    WebAuthnFailed,
    WebAuthnUnavailable,
    TooManyKeys,
    LastUnlocker,
    VaultChanged,
    Protected,
    MoveIntoItself,
    NotAFile,
    InvalidName,
    InvalidTransfer,
    RangeNotSatisfiable,
    TooManyAttempts,
    ServerBusy,
    TooManyConnections,
    TooLarge,
    TooManyItems,
    QuotaExceeded,
    TenantUnavailable,
    BrowserLoginUnavailable,
    NotPrimary,
    IdentityProviderFailed,
    Internal,
}

impl ProblemType {
    pub const ALL: [Self; 52] = [
        Self::BadRequest,
        Self::BodyInterrupted,
        Self::UnsupportedMediaType,
        Self::MethodNotAllowed,
        Self::ValidationFailed,
        Self::Unauthorized,
        Self::Forbidden,
        Self::AccountDisabled,
        Self::SsoAccessDenied,
        Self::NotFound,
        Self::SsoDisabled,
        Self::UnknownHost,
        Self::Gone,
        Self::ChangesPruned,
        Self::TransferGone,
        Self::LoginExpired,
        Self::NameTaken,
        Self::UsernameTaken,
        Self::LostAndFound,
        Self::OffsetMismatch,
        Self::TransferNotReady,
        Self::MarkedForDeletion,
        Self::WrongPassword,
        Self::ReauthenticationRequired,
        Self::NoPassword,
        Self::ExternalAccount,
        Self::SecondFactorRequired,
        Self::InvalidCode,
        Self::TotpExists,
        Self::SecretsKeyMissing,
        Self::WebAuthnFailed,
        Self::WebAuthnUnavailable,
        Self::TooManyKeys,
        Self::LastUnlocker,
        Self::VaultChanged,
        Self::Protected,
        Self::MoveIntoItself,
        Self::NotAFile,
        Self::InvalidName,
        Self::InvalidTransfer,
        Self::RangeNotSatisfiable,
        Self::TooManyAttempts,
        Self::ServerBusy,
        Self::TooManyConnections,
        Self::TooLarge,
        Self::TooManyItems,
        Self::QuotaExceeded,
        Self::TenantUnavailable,
        Self::BrowserLoginUnavailable,
        Self::NotPrimary,
        Self::IdentityProviderFailed,
        Self::Internal,
    ];

    const fn row(self) -> (u16, &'static str, ErrorCode, &'static str) {
        use ErrorCode as C;
        match self {
            Self::BadRequest => (
                400,
                "bad-request",
                C::BadRequest,
                "The request could not be read",
            ),
            Self::BodyInterrupted => (
                400,
                "body-interrupted",
                C::BadRequest,
                "The request body was cut off",
            ),
            Self::UnsupportedMediaType => (
                415,
                "unsupported-media-type",
                C::BadRequest,
                "The body is not in a format this endpoint takes",
            ),
            Self::MethodNotAllowed => (
                405,
                "method-not-allowed",
                C::BadRequest,
                "This endpoint does not take this method",
            ),
            Self::ValidationFailed => (
                422,
                "validation-failed",
                C::BadRequest,
                "Some fields of the request are not acceptable",
            ),
            Self::Unauthorized => (401, "unauthorized", C::Unauthorized, "Not signed in"),
            Self::Forbidden => (403, "forbidden", C::Forbidden, "Not allowed"),
            Self::AccountDisabled => (
                403,
                "account-disabled",
                C::Forbidden,
                "The account is disabled",
            ),
            Self::SsoAccessDenied => (
                403,
                "sso-access-denied",
                C::Forbidden,
                "The account may not use this server",
            ),
            Self::NotFound => (404, "not-found", C::NotFound, "Not found"),
            Self::SsoDisabled => (
                404,
                "sso-disabled",
                C::NotFound,
                "Single sign-on is not enabled",
            ),
            Self::UnknownHost => (
                421,
                "unknown-host",
                C::NotFound,
                "This server does not answer on this host",
            ),
            Self::Gone => (410, "gone", C::Gone, "No longer available"),
            Self::ChangesPruned => (
                410,
                "changes-pruned",
                C::Gone,
                "These changes are no longer kept",
            ),
            Self::TransferGone => (
                410,
                "transfer-gone",
                C::Gone,
                "The transfer is no longer available",
            ),
            Self::LoginExpired => (
                410,
                "login-expired",
                C::Gone,
                "The sign-in request is no longer valid",
            ),
            Self::NameTaken => (
                409,
                "name-taken",
                C::Conflict,
                "An item with this name already exists",
            ),
            Self::UsernameTaken => (409, "username-taken", C::Conflict, "The username is taken"),
            Self::LostAndFound => (
                409,
                "lost-and-found",
                C::Conflict,
                "Lost & Found cannot be deleted",
            ),
            Self::OffsetMismatch => (
                409,
                "offset-mismatch",
                C::Conflict,
                "The chunk does not start where the upload ends",
            ),
            Self::TransferNotReady => (
                409,
                "transfer-not-ready",
                C::Conflict,
                "The transfer is not ready yet",
            ),
            Self::MarkedForDeletion => (
                409,
                "marked-for-deletion",
                C::Conflict,
                "The account is marked for deletion",
            ),
            Self::WrongPassword => (
                422,
                "wrong-password",
                C::BadRequest,
                "The current password is wrong",
            ),
            Self::ReauthenticationRequired => (
                403,
                "reauthentication-required",
                C::Forbidden,
                "Confirm it is you first",
            ),
            Self::NoPassword => (
                422,
                "no-password",
                C::BadRequest,
                "The account has no password",
            ),
            Self::ExternalAccount => (
                409,
                "external-account",
                C::Conflict,
                "The account signs in through the identity provider",
            ),
            Self::SecondFactorRequired => (
                403,
                "second-factor-required",
                C::Forbidden,
                "A second factor is needed to sign in",
            ),
            Self::InvalidCode => (422, "invalid-code", C::BadRequest, "The code is wrong"),
            Self::TotpExists => (
                409,
                "totp-exists",
                C::Conflict,
                "An authenticator app is already set up",
            ),
            Self::SecretsKeyMissing => (
                503,
                "secrets-key-missing",
                C::Internal,
                "Two-factor sign-in is not set up on this server",
            ),
            Self::WebAuthnFailed => (
                422,
                "webauthn-failed",
                C::BadRequest,
                "The passkey or security key could not be verified",
            ),
            Self::WebAuthnUnavailable => (
                400,
                "webauthn-unavailable",
                C::BadRequest,
                "Passkeys cannot be used on this address",
            ),
            Self::TooManyKeys => (
                409,
                "too-many-keys",
                C::Conflict,
                "The account has too many passkeys and security keys",
            ),
            Self::LastUnlocker => (
                409,
                "last-unlocker",
                C::Conflict,
                "This is the last key that unlocks the protected folders",
            ),
            Self::VaultChanged => (
                409,
                "vault-changed",
                C::Conflict,
                "The vault changed meanwhile",
            ),
            Self::Protected => (
                409,
                "protected",
                C::Conflict,
                "Not possible with a protected folder",
            ),
            Self::MoveIntoItself => (
                422,
                "move-into-itself",
                C::BadRequest,
                "A folder cannot be moved into itself",
            ),
            Self::NotAFile => (422, "not-a-file", C::BadRequest, "The item is not a file"),
            Self::InvalidName => (422, "invalid-name", C::BadRequest, "The name is not valid"),
            Self::InvalidTransfer => (
                422,
                "invalid-transfer",
                C::BadRequest,
                "The transfer is not valid",
            ),
            Self::RangeNotSatisfiable => (
                416,
                "range-not-satisfiable",
                C::BadRequest,
                "The range lies outside the file",
            ),
            Self::TooManyAttempts => (
                429,
                "too-many-attempts",
                C::TooManyRequests,
                "Too many failed sign-in attempts",
            ),
            Self::ServerBusy => (429, "server-busy", C::TooManyRequests, "The server is busy"),
            Self::TooManyConnections => (
                429,
                "too-many-connections",
                C::TooManyRequests,
                "Too many connections are open for this account",
            ),
            Self::TooLarge => (413, "too-large", C::PayloadTooLarge, "Too large"),
            Self::TooManyItems => (
                413,
                "too-many-items",
                C::PayloadTooLarge,
                "Too many items at once",
            ),
            Self::QuotaExceeded => (
                507,
                "quota-exceeded",
                C::QuotaExceeded,
                "Not enough storage left",
            ),
            Self::TenantUnavailable => (
                503,
                "tenant-unavailable",
                C::Internal,
                "This site is not available",
            ),
            Self::NotPrimary => (
                503,
                "not-primary",
                C::Internal,
                "This server is a secondary copy and does not take requests",
            ),
            Self::BrowserLoginUnavailable => (
                503,
                "browser-login-unavailable",
                C::Internal,
                "Sign-in in the browser is not available on this server",
            ),
            Self::IdentityProviderFailed => (
                502,
                "identity-provider-failed",
                C::Internal,
                "The identity provider could not be reached",
            ),
            Self::Internal => (500, "internal", C::Internal, "Internal server error"),
        }
    }

    pub const fn status(self) -> u16 {
        self.row().0
    }

    pub const fn slug(self) -> &'static str {
        self.row().1
    }

    pub const fn code(self) -> ErrorCode {
        self.row().2
    }

    pub const fn title(self) -> &'static str {
        self.row().3
    }

    pub fn uri(self) -> String {
        format!("{PROBLEMS_BASE}{}", self.slug())
    }

    pub fn from_uri(uri: &str) -> Option<Self> {
        let slug = uri.rsplit_once(PROBLEMS_BASE)?.1;
        Self::ALL.into_iter().find(|kind| kind.slug() == slug)
    }

    pub const fn hides_detail(self) -> bool {
        matches!(self, Self::Internal | Self::IdentityProviderFailed)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_type_has_its_own_slug_and_an_error_status() {
        let mut slugs = HashSet::new();
        for kind in ProblemType::ALL {
            assert!(slugs.insert(kind.slug()), "{kind:?} repeats a slug");
            assert!((400..600).contains(&kind.status()), "{kind:?}");
            assert_eq!(ProblemType::from_uri(&kind.uri()), Some(kind));
        }
    }

    #[test]
    fn an_absolute_type_uri_is_recognized() {
        assert_eq!(
            ProblemType::from_uri("https://files.example.com/api/v1/problems/quota-exceeded"),
            Some(ProblemType::QuotaExceeded)
        );
        assert_eq!(ProblemType::from_uri("about:blank"), None);
    }

    #[test]
    fn the_documented_table_matches() {
        let doc = include_str!("../../../docs/api-errors.md");
        for kind in ProblemType::ALL {
            let row = format!("| `{}` | {} |", kind.slug(), kind.status());
            assert!(doc.contains(&row), "docs/api-errors.md lacks {row}");
        }
    }
}
