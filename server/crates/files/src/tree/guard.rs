use db::{Db, Node, NodeId, Tx, UserId};
use protocol::rules::{node_name_problem, sealed_node_name_problem};

use crate::FilesError;

const CROSSING: &str =
    "Items cannot be moved into or out of a protected folder. Copy them instead.";

pub(crate) async fn hold(tx: &mut Tx) -> Result<(), FilesError> {
    Ok(tx.hold_protections().await?)
}

pub(crate) async fn refuse_crossing(
    tx: &mut Tx,
    node: &Node,
    parent: Option<NodeId>,
) -> Result<(), FilesError> {
    let from = tx.protected_folder_of(node.parent_id).await?;
    let to = tx.protected_folder_of(parent).await?;
    if from == to {
        Ok(())
    } else {
        Err(FilesError::Protected(CROSSING))
    }
}

pub(crate) async fn refuse_invalid_name(
    tx: &mut Tx,
    parent: Option<NodeId>,
    name: &str,
) -> Result<(), FilesError> {
    if node_name_problem(name).is_none() {
        return Ok(());
    }
    if sealed_node_name_problem(name).is_none() && tx.protected_folder_of(parent).await?.is_some() {
        Ok(())
    } else {
        Err(FilesError::InvalidName)
    }
}

pub(crate) async fn refuse_invalid_name_of(
    db: &Db,
    owner: UserId,
    parent: Option<NodeId>,
    name: &str,
) -> Result<(), FilesError> {
    if node_name_problem(name).is_none() {
        return Ok(());
    }
    let mut tx = db.transaction(owner).await?;
    refuse_invalid_name(&mut tx, parent, name).await
}
