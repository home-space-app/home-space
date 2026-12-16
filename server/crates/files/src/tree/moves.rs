use std::collections::{HashMap, HashSet};

use db::{Db, DbError, Node, NodeId, NodeKind, OnConflict, Tx, UserId};

use super::rules::sharper_mime;
use super::{
    MoveBatch, MoveOutcome, NodeUpdate, conflicts::plan_conflicts, guard, rules::FileMerge,
};
use crate::{FilesError, content::resolve_mime};

pub(crate) async fn update_node(
    db: &Db,
    owner: UserId,
    id: NodeId,
    update: NodeUpdate,
) -> Result<MoveOutcome, FilesError> {
    let mut tx = db.transaction(owner).await?;
    guard::hold(&mut tx).await?;
    let current = tx.lock_node(id).await?;
    let parent = update.parent_id.apply(current.parent_id);
    if parent != current.parent_id {
        guard::refuse_crossing(&mut tx, &current, parent).await?;
    }
    let name = update.name.unwrap_or_else(|| current.name.clone());
    let mut effects = Effects::default();
    let node = if parent == current.parent_id {
        guard::refuse_invalid_name(&mut tx, parent, &name).await?;
        let node = tx.relocate(id, parent, &name, true).await?;
        effects.updated.push(node.clone());
        node
    } else {
        tx.require_folder(parent).await?;
        if let Some(parent) = parent {
            refuse_cycle(&mut tx, &current, parent).await?;
        }
        let placement = Placement {
            node: current.clone(),
            parent,
            name,
            touch: true,
        };
        Placer::new(&mut tx, &HashSet::new(), None, &mut effects)
            .place(placement)
            .await?
            .unwrap_or_else(|| current.clone())
    };
    let node = retype_renamed(&mut tx, &current, node, &mut effects).await?;
    tx.commit().await?;
    Ok(MoveOutcome {
        node,
        updated: effects.updated,
        deleted: effects.deleted,
        content_changed: effects.content_changed,
        released_blobs: effects.released_blobs,
    })
}

/// A file stored with the fallback type gets the type its new name tells, e.g. "notes" renamed to
/// "notes.txt". Names in protected folders are sealed and tell nothing.
async fn retype_renamed(
    tx: &mut Tx,
    before: &Node,
    node: Node,
    effects: &mut Effects,
) -> Result<Node, FilesError> {
    if node.name == before.name {
        return Ok(node);
    }
    let Some(mime) = sharper_mime(&node, &resolve_mime(None, &node.name)) else {
        return Ok(node);
    };
    if tx.protected_folder_of(node.parent_id).await?.is_some() {
        return Ok(node);
    }
    let node = tx.set_mime(node.id, &mime).await?;
    for updated in &mut effects.updated {
        if updated.id == node.id {
            *updated = node.clone();
        }
    }
    Ok(node)
}

pub(crate) async fn move_nodes(
    db: &Db,
    owner: UserId,
    ids: &[NodeId],
    parent: Option<NodeId>,
    on_conflict: OnConflict,
) -> Result<MoveBatch, FilesError> {
    let mut tx = db.transaction(owner).await?;
    guard::hold(&mut tx).await?;
    let sources = select(&mut tx, ids).await?;
    for source in &sources {
        guard::refuse_crossing(&mut tx, source, parent).await?;
    }
    let target = match parent {
        Some(id) => Some(tx.lock_folder(id).await?),
        None => None,
    };
    let bin = match on_conflict {
        OnConflict::Skip => Some(tx.special_folders().await?.trash_id),
        OnConflict::Abort | OnConflict::Override => None,
    };
    let batch = move_into(&mut tx, sources, target, on_conflict, bin).await?;
    tx.commit().await?;
    Ok(batch)
}

pub(crate) async fn move_into(
    tx: &mut Tx,
    sources: Vec<Node>,
    target: Option<Node>,
    on_conflict: OnConflict,
    bin: Option<NodeId>,
) -> Result<MoveBatch, FilesError> {
    let parent = target.as_ref().map(|folder| folder.id);
    let mut batch = MoveBatch {
        target,
        ..MoveBatch::default()
    };
    if let Some(parent) = parent {
        for folder in sources.iter().filter(|node| node.kind == NodeKind::Folder) {
            refuse_cycle(tx, folder, parent).await?;
        }
    }
    let conflicts = plan_conflicts(tx, &sources, parent).await?;
    let skip = match on_conflict {
        OnConflict::Abort if !conflicts.is_empty() => {
            batch.conflicts = conflicts;
            return Ok(batch);
        }
        OnConflict::Skip => conflicts.iter().map(|c| c.source.id).collect(),
        OnConflict::Abort | OnConflict::Override => HashSet::new(),
    };
    let mut effects = Effects::default();
    let mut placer = Placer::new(tx, &skip, bin, &mut effects);
    for source in sources {
        let placement = Placement {
            name: source.name.clone(),
            node: source,
            parent,
            touch: true,
        };
        if let Some(node) = placer.place(placement).await? {
            batch.moved.push(node);
        }
    }
    batch.skipped = effects.skipped;
    batch.updated = effects.updated;
    batch.deleted = effects.deleted;
    batch.content_changed = effects.content_changed;
    batch.released_blobs = effects.released_blobs;
    batch.binned = effects.binned;
    Ok(batch)
}

async fn select(tx: &mut Tx, ids: &[NodeId]) -> Result<Vec<Node>, DbError> {
    let mut seen = HashSet::new();
    let ids = ids
        .iter()
        .copied()
        .filter(|id| seen.insert(*id))
        .collect::<Vec<_>>();
    let mut nodes = tx.lock_nodes(&ids).await?;
    let nested = tx.nested_in(&ids).await?;
    nodes.retain(|node| !nested.contains(&node.id));
    let order = ids
        .iter()
        .enumerate()
        .map(|(position, id)| (*id, position))
        .collect::<HashMap<_, _>>();
    nodes.sort_by_key(|node| order[&node.id]);
    Ok(nodes)
}

async fn refuse_cycle(tx: &mut Tx, node: &Node, parent: NodeId) -> Result<(), FilesError> {
    if tx.is_within(parent, node.id).await? {
        Err(FilesError::Cycle)
    } else {
        Ok(())
    }
}

#[derive(Default)]
struct Effects {
    updated: Vec<Node>,
    deleted: Vec<Node>,
    content_changed: Vec<NodeId>,
    released_blobs: Vec<uuid::Uuid>,
    skipped: Vec<Node>,
    binned: bool,
}

struct Placement {
    node: Node,
    parent: Option<NodeId>,
    name: String,
    touch: bool,
}

struct Placer<'a> {
    tx: &'a mut Tx,
    skip: &'a HashSet<NodeId>,
    bin: Option<NodeId>,
    effects: &'a mut Effects,
    pending: Vec<Placement>,
    emptied: Vec<Node>,
}

impl<'a> Placer<'a> {
    fn new(
        tx: &'a mut Tx,
        skip: &'a HashSet<NodeId>,
        bin: Option<NodeId>,
        effects: &'a mut Effects,
    ) -> Self {
        Self {
            tx,
            skip,
            bin,
            effects,
            pending: Vec::new(),
            emptied: Vec::new(),
        }
    }

    async fn place(&mut self, first: Placement) -> Result<Option<Node>, FilesError> {
        let placed = self.place_one(first).await?;
        if let Some(node) = &placed {
            self.effects.updated.push(node.clone());
        }
        while let Some(placement) = self.pending.pop() {
            if let Some(node) = self.place_one(placement).await?
                && node.kind == NodeKind::File
            {
                self.effects.updated.push(node);
            }
        }
        for folder in std::mem::take(&mut self.emptied).into_iter().rev() {
            if self.tx.remove_if_empty(folder.id).await? {
                self.effects.deleted.push(folder);
            }
        }
        Ok(placed)
    }

    async fn place_one(&mut self, placement: Placement) -> Result<Option<Node>, FilesError> {
        let Placement {
            node,
            parent,
            name,
            touch,
        } = placement;
        if self.skip.contains(&node.id) {
            self.leave(node).await?;
            return Ok(None);
        }
        let dest = self
            .tx
            .find_sibling(parent, node.kind, &name, Some(node.id))
            .await?;
        let placed = match dest {
            None => {
                guard::refuse_invalid_name(self.tx, parent, &name).await?;
                self.tx.relocate(node.id, parent, &name, touch).await?
            }
            Some(dest) if dest.kind == NodeKind::File => self.merge_file(node, &dest).await?,
            Some(dest) => self.merge_folder(node, &dest).await?,
        };
        Ok(Some(placed))
    }

    async fn leave(&mut self, node: Node) -> Result<(), FilesError> {
        if let Some(trash_id) = self.bin {
            let (_, purged) = self.tx.bin(&node, trash_id).await?;
            if !purged.files.is_empty() {
                return Err(FilesError::Protected(
                    "Files in a protected folder cannot be skipped into the recycle bin.",
                ));
            }
            self.effects.deleted.push(node.clone());
            self.effects.binned = true;
        }
        self.effects.skipped.push(node);
        Ok(())
    }

    async fn merge_file(&mut self, source: Node, dest: &Node) -> Result<Node, FilesError> {
        let merge = FileMerge::of(&source, dest);
        if merge.identical {
            self.effects.released_blobs.extend(source.blob_id);
        } else {
            self.tx.archive_current(dest).await?;
            self.effects.content_changed.push(dest.id);
        }
        let merged = self
            .tx
            .absorb(source.id, dest.id, merge.version_offset, &merge.state)
            .await?;
        self.effects.deleted.push(source);
        Ok(merged)
    }

    async fn merge_folder(&mut self, source: Node, dest: &Node) -> Result<Node, FilesError> {
        let children = self.tx.lock_children(source.id).await?;
        self.pending
            .extend(children.into_iter().map(|node| Placement {
                name: node.name.clone(),
                node,
                parent: Some(dest.id),
                touch: false,
            }));
        let merged = self
            .tx
            .set_dates(
                dest.id,
                dest.created_at.min(source.created_at),
                dest.updated_at.max(source.updated_at),
            )
            .await?;
        self.emptied.push(source);
        Ok(merged)
    }
}
