use db::{Node, NodeId, Patch};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreOptions {
    pub keep_both: bool,
    pub version_of: Option<NodeId>,
    pub auto_upload: bool,
}

#[derive(Clone, Debug, Default)]
pub struct NodeUpdate {
    pub name: Option<String>,
    pub parent_id: Patch<NodeId>,
}

#[derive(Clone, Debug)]
pub enum StoreOutcome {
    Created(Node),
    Unchanged(Node),
    /// The content was already stored, but the file only had the fallback type and the upload
    /// told a sharper one, which the file now has.
    Retyped(Node),
    Versioned {
        node: Node,
        archived: Uuid,
    },
    Archived {
        node: Node,
        archived: Uuid,
    },
}

impl StoreOutcome {
    pub fn into_node(self) -> Node {
        match self {
            Self::Created(node)
            | Self::Unchanged(node)
            | Self::Retyped(node)
            | Self::Versioned { node, .. }
            | Self::Archived { node, .. } => node,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MoveOutcome {
    pub node: Node,
    pub updated: Vec<Node>,
    pub deleted: Vec<Node>,
    pub content_changed: Vec<NodeId>,
    /// Blobs no row may point at any more once the move committed; see
    /// `ContentStore::release_blobs`.
    pub released_blobs: Vec<Uuid>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MoveConflict {
    pub source: Node,
    pub path: String,
    pub existing: Option<Node>,
}

#[derive(Clone, Debug, Default)]
pub struct MoveBatch {
    pub target: Option<Node>,
    pub moved: Vec<Node>,
    pub skipped: Vec<Node>,
    pub conflicts: Vec<MoveConflict>,
    pub updated: Vec<Node>,
    pub deleted: Vec<Node>,
    pub content_changed: Vec<NodeId>,
    /// Blobs no row may point at any more once the move committed; see
    /// `ContentStore::release_blobs`.
    pub released_blobs: Vec<Uuid>,
    pub binned: bool,
}

#[derive(Clone, Debug)]
pub struct TrashOutcome {
    pub node: Node,
    pub trashed: Vec<Node>,
    pub purged: db::DeletedNodes,
}
