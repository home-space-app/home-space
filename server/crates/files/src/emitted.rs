use db::{Node, NodeKind};

use crate::{MoveBatch, MoveOutcome, StoreOutcome};
use events::DomainEvent;

pub(crate) fn stored(outcome: &StoreOutcome) -> Vec<DomainEvent> {
    match outcome {
        StoreOutcome::Created(node) => vec![DomainEvent::NodeCreated(node.clone())],
        StoreOutcome::Versioned { node, .. } => vec![
            DomainEvent::ContentChanged {
                owner: node.owner_id,
                node: node.id,
            },
            DomainEvent::NodeUpdated(node.clone()),
        ],
        StoreOutcome::Archived { node, .. } | StoreOutcome::Retyped(node) => {
            vec![DomainEvent::NodeUpdated(node.clone())]
        }
        StoreOutcome::Unchanged(_) => Vec::new(),
    }
}

pub(crate) fn moved(outcome: &MoveOutcome) -> Vec<DomainEvent> {
    relocated(
        &outcome.updated,
        &outcome.deleted,
        &outcome.content_changed,
        outcome.node.owner_id,
    )
}

pub(crate) fn moved_batch(
    owner: db::UserId,
    batch: &MoveBatch,
    trash_changed: bool,
) -> Vec<DomainEvent> {
    let mut events = relocated(
        &batch.updated,
        &batch.deleted,
        &batch.content_changed,
        owner,
    );
    if trash_changed {
        events.push(DomainEvent::TrashChanged { owner });
    }
    events
}

pub(crate) fn saved(folders: &[Node], files: &[StoreOutcome]) -> Vec<DomainEvent> {
    let mut events: Vec<DomainEvent> = folders
        .iter()
        .map(|folder| DomainEvent::NodeCreated(folder.clone()))
        .collect();
    events.extend(files.iter().flat_map(stored));
    events
}

fn relocated(
    updated: &[Node],
    deleted: &[Node],
    content_changed: &[db::NodeId],
    owner: db::UserId,
) -> Vec<DomainEvent> {
    let mut events: Vec<DomainEvent> = updated
        .iter()
        .map(|node| DomainEvent::NodeMoved(node.clone()))
        .collect();
    events.extend(
        deleted
            .iter()
            .map(|node| DomainEvent::NodeDeleted(node.clone())),
    );
    events.extend(
        content_changed
            .iter()
            .map(|&node| DomainEvent::ContentChanged { owner, node }),
    );
    events
}

pub(crate) fn restored_content(batch: &MoveBatch, owner: db::UserId) -> Vec<DomainEvent> {
    batch
        .updated
        .iter()
        .filter(|node| node.kind == NodeKind::File)
        .map(|node| DomainEvent::ContentChanged {
            owner,
            node: node.id,
        })
        .collect()
}
