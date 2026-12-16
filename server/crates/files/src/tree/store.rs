use time::OffsetDateTime;

use db::{Db, NewContent, Node, NodeId, NodeKind, Tx, UserId};

use super::{
    StoreOptions, StoreOutcome, guard,
    rules::{ContentFate, not_after, numbered_file_name, same_content, uploaded_mime},
};
use crate::FilesError;

pub(crate) async fn store_file(
    db: &Db,
    owner: UserId,
    parent: Option<NodeId>,
    name: &str,
    content: NewContent,
    options: StoreOptions,
) -> Result<StoreOutcome, FilesError> {
    let content = not_after(content, OffsetDateTime::now_utc());
    let mut tx = db.transaction(owner).await?;
    guard::hold(&mut tx).await?;
    tx.require_folder(parent).await?;
    guard::refuse_invalid_name(&mut tx, parent, name).await?;
    let existing = tx.find_sibling(parent, NodeKind::File, name, None).await?;
    let (existing, name) = match existing {
        Some(file) if options.keep_both && Some(file.id) != options.version_of => {
            place_beside(&mut tx, parent, name, &content).await?
        }
        existing => (existing, name.to_owned()),
    };
    let outcome = match existing {
        Some(file) => apply_content(&mut tx, file, &content).await?,
        None => StoreOutcome::Created(tx.insert_file(parent, &name, &content).await?),
    };
    if options.auto_upload
        && let StoreOutcome::Created(file) | StoreOutcome::Versioned { node: file, .. } = &outcome
    {
        tx.record_source_device(file.id).await?;
    }
    tx.commit().await?;
    Ok(outcome)
}

pub(crate) async fn replace_content(
    db: &Db,
    owner: UserId,
    id: NodeId,
    content: NewContent,
) -> Result<StoreOutcome, FilesError> {
    let content = not_after(content, OffsetDateTime::now_utc());
    let mut tx = db.transaction(owner).await?;
    let file = tx.lock_node(id).await?;
    if file.kind != NodeKind::File {
        return Err(FilesError::NotFound);
    }
    let outcome = apply_content(&mut tx, file, &content).await?;
    tx.commit().await?;
    Ok(outcome)
}

async fn place_beside(
    tx: &mut Tx,
    parent: Option<NodeId>,
    name: &str,
    content: &NewContent,
) -> Result<(Option<Node>, String), FilesError> {
    let mut candidate = name.to_owned();
    for number in 1u32.. {
        match tx
            .find_sibling(parent, NodeKind::File, &candidate, None)
            .await?
        {
            None => return Ok((None, candidate)),
            Some(file) if same_content(&file, content.size, Some(&content.sha256)) => {
                return Ok((Some(file), candidate));
            }
            Some(_) => {
                candidate = numbered_file_name(name, number);
            }
        }
    }
    Err(FilesError::Conflict)
}

async fn apply_content(
    tx: &mut Tx,
    file: Node,
    content: &NewContent,
) -> Result<StoreOutcome, FilesError> {
    let outcome = match ContentFate::of(&file, content) {
        ContentFate::Unchanged => match uploaded_mime(&file, &content.mime) {
            Some(mime) => StoreOutcome::Retyped(tx.set_mime(file.id, &mime).await?),
            None => StoreOutcome::Unchanged(file),
        },
        ContentFate::Older(at) => {
            let archived = tx
                .insert_version(file.id, file.version, content, at)
                .await?;
            let node = tx.bump_version(file.id).await?;
            StoreOutcome::Archived { node, archived }
        }
        ContentFate::Current => {
            let archived = tx.archive_current(&file).await?;
            let node = tx.set_content(file.id, content).await?;
            StoreOutcome::Versioned { node, archived }
        }
    };
    Ok(outcome)
}
