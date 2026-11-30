use webauthn_rs::prelude::{Credential, Passkey, SecurityKey, Url, Webauthn, WebauthnBuilder};

use crate::{AuthError, urls::is_https_or_loopback};

const RP_NAME: &str = "Home Space";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelyingParty {
    id: String,
    origin: Url,
}

impl RelyingParty {
    pub fn new(origin: &str) -> Result<Self, AuthError> {
        if !is_https_or_loopback(origin) {
            return Err(AuthError::WebAuthnUnavailable(
                "Passkeys need the server's https address (or localhost).",
            ));
        }
        let url = Url::parse(origin)
            .ok()
            .filter(|url| url.path() == "/" && url.query().is_none() && url.username().is_empty())
            .ok_or(AuthError::WebAuthnUnavailable(
                "The page's address is not valid.",
            ))?;
        let id = url
            .domain()
            .ok_or(AuthError::WebAuthnUnavailable(
                "Passkeys don't work on an IP address. Use the server's name instead.",
            ))?
            .to_ascii_lowercase();
        Ok(Self { id, origin: url })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn origin(&self) -> &str {
        self.origin.as_str().trim_end_matches('/')
    }

    pub(crate) fn webauthn(&self) -> Result<Webauthn, AuthError> {
        WebauthnBuilder::new(&self.id, &self.origin)
            .and_then(|builder| builder.rp_name(RP_NAME).build())
            .map_err(|err| {
                tracing::warn!(error = %err, origin = %self.origin, "no WebAuthn for this origin");
                AuthError::WebAuthnUnavailable("Passkeys can't be used on this address.")
            })
    }
}

pub(crate) fn parse_credential(json: &str) -> Result<Credential, AuthError> {
    serde_json::from_str(json).map_err(|err| {
        tracing::error!(error = %err, "a stored WebAuthn credential can't be read");
        AuthError::WebAuthnFailed
    })
}

pub(crate) fn credential_json(credential: &Credential) -> Result<String, AuthError> {
    serde_json::to_string(credential).map_err(AuthError::WebAuthnEncoding)
}

pub(crate) fn passkey(credential: Credential) -> Passkey {
    credential.into()
}

pub(crate) fn security_key(credential: Credential) -> SecurityKey {
    credential.into()
}

pub(crate) fn state_json<T: serde::Serialize>(state: &T) -> Result<String, AuthError> {
    serde_json::to_string(state).map_err(AuthError::WebAuthnEncoding)
}

pub(crate) fn parse_state<T: serde::de::DeserializeOwned>(json: &str) -> Result<T, AuthError> {
    serde_json::from_str(json).map_err(|err| {
        tracing::error!(error = %err, "a stored WebAuthn ceremony state can't be read");
        AuthError::WebAuthnFailed
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_of_an_https_or_localhost_page_is_the_rp_id() {
        let party = RelyingParty::new("https://Files.Example.com").expect("https");
        assert_eq!(party.id(), "files.example.com");
        assert_eq!(party.origin(), "https://files.example.com");
        let local = RelyingParty::new("http://localhost:8080").expect("localhost");
        assert_eq!(local.id(), "localhost");
        assert_eq!(local.origin(), "http://localhost:8080");
        assert!(local.webauthn().is_ok());
    }

    #[test]
    fn plain_http_ip_addresses_and_paths_are_refused() {
        for origin in [
            "http://files.example.com",
            "https://192.168.1.4",
            "http://127.0.0.1:8080",
            "https://[::1]",
            "https://files.example.com/app",
            "https://user@files.example.com",
            "null",
            "",
        ] {
            assert!(
                matches!(
                    RelyingParty::new(origin),
                    Err(AuthError::WebAuthnUnavailable(_))
                ),
                "{origin}"
            );
        }
    }
}
