use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{NodeId, NodeKind, UserRef};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
#[serde(rename_all = "lowercase")]
pub enum TransferState {
    Uploading,
    Ready,
    Declined,
    Downloaded,
    Saved,
    Cancelled,
    Expired,
}

impl TransferState {
    pub fn is_finished(self) -> bool {
        !matches!(self, Self::Uploading | Self::Ready)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTransferItem {
    pub path: String,
    pub kind: NodeKind,
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub modified_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateTransfer {
    pub recipient_id: crate::UserId,
    pub recipient_device: Uuid,
    pub items: Vec<NewTransferItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedTransferItem {
    pub id: Uuid,
    pub path: String,
    pub upload_needed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedTransfer {
    pub id: Uuid,
    pub state: TransferState,
    pub items: Vec<CreatedTransferItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferSummary {
    pub id: Uuid,
    pub sender: UserRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_device: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_device_name: Option<String>,
    pub recipient: UserRef,
    pub recipient_device: Uuid,
    pub recipient_device_name: String,
    pub state: TransferState,
    pub total_bytes: u64,
    pub item_count: u32,
    #[serde(default)]
    pub file_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferItem {
    pub id: Uuid,
    pub path: String,
    pub kind: NodeKind,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub modified_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    #[serde(flatten)]
    pub summary: TransferSummary,
    pub items: Vec<TransferItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingQuery {
    #[serde(default)]
    pub this_device: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveTransfer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<NodeId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_item_needs_only_a_path_and_a_kind() {
        let item: NewTransferItem =
            serde_json::from_str(r#"{"path":"a.txt","kind":"file","size":3}"#).expect("json");
        assert_eq!(item.node_id, None);
        assert_eq!(item.size, 3);
    }

    #[test]
    fn states_are_lowercase() {
        assert_eq!(
            serde_json::to_string(&TransferState::Downloaded).expect("json"),
            r#""downloaded""#
        );
        assert!(TransferState::Declined.is_finished());
        assert!(!TransferState::Ready.is_finished());
    }
}
