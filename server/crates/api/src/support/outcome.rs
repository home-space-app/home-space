use axum::{Json, http::StatusCode};

use files::StoreOutcome;
use protocol::{Node, NodeId};

pub(crate) fn stored(outcome: StoreOutcome) -> (StatusCode, Json<Node>) {
    let status = match outcome {
        StoreOutcome::Created(_) => StatusCode::CREATED,
        StoreOutcome::Unchanged(_)
        | StoreOutcome::Retyped(_)
        | StoreOutcome::Versioned { .. }
        | StoreOutcome::Archived { .. } => StatusCode::OK,
    };
    (status, Json(outcome.into_node().into()))
}

pub(crate) fn saved_at_top(
    parent: Option<NodeId>,
    folders: Vec<db::Node>,
    files: Vec<StoreOutcome>,
) -> Vec<Node> {
    folders
        .into_iter()
        .chain(files.into_iter().map(StoreOutcome::into_node))
        .filter(|node| node.parent_id == parent)
        .map(Node::from)
        .collect()
}
