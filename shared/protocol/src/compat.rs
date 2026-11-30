use serde::{Deserialize, Serialize};

use crate::version::Version;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Compatibility {
    Same,
    Warning { newer: Newer },
    Error { reason: Incompatibility },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Newer {
    Server,
    Client,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "features", rename_all = "snake_case")]
pub enum Incompatibility {
    MajorVersion,
    MissingFeatures(Vec<String>),
}

pub fn check<F, R>(
    server_version: Option<&str>,
    server_features: &[F],
    client_version: &str,
    client_requires: &[R],
) -> Compatibility
where
    F: AsRef<str>,
    R: AsRef<str>,
{
    if server_version == Some(client_version) {
        return Compatibility::Same;
    }
    let server = server_version.and_then(Version::parse);
    let client = Version::parse(client_version);
    let missing: Vec<String> = client_requires
        .iter()
        .map(AsRef::as_ref)
        .filter(|required| {
            !server_features
                .iter()
                .any(|feature| feature.as_ref() == *required)
        })
        .map(str::to_owned)
        .collect();
    match (&server, &client) {
        (Some(server), Some(client)) if server.major != client.major => Compatibility::Error {
            reason: Incompatibility::MajorVersion,
        },
        _ if !missing.is_empty() => Compatibility::Error {
            reason: Incompatibility::MissingFeatures(missing),
        },
        (Some(server), Some(client)) if server > client => Compatibility::Warning {
            newer: Newer::Server,
        },
        (Some(server), Some(client)) if server < client => Compatibility::Warning {
            newer: Newer::Client,
        },
        _ => Compatibility::Warning {
            newer: Newer::Unknown,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: &[&str] = &[];

    #[test]
    fn the_same_version_is_same() {
        assert_eq!(
            check(Some("0.13.0"), NONE, "0.13.0", NONE),
            Compatibility::Same
        );
    }

    #[test]
    fn a_newer_server_is_a_warning() {
        assert_eq!(
            check(Some("0.14.0"), NONE, "0.13.0", NONE),
            Compatibility::Warning {
                newer: Newer::Server
            }
        );
    }

    #[test]
    fn a_newer_client_with_everything_it_needs_is_a_warning() {
        assert_eq!(
            check(
                Some("0.13.0"),
                &["device_remove"],
                "0.13.2",
                &["device_remove"]
            ),
            Compatibility::Warning {
                newer: Newer::Client
            }
        );
    }

    #[test]
    fn a_missing_feature_is_an_error() {
        assert_eq!(
            check(Some("0.13.0"), &["a"], "0.14.0", &["a", "b"]),
            Compatibility::Error {
                reason: Incompatibility::MissingFeatures(vec!["b".to_owned()])
            }
        );
    }

    #[test]
    fn a_different_major_is_an_error_even_when_features_match() {
        assert_eq!(
            check(Some("2.0.0"), &["a"], "1.4.0", &["a"]),
            Compatibility::Error {
                reason: Incompatibility::MajorVersion
            }
        );
    }

    #[test]
    fn a_different_major_wins_over_missing_features() {
        assert_eq!(
            check(Some("2.0.0"), NONE, "1.4.0", &["a"]),
            Compatibility::Error {
                reason: Incompatibility::MajorVersion
            }
        );
    }

    #[test]
    fn a_server_without_a_version_is_an_unknown_warning() {
        assert_eq!(
            check(None, NONE, "0.13.0", NONE),
            Compatibility::Warning {
                newer: Newer::Unknown
            }
        );
    }

    #[test]
    fn a_server_without_a_version_is_an_error_once_the_client_requires_anything() {
        assert_eq!(
            check(None, NONE, "0.14.0", &["a"]),
            Compatibility::Error {
                reason: Incompatibility::MissingFeatures(vec!["a".to_owned()])
            }
        );
    }

    #[test]
    fn a_version_that_does_not_parse_is_at_worst_a_warning() {
        assert_eq!(
            check(Some("0.13.0"), NONE, "dev-1234", NONE),
            Compatibility::Warning {
                newer: Newer::Unknown
            }
        );
    }

    #[test]
    fn a_pre_release_of_the_same_numbers_is_older() {
        assert_eq!(
            check(Some("0.13.0"), NONE, "0.13.0-rc.1", NONE),
            Compatibility::Warning {
                newer: Newer::Server
            }
        );
    }

    #[test]
    fn serializes_with_a_state_tag() {
        let json = serde_json::to_value(Compatibility::Error {
            reason: Incompatibility::MissingFeatures(vec!["a".to_owned()]),
        })
        .expect("json");
        assert_eq!(
            json,
            serde_json::json!({"state": "error", "reason": {"kind": "missing_features", "features": ["a"]}})
        );
    }
}
