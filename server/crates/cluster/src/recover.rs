//! An old primary that wrote changes after it was replaced sends the files among them to the new
//! primary before it loads a snapshot. They land in each owner's Lost & Found; its other
//! changes are dropped (docs/todo/replication.md, open question 4).

use tokio_util::io::ReaderStream;

use db::{Db, DbError, NodeKind};
use files::BlobStore;

use crate::{ClusterError, client::PeerClient, wire::RecoveredQuery};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Files the new primary took.
    pub sent: usize,
    /// Files it refused: an owner it does not have, or no room left.
    pub refused: usize,
    /// Files deleted since, binned, or without content on this disk.
    pub skipped: usize,
}

/// Sends every file this instance's log wrote from `from_seq` on, that still exists here, into
/// `folder` in its owner's Lost & Found on the primary `client` talks to.
pub async fn recover_files(
    db: &Db,
    store: &BlobStore,
    client: &PeerClient,
    from_seq: i64,
    folder: &str,
) -> Result<RecoveryReport, ClusterError> {
    let mut report = RecoveryReport::default();
    for file in db.files_written_since(from_seq).await? {
        let node = match db.get_node(file.owner, file.id).await {
            Ok(node) => node,
            Err(DbError::NotFound) => {
                report.skipped += 1;
                continue;
            }
            Err(err) => return Err(err.into()),
        };
        let (NodeKind::File, Some(blob_id)) = (node.kind, node.blob_id) else {
            report.skipped += 1;
            continue;
        };
        let folders = db.special_folders(file.owner).await?;
        let ancestors = db.list_ancestors(file.owner, file.id).await?;
        if ancestors.iter().any(|folder| folder.id == folders.trash_id) {
            report.skipped += 1;
            continue;
        }
        let content = match store.open_blob(file.owner, blob_id).await {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                report.skipped += 1;
                continue;
            }
            Err(err) => return Err(err.into()),
        };
        let path = std::iter::once(folder)
            .chain(
                ancestors
                    .iter()
                    .filter(|ancestor| ancestor.id != folders.lost_and_found_id)
                    .map(|ancestor| ancestor.name.as_str()),
            )
            .chain(std::iter::once(node.name.as_str()))
            .collect::<Vec<_>>()
            .join("/");
        let query = RecoveredQuery {
            owner: file.owner.0,
            path,
            modified_at: Some(node.updated_at.unix_timestamp()),
        };
        if client.recover(&query, ReaderStream::new(content)).await? {
            report.sent += 1;
        } else {
            report.refused += 1;
        }
    }
    Ok(report)
}
