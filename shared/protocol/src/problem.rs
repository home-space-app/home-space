use serde::{Deserialize, Serialize};

use crate::{AuthMethod, ErrorCode, ProblemType, auth::known_methods};

pub const PROBLEM_CONTENT_TYPE: &str = "application/problem+json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    #[serde(rename = "type", default, skip_serializing_if = "String::is_empty")]
    pub type_uri: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_offset: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FieldError>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "known_methods"
    )]
    pub methods: Vec<AuthMethod>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldError {
    pub pointer: String,
    pub detail: String,
}

impl FieldError {
    pub fn new(pointer: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            pointer: pointer.into(),
            detail: detail.into(),
        }
    }
}

impl Problem {
    pub fn new(kind: ProblemType, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self {
            type_uri: kind.uri(),
            title: kind.title().to_owned(),
            status: Some(kind.status()),
            code: Some(kind.code()),
            error: Some(kind.code()),
            message: Some(detail.clone()),
            detail: Some(detail),
            ..Self::default()
        }
    }

    pub fn kind(&self) -> Option<ProblemType> {
        ProblemType::from_uri(&self.type_uri)
    }

    pub fn code(&self) -> Option<ErrorCode> {
        self.code.or(self.error)
    }

    pub fn detail(&self) -> &str {
        self.detail
            .as_deref()
            .or(self.message.as_deref())
            .unwrap_or(&self.title)
    }
}

pub trait AsProblem {
    fn problem_type(&self) -> ProblemType;

    fn extend(&self, _problem: &mut Problem) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_carries_the_old_members_too() {
        let problem = Problem::new(
            ProblemType::NameTaken,
            "a node with this name already exists",
        );
        let json = serde_json::to_value(&problem).expect("json");
        assert_eq!(json["type"], "/api/v1/problems/name-taken");
        assert_eq!(json["status"], 409);
        assert_eq!(json["code"], "conflict");
        assert_eq!(json["error"], "conflict");
        assert_eq!(json["detail"], json["message"]);
        assert!(json.get("errors").is_none());
    }

    #[test]
    fn methods_a_client_does_not_know_are_left_out() {
        let problem: Problem =
            serde_json::from_str(r#"{"methods":["password","sms","webauthn"]}"#).expect("json");
        assert_eq!(
            problem.methods,
            [AuthMethod::Password, AuthMethod::Webauthn]
        );
        assert_eq!(
            serde_json::to_value(&problem).expect("json")["methods"],
            serde_json::json!(["password", "webauthn"])
        );
    }

    #[test]
    fn an_old_error_body_still_reads() {
        let problem: Problem =
            serde_json::from_str(r#"{"error":"not_found","message":"not found"}"#).expect("json");
        assert_eq!(problem.code(), Some(ErrorCode::NotFound));
        assert_eq!(problem.detail(), "not found");
        assert_eq!(problem.kind(), None);
    }
}
