use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub upload_chunk_bytes: u64,
    #[serde(default)]
    pub stream_tickets: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_does_not_report_stream_tickets_has_none() {
        let capabilities: Capabilities =
            serde_json::from_str(r#"{"upload_chunk_bytes":1024}"#).expect("json");
        assert!(!capabilities.stream_tickets);
    }

    #[test]
    fn a_server_from_before_versions_reports_none_and_no_features() {
        let capabilities: Capabilities =
            serde_json::from_str(r#"{"upload_chunk_bytes":1024,"stream_tickets":true}"#)
                .expect("json");
        assert_eq!(capabilities.version, None);
        assert!(capabilities.features.is_empty());
    }
}
