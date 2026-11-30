use protocol::{
    ChangePasswordRequest, PublicKeyCredential, ReauthenticateRequest, WebAuthnAnswer, paths,
};
use uuid::Uuid;

use crate::{ApiError, Client, client::expect_success};

#[derive(Clone, Debug)]
pub enum Confirmation<'a> {
    Password(&'a str),
    Code(&'a str),
    WebAuthn {
        challenge_id: Uuid,
        credential: Box<PublicKeyCredential>,
    },
}

impl Client {
    pub async fn change_password(&self, current: &str, new: &str) -> Result<(), ApiError> {
        let request = ChangePasswordRequest {
            current_password: current.to_owned(),
            new_password: new.to_owned(),
        };
        let response = self
            .send(|| {
                self.http()
                    .post(self.url(paths::ME_PASSWORD))
                    .json(&request)
            })
            .await?;
        expect_success(response).await
    }

    pub async fn reauthenticate(&self, proof: Confirmation<'_>) -> Result<(), ApiError> {
        let request = match proof {
            Confirmation::Password(password) => ReauthenticateRequest {
                password: Some(password.to_owned()),
                ..ReauthenticateRequest::default()
            },
            Confirmation::Code(code) => ReauthenticateRequest {
                code: Some(code.to_owned()),
                ..ReauthenticateRequest::default()
            },
            Confirmation::WebAuthn {
                challenge_id,
                credential,
            } => ReauthenticateRequest {
                webauthn: Some(WebAuthnAnswer {
                    challenge_id,
                    credential: *credential,
                }),
                ..ReauthenticateRequest::default()
            },
        };
        let response = self
            .send(|| {
                self.http()
                    .post(self.url(paths::ME_REAUTHENTICATE))
                    .json(&request)
            })
            .await?;
        expect_success(response).await
    }
}
