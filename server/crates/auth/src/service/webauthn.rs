use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use webauthn_rs::prelude::{
    AuthenticationResult, AuthenticatorAttachment, Credential, PasskeyRegistration,
    PublicKeyCredential, RegisterPublicKeyCredential, RequestChallengeResponse,
    SecurityKeyAuthentication, SecurityKeyRegistration,
};
use webauthn_rs_proto::ResidentKeyRequirement;

use db::{
    CeremonyKind, DbError, MAX_WEBAUTHN_CREDENTIALS, NewCeremony, NewCredential, StoredCredential,
    UserId,
};
use protocol::{RegistrationChallenge, WebAuthnAdded, WebAuthnKey, WebAuthnKind};

use super::AuthService;
use crate::{
    AuthError, recovery_codes,
    sessions::{HWK_METHOD, SWK_METHOD},
    webauthn::{
        RelyingParty, credential_json, parse_credential, parse_state, passkey, security_key,
        state_json,
    },
};

const CEREMONY_TTL: Duration = Duration::minutes(5);
const ADDING: [CeremonyKind; 2] = [CeremonyKind::AddPasskey, CeremonyKind::AddSecurityKey];

impl AuthService {
    pub async fn webauthn_keys(&self, user_id: UserId) -> Result<Vec<WebAuthnKey>, AuthError> {
        let stored = self.db.webauthn_credentials(user_id).await?;
        Ok(stored.into_iter().map(key_of).collect())
    }

    pub async fn start_webauthn(
        &self,
        user_id: UserId,
        session_id: Uuid,
        kind: WebAuthnKind,
        party: &RelyingParty,
    ) -> Result<RegistrationChallenge, AuthError> {
        self.require_recent_second_factor(user_id, session_id)
            .await?;
        let user = self.local_user(user_id).await?;
        let existing = self.db.webauthn_credentials(user_id).await?;
        if at_key_limit(existing.len()) {
            return Err(AuthError::TooManyKeys);
        }
        let handle = self.db.webauthn_handle(user_id, random_id()).await?;
        let exclude = existing.into_iter().map(|key| key.credential_id).collect();
        let webauthn = party.webauthn()?;
        let name = user.username.as_str();
        let (options, state) = match kind {
            WebAuthnKind::Passkey => {
                let (mut options, state) = webauthn
                    .start_passkey_registration(handle, name, name, Some(exclude))
                    .map_err(|_| AuthError::WebAuthnFailed)?;
                if let Some(selection) = options.public_key.authenticator_selection.as_mut() {
                    selection.resident_key = Some(ResidentKeyRequirement::Required);
                    selection.require_resident_key = true;
                }
                (options, state_json(&state)?)
            }
            WebAuthnKind::SecurityKey => {
                let (options, state) = webauthn
                    .start_securitykey_registration(
                        handle,
                        name,
                        name,
                        Some(exclude),
                        None,
                        Some(AuthenticatorAttachment::CrossPlatform),
                    )
                    .map_err(|_| AuthError::WebAuthnFailed)?;
                (options, state_json(&state)?)
            }
        };
        let challenge_id = random_id();
        let ceremony_kind = match kind {
            WebAuthnKind::Passkey => CeremonyKind::AddPasskey,
            WebAuthnKind::SecurityKey => CeremonyKind::AddSecurityKey,
        };
        self.store_ceremony(challenge_id, Some(user_id), ceremony_kind, party, &state)
            .await?;
        Ok(RegistrationChallenge {
            challenge_id,
            options,
        })
    }

    pub async fn finish_webauthn(
        &self,
        user_id: UserId,
        session_id: Uuid,
        challenge_id: Uuid,
        answer: &RegisterPublicKeyCredential,
        name: Option<&str>,
    ) -> Result<WebAuthnAdded, AuthError> {
        self.require_recent_second_factor(user_id, session_id)
            .await?;
        let ceremony = self
            .db
            .take_webauthn_ceremony(self.tenant, challenge_id, &ADDING)
            .await?
            .filter(|ceremony| ceremony.user_id == Some(user_id))
            .ok_or(AuthError::LoginExpired)?;
        let party = RelyingParty::new(&ceremony.origin)?;
        let webauthn = party.webauthn()?;
        let (kind, credential): (WebAuthnKind, Credential) = match ceremony.kind {
            CeremonyKind::AddPasskey => {
                let state: PasskeyRegistration = parse_state(&ceremony.state)?;
                let made = webauthn
                    .finish_passkey_registration(answer, &state)
                    .map_err(failed)?;
                (WebAuthnKind::Passkey, made.into())
            }
            CeremonyKind::AddSecurityKey | CeremonyKind::SignIn | CeremonyKind::Reauthenticate => {
                let state: SecurityKeyRegistration = parse_state(&ceremony.state)?;
                let made = webauthn
                    .finish_securitykey_registration(answer, &state)
                    .map_err(failed)?;
                (WebAuthnKind::SecurityKey, made.into())
            }
        };
        let name = name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(kind.default_name());
        self.add_credential(user_id, kind, &party, &credential, name)
            .await
    }

    async fn add_credential(
        &self,
        user_id: UserId,
        kind: WebAuthnKind,
        party: &RelyingParty,
        credential: &Credential,
        name: &str,
    ) -> Result<WebAuthnAdded, AuthError> {
        let id = Uuid::now_v7();
        let json = credential_json(credential)?;
        let codes = recovery_codes::new_set();
        let hashes: Vec<Vec<u8>> = codes
            .iter()
            .map(|code| recovery_codes::hash(code))
            .collect();
        let stored = NewCredential {
            id,
            credential_id: &credential.cred_id,
            credential: &json,
            kind,
            rp_id: party.id(),
            name,
        };
        let first = match self
            .db
            .add_webauthn_credential(self.tenant, user_id, stored, &hashes)
            .await
        {
            Err(DbError::Conflict) => return Err(self.why_not_added(user_id).await),
            other => other?,
        };
        tracing::info!(user = %user_id, kind = kind.as_str(), "passkey or security key added");
        let key = self
            .webauthn_keys(user_id)
            .await?
            .into_iter()
            .find(|key| key.id == id)
            .ok_or(AuthError::UnknownKey)?;
        Ok(WebAuthnAdded {
            key,
            recovery_codes: if first { codes } else { Vec::new() },
        })
    }

    async fn why_not_added(&self, user_id: UserId) -> AuthError {
        match self.db.webauthn_credentials(user_id).await {
            Ok(keys) if at_key_limit(keys.len()) => AuthError::TooManyKeys,
            Ok(_) => AuthError::WebAuthnFailed,
            Err(err) => err.into(),
        }
    }

    pub async fn rename_webauthn(
        &self,
        user_id: UserId,
        session_id: Uuid,
        id: Uuid,
        name: &str,
    ) -> Result<WebAuthnKey, AuthError> {
        self.require_recent_second_factor(user_id, session_id)
            .await?;
        match self
            .db
            .rename_webauthn_credential(user_id, id, name.trim())
            .await
        {
            Err(DbError::NotFound) => return Err(AuthError::UnknownKey),
            other => other?,
        }
        self.webauthn_keys(user_id)
            .await?
            .into_iter()
            .find(|key| key.id == id)
            .ok_or(AuthError::UnknownKey)
    }

    pub async fn remove_webauthn(
        &self,
        user_id: UserId,
        session_id: Uuid,
        id: Uuid,
    ) -> Result<(), AuthError> {
        self.require_recent_second_factor(user_id, session_id)
            .await?;
        match self.db.remove_webauthn_credential(user_id, id).await {
            Err(DbError::NotFound) => return Err(AuthError::UnknownKey),
            other => other?,
        }
        self.sessions.end_others(user_id, session_id).await?;
        tracing::info!(user = %user_id, "passkey or security key removed");
        Ok(())
    }

    pub(super) async fn assertion_for(
        &self,
        user_id: UserId,
        party: &RelyingParty,
    ) -> Result<(RequestChallengeResponse, String), AuthError> {
        let keys: Vec<_> = self
            .db
            .webauthn_credentials(user_id)
            .await?
            .into_iter()
            .filter(|stored| stored.rp_id == party.id())
            .map(|stored| parse_credential(&stored.credential).map(security_key))
            .collect::<Result<_, _>>()?;
        if keys.is_empty() {
            return Err(AuthError::WebAuthnUnavailable(
                "None of this account's passkeys or security keys work on this address.",
            ));
        }
        let (mut options, state) = party
            .webauthn()?
            .start_securitykey_authentication(&keys)
            .map_err(failed)?;
        options.public_key.hints = None;
        Ok((options, state_json(&state)?))
    }

    pub(super) async fn check_assertion(
        &self,
        user_id: UserId,
        origin: &str,
        state: &str,
        answer: &PublicKeyCredential,
    ) -> Result<&'static str, AuthError> {
        let party = RelyingParty::new(origin)?;
        let state: SecurityKeyAuthentication = parse_state(state)?;
        let result = party
            .webauthn()?
            .finish_securitykey_authentication(answer, &state)
            .map_err(failed)?;
        let stored = self
            .db
            .webauthn_credential_by_id(self.tenant, result.cred_id())
            .await?
            .filter(|stored| stored.user_id == user_id)
            .ok_or(AuthError::WebAuthnFailed)?;
        let credential = parse_credential(&stored.credential)?;
        self.record_use(&stored, credential, &result).await?;
        Ok(key_method(&result))
    }

    pub(super) async fn record_use(
        &self,
        stored: &StoredCredential,
        credential: Credential,
        result: &AuthenticationResult,
    ) -> Result<(), AuthError> {
        let mut key = passkey(credential);
        let changed = key.update_credential(result) == Some(true);
        let json = changed.then(|| credential_json(&key.into())).transpose()?;
        let touched = self
            .db
            .touch_webauthn_credential(stored.id, json.as_deref(), result.counter())
            .await?;
        if !touched {
            tracing::warn!(
                user = %stored.user_id,
                key = %stored.id,
                "passkey or security key refused: its counter did not go up, so it may be copied"
            );
            return Err(AuthError::WebAuthnFailed);
        }
        Ok(())
    }

    pub(super) async fn store_ceremony(
        &self,
        id: Uuid,
        user: Option<UserId>,
        kind: CeremonyKind,
        party: &RelyingParty,
        state: &str,
    ) -> Result<(), AuthError> {
        let ceremony = NewCeremony {
            id,
            user,
            kind,
            origin: party.origin(),
            state,
            expires_at: OffsetDateTime::now_utc() + CEREMONY_TTL,
        };
        self.db
            .insert_webauthn_ceremony(self.tenant, ceremony)
            .await?;
        Ok(())
    }
}

pub(super) fn key_method(result: &AuthenticationResult) -> &'static str {
    if result.backup_eligible() {
        SWK_METHOD
    } else {
        HWK_METHOD
    }
}

fn key_of(stored: StoredCredential) -> WebAuthnKey {
    WebAuthnKey {
        id: stored.id,
        kind: stored.kind,
        name: stored.name,
        rp_id: stored.rp_id,
        created_at: stored.created_at,
        last_used_at: stored.last_used_at,
    }
}

fn at_key_limit(count: usize) -> bool {
    count >= usize::from(MAX_WEBAUTHN_CREDENTIALS)
}

pub(super) fn failed(err: webauthn_rs::prelude::WebauthnError) -> AuthError {
    tracing::debug!(error = %err, "WebAuthn answer refused");
    AuthError::WebAuthnFailed
}

pub(super) fn random_id() -> Uuid {
    let mut bytes = [0u8; 16];
    rand::fill(&mut bytes);
    uuid::Builder::from_random_bytes(bytes).into_uuid()
}

mod sign_in;
