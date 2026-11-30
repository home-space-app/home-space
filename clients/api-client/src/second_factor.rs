use protocol::{
    AuthMethod, ErrorCode, LoginRequest, LoginVerifyRequest, Me, Problem, ProblemType,
    PublicKeyCredential, RecoveryCodes, TokenPair, TotpConfirmRequest, TotpEnrolment, UserId,
    paths,
};
use reqwest::StatusCode;

use crate::{
    ApiError, Client,
    client::{decode_sign_in, expect_success, sign_in_error_from},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    Done(Me),
    SecondFactor(SecondFactorStep),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondFactorStep {
    pub login_token: String,
    pub methods: Vec<AuthMethod>,
}

#[derive(Clone, Debug)]
pub enum SecondFactor<'a> {
    Code(&'a str),
    RecoveryCode(&'a str),
    WebAuthn(Box<PublicKeyCredential>),
}

impl Client {
    pub async fn login_two_step(&self, username: &str, password: &str) -> Result<SignIn, ApiError> {
        let request = LoginRequest {
            username: username.to_owned(),
            password: password.to_owned(),
            device: self.device().cloned(),
            cookie: self.cookie_session(),
            two_step: true,
        };
        let response = self
            .http()
            .post(self.url(paths::LOGIN))
            .json(&request)
            .send()
            .await?;
        if response.status() == StatusCode::FORBIDDEN {
            let mut problem: Problem = response.json().await?;
            if problem.kind() == Some(ProblemType::SecondFactorRequired)
                && let Some(login_token) = problem.login_token.take()
            {
                return Ok(SignIn::SecondFactor(SecondFactorStep {
                    login_token,
                    methods: problem.methods,
                }));
            }
            return Err(ApiError::Api {
                code: problem.code().unwrap_or(ErrorCode::Forbidden),
                message: problem.detail().to_owned(),
            });
        }
        if !response.status().is_success() {
            return Err(sign_in_error_from(response).await);
        }
        let pair: TokenPair = response.json().await?;
        self.store(pair);
        Ok(SignIn::Done(self.signed_in().await?))
    }

    pub async fn login_verify(
        &self,
        login_token: &str,
        factor: SecondFactor<'_>,
    ) -> Result<Me, ApiError> {
        let (code, recovery_code, webauthn) = match factor {
            SecondFactor::Code(code) => (Some(code.to_owned()), None, None),
            SecondFactor::RecoveryCode(code) => (None, Some(code.to_owned()), None),
            SecondFactor::WebAuthn(answer) => (None, None, Some(*answer)),
        };
        let request = LoginVerifyRequest {
            login_token: login_token.to_owned(),
            code,
            recovery_code,
            webauthn,
            device: self.device().cloned(),
            cookie: self.cookie_session(),
        };
        let response = self
            .http()
            .post(self.url(paths::LOGIN_VERIFY))
            .json(&request)
            .send()
            .await?;
        let pair: TokenPair = decode_sign_in(response).await?;
        self.store(pair);
        self.signed_in().await
    }

    pub async fn start_totp(&self) -> Result<TotpEnrolment, ApiError> {
        self.send_json(|| self.http().post(self.url(paths::ME_TOTP)))
            .await
    }

    pub async fn confirm_totp(&self, code: &str) -> Result<RecoveryCodes, ApiError> {
        let request = TotpConfirmRequest {
            code: code.to_owned(),
        };
        self.send_json(|| {
            self.http()
                .post(self.url(paths::ME_TOTP_CONFIRM))
                .json(&request)
        })
        .await
    }

    pub async fn remove_totp(&self) -> Result<(), ApiError> {
        let response = self
            .send(|| self.http().delete(self.url(paths::ME_TOTP)))
            .await?;
        expect_success(response).await
    }

    pub async fn new_recovery_codes(&self) -> Result<RecoveryCodes, ApiError> {
        self.send_json(|| self.http().post(self.url(paths::ME_RECOVERY_CODES)))
            .await
    }

    pub async fn reset_second_factors(&self, user: UserId) -> Result<(), ApiError> {
        let response = self
            .send(|| {
                self.http()
                    .delete(self.url(&paths::admin_user_second_factors(user)))
            })
            .await?;
        expect_success(response).await
    }
}
