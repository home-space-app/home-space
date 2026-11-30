use js_sys::{Function, Promise, Reflect};
use protocol::{
    CreationChallengeResponse, PublicKeyCredential, RegisterPublicKeyCredential,
    RequestChallengeResponse,
};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortSignal, CredentialCreationOptions, CredentialRequestOptions};

const PUBLIC_KEY_CREDENTIAL: &str = "PublicKeyCredential";
const CONDITIONAL_CHECK: &str = "isConditionalMediationAvailable";
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    AlreadyAdded,
    Other(String),
}

impl Failure {
    pub fn message(&self) -> Option<String> {
        match self {
            Self::Cancelled => None,
            Self::AlreadyAdded => {
                Some("This passkey or security key is already added to your account.".to_owned())
            }
            Self::Other(message) => Some(message.clone()),
        }
    }
}

pub fn available() -> bool {
    web_sys::window().is_some_and(|window| {
        window.is_secure_context()
            && Reflect::get(&window, &PUBLIC_KEY_CREDENTIAL.into())
                .is_ok_and(|constructor| constructor.is_function())
    })
}

pub async fn conditional_available() -> bool {
    let Some(window) = web_sys::window().filter(|_| available()) else {
        return false;
    };
    let check = Reflect::get(&window, &PUBLIC_KEY_CREDENTIAL.into()).and_then(|constructor| {
        Ok((
            Reflect::get(&constructor, &CONDITIONAL_CHECK.into())?,
            constructor,
        ))
    });
    let Ok((check, constructor)) = check else {
        return false;
    };
    let Some(check) = check.dyn_ref::<Function>() else {
        return false;
    };
    let Ok(promise) = check
        .call0(&constructor)
        .and_then(|value| value.dyn_into::<Promise>())
    else {
        return false;
    };
    JsFuture::from(promise)
        .await
        .is_ok_and(|available| available.is_truthy())
}

pub async fn create(
    challenge: CreationChallengeResponse,
) -> Result<RegisterPublicKeyCredential, Failure> {
    let options = CredentialCreationOptions::from(challenge);
    let promise = credentials()?
        .create_with_options(&options)
        .map_err(failure)?;
    let made = JsFuture::from(promise).await.map_err(failure)?;
    let credential = made
        .dyn_into::<web_sys::PublicKeyCredential>()
        .map_err(|_| Failure::Cancelled)?;
    Ok(RegisterPublicKeyCredential::from(credential))
}

pub async fn get(
    challenge: RequestChallengeResponse,
    quietly: Option<&AbortSignal>,
) -> Result<PublicKeyCredential, Failure> {
    let options = CredentialRequestOptions::from(challenge);
    if let Some(signal) = quietly {
        let set = Reflect::set(&options, &"mediation".into(), &"conditional".into())
            .and_then(|_| Reflect::set(&options, &"signal".into(), signal));
        set.map_err(failure)?;
    }
    let promise = credentials()?.get_with_options(&options).map_err(failure)?;
    let answer = JsFuture::from(promise).await.map_err(failure)?;
    let credential = answer
        .dyn_into::<web_sys::PublicKeyCredential>()
        .map_err(|_| Failure::Cancelled)?;
    Ok(PublicKeyCredential::from(credential))
}

fn credentials() -> Result<web_sys::CredentialsContainer, Failure> {
    web_sys::window()
        .filter(|_| available())
        .map(|window| window.navigator().credentials())
        .ok_or_else(|| Failure::Other("This browser cannot use passkeys here.".to_owned()))
}

fn failure(error: JsValue) -> Failure {
    let name = Reflect::get(&error, &"name".into())
        .ok()
        .and_then(|name| name.as_string())
        .unwrap_or_default();
    match name.as_str() {
        "NotAllowedError" | "AbortError" => Failure::Cancelled,
        "InvalidStateError" => Failure::AlreadyAdded,
        _ => {
            let message = Reflect::get(&error, &"message".into())
                .ok()
                .and_then(|message| message.as_string())
                .filter(|message| !message.is_empty())
                .unwrap_or_else(|| "The passkey or security key did not answer.".to_owned());
            Failure::Other(message)
        }
    }
}
