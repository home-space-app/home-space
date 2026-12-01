use time::OffsetDateTime;
use uuid::Uuid;

use crate::{NodeId, NodeKind};

#[derive(Clone, Debug, Default, PartialEq, Eq, sqlx::FromRow)]
pub struct NodeProperties {
    pub source_device: Option<String>,
}

#[derive(Clone, Debug)]
pub struct NewNode {
    pub id: NodeId,
    pub parent_id: Option<NodeId>,
    pub kind: NodeKind,
    pub name: String,
    pub size: i64,
    pub sha256: Option<Vec<u8>>,
    pub mime: String,
}

#[derive(Clone, Debug)]
pub struct NewContent {
    pub blob_id: Uuid,
    pub size: i64,
    pub sha256: Vec<u8>,
    pub mime: String,
    pub modified_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, Default)]
pub struct DeletedNodes {
    pub files: Vec<NodeId>,
    /// The blobs the deleted files and their versions pointed at. Another row may still point at
    /// one of them; check with `Db::unreferenced_blobs` before removing content.
    pub blobs: Vec<Uuid>,
}
