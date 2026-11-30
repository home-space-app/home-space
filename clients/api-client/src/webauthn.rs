use protocol::{
    AssertionChallenge, LoginWebAuthnRequest, Me, PasskeyFinish, PublicKeyCredential,
    RegisterPublicKeyCredential, RegistrationChallenge, RenameWebAuthnKey, TokenPair,
    WebAuthnAdded, WebAuthnFinish, WebAuthnKey, WebAuthnKind, WebAuthnStart, paths,
};
use uuid::Uuid;

use crate::{
    ApiError, Client,
    client::{decode_sign_in, expect_success},
};

impl Client {
    pub async fn webauthn_keys(&self) -> Result<Vec<WebAuthnKey>, ApiError> {
        self.send_json(|| self.http().get(self.url(paths::ME_WEBAUTHN)))
            .await
    }

    pub async fn start_webauthn(
        &self,
        kind: WebAuthnKind,
    ) -> Result<RegistrationChallenge, ApiError> {
        let request = WebAuthnStart { kind };
        self.send_json(|| {
            self.http()
                .post(self.url(paths::ME_WEBAUTHN_START))
                .json(&request)
        })
        .await
    }

    pub async fn finish_webauthn(
        &self,
        challenge_id: Uuid,
        credential: RegisterPublicKeyCredential,
        name: Option<&str>,
    ) -> Result<WebAuthnAdded, ApiError> {
        let request = WebAuthnFinish {
            challenge_id,
            credential,
            name: name.map(str::to_owned),
        };
        self.send_json(|| {
            self.http()
                .post(self.url(paths::ME_WEBAUTHN_FINISH))
                .json(&request)
        })
        .await
    }

    pub async fn rename_webauthn(&self, id: Uuid, name: &str) -> Result<WebAuthnKey, ApiError> {
        let request = RenameWebAuthnKey {
            name: name.to_owned(),
        };
        self.send_json(|| {
            self.http()
                .patch(self.url(&paths::me_webauthn_key(id)))
                .json(&request)
        })
        .await
    }

    pub async fn remove_webauthn(&self, id: Uuid) -> Result<(), ApiError> {
        let response = self
            .send(|| self.http().delete(self.url(&paths::me_webauthn_key(id))))
            .await?;
        expect_success(response).await
    }

    pub async fn reauth_webauthn_options(&self) -> Result<AssertionChallenge, ApiError> {
        self.send_json(|| {
            self.http()
                .post(self.url(paths::ME_REAUTHENTICATE_WEBAUTHN))
        })
        .await
    }

    pub async fn login_webauthn_options(
        &self,
        login_token: &str,
    ) -> Result<AssertionChallenge, ApiError> {
        let request = LoginWebAuthnRequest {
            login_token: login_token.to_owned(),
        };
        let response = self
            .http()
            .post(self.url(paths::LOGIN_WEBAUTHN))
            .json(&request)
            .send()
            .await?;
        decode_sign_in(response).await
    }

    pub async fn passkey_start(&self) -> Result<AssertionChallenge, ApiError> {
        let response = self
            .http()
            .post(self.url(paths::PASSKEY_START))
            .send()
            .await?;
        decode_sign_in(response).await
    }

    pub async fn passkey_finish(
        &self,
        challenge_id: Uuid,
        credential: PublicKeyCredential,
    ) -> Result<Me, ApiError> {
        let request = PasskeyFinish {
            challenge_id,
            credential,
            device: self.device().cloned(),
            cookie: self.cookie_session(),
        };
        let response = self
            .http()
            .post(self.url(paths::PASSKEY_FINISH))
            .json(&request)
            .send()
            .await?;
        let pair: TokenPair = decode_sign_in(response).await?;
        self.store(pair);
        self.signed_in().await
    }
}
