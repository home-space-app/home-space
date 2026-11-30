mod bin;
mod conflicts;
pub(crate) mod guard;
mod moves;
pub(crate) mod rules;
mod store;
mod types;

pub(crate) use bin::{restore, trash_node};
pub(crate) use moves::{move_nodes, update_node};
pub(crate) use store::{replace_content, store_file};
pub use types::{
    BlobOp, MoveBatch, MoveConflict, MoveOutcome, NodeUpdate, StoreOptions, StoreOutcome,
    TrashOutcome,
};

#[cfg(test)]
mod tests;
