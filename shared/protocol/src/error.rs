use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict,
    BadRequest,
    PayloadTooLarge,
    Gone,
    TooManyRequests,
    QuotaExceeded,
    Internal,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_code_uses_snake_case() {
        assert_eq!(
            serde_json::to_string(&ErrorCode::PayloadTooLarge).expect("json"),
            r#""payload_too_large""#
        );
        assert_eq!(
            serde_json::to_string(&ErrorCode::QuotaExceeded).expect("json"),
            r#""quota_exceeded""#
        );
    }
}
