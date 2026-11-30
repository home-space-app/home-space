use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Node, NodeId};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Change {
    Upserted {
        seq: i64,
        node: Node,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_id: Option<Uuid>,
    },
    Deleted {
        seq: i64,
        id: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_id: Option<Uuid>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesResponse {
    pub changes: Vec<Change>,
    pub cursor: i64,
    pub more: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleted_change_is_tagged_and_round_trips() {
        let change = Change::Deleted {
            seq: 7,
            id: NodeId(Uuid::nil()),
            device_id: Some(Uuid::nil()),
        };
        let json = serde_json::to_string(&change).expect("json");
        assert!(json.contains(r#""type":"deleted""#));
        assert_eq!(serde_json::from_str::<Change>(&json).expect("back"), change);
    }

    #[test]
    fn a_change_from_an_older_server_has_no_device() {
        let json = r#"{"type":"deleted","seq":7,"id":"00000000-0000-0000-0000-000000000000"}"#;
        let change: Change = serde_json::from_str(json).expect("change");
        assert!(matches!(
            change,
            Change::Deleted {
                device_id: None,
                ..
            }
        ));
    }
}
