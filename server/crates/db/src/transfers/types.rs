use crate::{Node, NodeId, NodeKind, UserId};
use protocol::TransferState;
use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Transfer {
    pub id: Uuid,
    pub sender_id: UserId,
    pub sender_name: String,
    pub sender_device: Option<Uuid>,
    pub sender_device_name: Option<String>,
    pub recipient_id: UserId,
    pub recipient_name: String,
    pub recipient_device: Uuid,
    pub recipient_device_name: String,
    pub state: TransferState,
    pub total_bytes: i64,
    pub item_count: i32,
    pub file_count: i64,
    pub name: Option<String>,
    pub mime: Option<String>,
    pub message: Option<String>,
    pub created_at: OffsetDateTime,
    pub ready_at: Option<OffsetDateTime>,
    pub expires_at: OffsetDateTime,
    pub finished_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct TransferItem {
    pub id: Uuid,
    pub transfer_id: Uuid,
    pub path: String,
    pub kind: NodeKind,
    pub size: i64,
    pub sha256: Option<Vec<u8>>,
    pub mime: Option<String>,
    pub modified_at: Option<OffsetDateTime>,
    pub node_id: Option<NodeId>,
}

#[derive(Clone, Debug)]
pub struct NewTransfer {
    pub id: Uuid,
    pub sender: UserId,
    pub sender_device: Option<Uuid>,
    pub recipient: UserId,
    pub recipient_device: Uuid,
    pub message: Option<String>,
    pub expires_at: OffsetDateTime,
    pub items: Vec<TransferItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncomingScope {
    ToDevice(Uuid),
    AllExceptFrom(Option<Uuid>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpiredTransfer {
    pub id: Uuid,
    pub sender_id: UserId,
    pub recipient_id: UserId,
}

#[derive(Clone, Debug, PartialEq, FromRow)]
pub struct SubtreeNode {
    #[sqlx(flatten)]
    pub node: Node,
    pub rel: String,
}
