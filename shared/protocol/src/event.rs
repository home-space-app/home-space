use serde::{Deserialize, Serialize};

use uuid::Uuid;

use crate::{DeviceInfo, Node, NodeId, ProtectionState, TransferState, TransferSummary};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    NodeCreated {
        node: Node,
    },
    NodeUpdated {
        node: Node,
    },
    NodeDeleted {
        id: NodeId,
        parent_id: Option<NodeId>,
    },
    TrashChanged,
    DevicesChanged,
    TransferReceived {
        transfer: TransferSummary,
    },
    TransferChanged {
        id: Uuid,
        state: TransferState,
    },
    ProtectionChanged {
        node_id: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<ProtectionState>,
    },
    Resync,
    /// Server alerts were raised, changed or resolved; sent to administrators.
    ServerAlertsChanged,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello { device: DeviceInfo },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resync_serializes_as_a_bare_tag() {
        assert_eq!(
            serde_json::to_string(&Event::Resync).expect("json"),
            r#"{"type":"resync"}"#
        );
    }

    #[test]
    fn trash_changed_serializes_as_a_bare_tag() {
        assert_eq!(
            serde_json::to_string(&Event::TrashChanged).expect("json"),
            r#"{"type":"trash_changed"}"#
        );
    }

    #[test]
    fn devices_changed_serializes_as_a_bare_tag() {
        assert_eq!(
            serde_json::to_string(&Event::DevicesChanged).expect("json"),
            r#"{"type":"devices_changed"}"#
        );
    }

    #[test]
    fn server_alerts_changed_serializes_as_a_bare_tag() {
        assert_eq!(
            serde_json::to_string(&Event::ServerAlertsChanged).expect("json"),
            r#"{"type":"server_alerts_changed"}"#
        );
    }

    #[test]
    fn hello_round_trips() {
        let hello = ClientMessage::Hello {
            device: DeviceInfo {
                id: Uuid::nil(),
                name: "Laptop".to_owned(),
                platform: crate::PLATFORM_LINUX.to_owned(),
                version: None,
                requires: Vec::new(),
            },
        };
        let json = serde_json::to_string(&hello).expect("json");
        assert!(json.contains(r#""type":"hello""#));
        assert_eq!(
            serde_json::from_str::<ClientMessage>(&json).expect("back"),
            hello
        );
    }

    #[test]
    fn deleted_event_round_trips() {
        let event = Event::NodeDeleted {
            id: NodeId(Uuid::nil()),
            parent_id: None,
        };
        let json = serde_json::to_string(&event).expect("json");
        assert!(json.contains(r#""type":"node_deleted""#));
        assert_eq!(serde_json::from_str::<Event>(&json).expect("back"), event);
    }
}
