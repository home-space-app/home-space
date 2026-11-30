use protocol::{AsProblem, AuthMethod, Problem, ProblemType};

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("invalid credentials")]
    InvalidCredentials,
    #[error("Invalid username or password.")]
    WrongLogin,
    #[error("This sign-in has expired or was already used. Please sign in again.")]
    LoginCodeInvalid,
    #[error("Too many failed sign-in attempts. Try again in {}.", describe_wait(*retry_after))]
    TooManyAttempts { retry_after: u64 },
    #[error("The server is busy. Try again in {}.", describe_wait(*retry_after))]
    Busy { retry_after: u64 },
    #[error("The current password is wrong.")]
    WrongPassword,
    #[error("{}", describe_reauthentication(.methods))]
    ReauthenticationRequired { methods: Vec<AuthMethod> },
    #[error("This account signs in through single sign-on and has no password.")]
    NoPassword,
    #[error(
        "This account signs in through single sign-on. Its password, two-factor sign-in and \
         passkeys are managed there."
    )]
    ExternalAccount,
    #[error("This account is disabled.")]
    AccountDisabled,
    #[error("This username is already taken.")]
    UsernameTaken,
    #[error("invalid input: {0}")]
    InvalidInput(&'static str),
    #[error("Single sign-on is not enabled.")]
    OidcDisabled,
    #[error("This sign-in request was already used, cancelled or has expired.")]
    LoginExpired,
    #[error("You are not allowed to sign in with this account.")]
    OidcDenied,
    #[error("identity provider error: {0}")]
    Oidc(String),
    #[error("This account uses two-factor sign-in. Sign in in the browser, or update the app.")]
    SecondFactorRequired {
        login_token: Option<String>,
        methods: Vec<AuthMethod>,
    },
    #[error("The code is wrong. Check it and try again.")]
    InvalidCode,
    #[error("An authenticator app is already set up. Remove it first to add another.")]
    TotpExists,
    #[error(
        "Authenticator apps can't be used on this server yet: its administrator has to set \
         HOMESPACE_SECRETS_KEY."
    )]
    SecretsKeyMissing,
    #[error("The passkey or security key could not be verified. Try again.")]
    WebAuthnFailed,
    #[error("a WebAuthn value could not be encoded: {0}")]
    WebAuthnEncoding(#[source] serde_json::Error),
    #[error("{0}")]
    WebAuthnUnavailable(&'static str),
    #[error(
        "This account has {} passkeys and security keys, the most it may have. Remove one first.",
        db::MAX_WEBAUTHN_CREDENTIALS
    )]
    TooManyKeys,
    #[error("There is no such passkey or security key.")]
    UnknownKey,
    #[error(
        "an authenticator app secret could not be opened; is HOMESPACE_SECRETS_KEY the key it was sealed with?"
    )]
    Unsealing,
    #[error("an authenticator app secret could not be sealed")]
    Sealing,
    #[error("password hashing failed: {0}")]
    Hashing(String),
    #[error("token encoding failed: {0}")]
    Token(#[from] jsonwebtoken::errors::Error),
    #[error("background task failed: {0}")]
    Join(#[from] tokio::task::JoinError),
    #[error(transparent)]
    Db(#[from] db::DbError),
}

impl AsProblem for AuthError {
    fn problem_type(&self) -> ProblemType {
        match self {
            Self::InvalidCredentials | Self::WrongLogin | Self::LoginCodeInvalid => {
                ProblemType::Unauthorized
            }
            Self::TooManyAttempts { .. } => ProblemType::TooManyAttempts,
            Self::Busy { .. } => ProblemType::ServerBusy,
            Self::WrongPassword => ProblemType::WrongPassword,
            Self::ReauthenticationRequired { .. } => ProblemType::ReauthenticationRequired,
            Self::NoPassword => ProblemType::NoPassword,
            Self::ExternalAccount => ProblemType::ExternalAccount,
            Self::SecondFactorRequired { .. } => ProblemType::SecondFactorRequired,
            Self::InvalidCode => ProblemType::InvalidCode,
            Self::TotpExists => ProblemType::TotpExists,
            Self::SecretsKeyMissing => ProblemType::SecretsKeyMissing,
            Self::WebAuthnFailed => ProblemType::WebAuthnFailed,
            Self::WebAuthnUnavailable(_) => ProblemType::WebAuthnUnavailable,
            Self::TooManyKeys => ProblemType::TooManyKeys,
            Self::UnknownKey => ProblemType::NotFound,
            Self::AccountDisabled => ProblemType::AccountDisabled,
            Self::UsernameTaken => ProblemType::UsernameTaken,
            Self::InvalidInput(_) => ProblemType::ValidationFailed,
            Self::OidcDisabled => ProblemType::SsoDisabled,
            Self::OidcDenied => ProblemType::SsoAccessDenied,
            Self::LoginExpired => ProblemType::LoginExpired,
            Self::Oidc(_) => ProblemType::IdentityProviderFailed,
            Self::Unsealing
            | Self::Sealing
            | Self::WebAuthnEncoding(_)
            | Self::Hashing(_)
            | Self::Token(_)
            | Self::Join(_)
            | Self::Db(_) => ProblemType::Internal,
        }
    }

    fn extend(&self, problem: &mut Problem) {
        match self {
            Self::TooManyAttempts { retry_after } | Self::Busy { retry_after } => {
                problem.retry_after = Some(*retry_after);
            }
            Self::ReauthenticationRequired { methods } => {
                problem.methods.clone_from(methods);
            }
            Self::SecondFactorRequired {
                login_token,
                methods,
            } => {
                problem.login_token.clone_from(login_token);
                problem.methods.clone_from(methods);
            }
            _ => {}
        }
    }
}

fn describe_reauthentication(methods: &[AuthMethod]) -> String {
    let ways: Vec<&str> = [
        (AuthMethod::Password, "enter your password again"),
        (AuthMethod::Totp, "enter a code from your authenticator app"),
        (AuthMethod::Webauthn, "use your passkey or security key"),
    ]
    .into_iter()
    .filter(|(method, _)| methods.contains(method))
    .map(|(_, way)| way)
    .collect();
    match ways.as_slice() {
        [] => "Sign in again to confirm it is you.".to_owned(),
        [way] => format!("Confirm it is you: {way}."),
        [first @ .., last] => format!("Confirm it is you: {}, or {last}.", first.join(", ")),
    }
}

fn describe_wait(seconds: u64) -> String {
    let (count, unit) = match seconds {
        0..60 => (seconds.max(1), "second"),
        60..3600 => (seconds.div_ceil(60), "minute"),
        _ => (seconds.div_ceil(3600), "hour"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_read_in_a_fitting_unit() {
        assert_eq!(describe_wait(1), "1 second");
        assert_eq!(describe_wait(30), "30 seconds");
        assert_eq!(describe_wait(60), "1 minute");
        assert_eq!(describe_wait(61), "2 minutes");
        assert_eq!(describe_wait(3600), "1 hour");
        assert_eq!(describe_wait(5000), "2 hours");
    }
}
