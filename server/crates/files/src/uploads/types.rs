use db::NodeId;

use time::OffsetDateTime;
use uuid::Uuid;

use crate::{StoreOptions, StoreOutcome};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadTarget {
    New {
        parent: Option<NodeId>,
        name: String,
        options: StoreOptions,
    },
    Replace(NodeId),
    TransferItem(Uuid),
}

#[derive(Clone, Debug)]
pub struct UploadRequest<'a> {
    pub target: UploadTarget,
    pub size: u64,
    pub content_type: Option<&'a str>,
    pub modified_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadStatus {
    pub id: Uuid,
    pub offset: u64,
    pub size: u64,
}

#[derive(Debug)]
pub enum ChunkOutcome {
    Partial {
        offset: u64,
    },
    Complete(StoreOutcome),
    Transferred {
        size: u64,
        ready: Option<db::Transfer>,
    },
}
