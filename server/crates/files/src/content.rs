use bytes::Bytes;
use futures_util::Stream;
use time::OffsetDateTime;
use uuid::Uuid;

use db::{Db, DeletedNodes, NewContent, Node, NodeId, QuotaUsage, UserId};
use events::Events;

use crate::{
    BlobStore, BodyError, FilesError, StoreOutcome, emitted,
    store::StagedBlob,
    tree::{guard, rules::numbered_folder_name},
};

pub(crate) const FALLBACK_MIME: &str = "application/octet-stream";
const MAX_NUMBERED_NAMES: usize = 1000;

fn quota_exceeded(usage: QuotaUsage) -> FilesError {
    FilesError::QuotaExceeded {
        quota: u64::try_from(usage.quota).unwrap_or(0),
        available: usage.room(),
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ContentStore {
    pub(crate) db: Db,
    pub(crate) store: BlobStore,
    pub(crate) max_upload_bytes: u64,
    pub(crate) events: Events,
}

impl ContentStore {
    pub(crate) fn new(db: Db, store: BlobStore, max_upload_bytes: u64, events: Events) -> Self {
        Self {
            db,
            store,
            max_upload_bytes,
            events,
        }
    }

    pub(crate) fn acting(&self, device: Option<Uuid>) -> Self {
        Self {
            db: self.db.on_device(device),
            ..self.clone()
        }
    }

    pub(crate) async fn insert_folder(
        &self,
        owner: UserId,
        parent: Option<NodeId>,
        name: &str,
    ) -> Result<Node, FilesError> {
        let mut tx = self.db.transaction(owner).await?;
        guard::hold(&mut tx).await?;
        guard::refuse_invalid_name(&mut tx, parent, name).await?;
        let folder = tx.insert_folder(parent, name).await?;
        tx.commit().await?;
        Ok(folder)
    }

    pub(crate) async fn publish_stored(
        &self,
        stored: Result<StoreOutcome, FilesError>,
    ) -> Result<StoreOutcome, FilesError> {
        if let Ok(outcome) = &stored {
            self.events.publish(emitted::stored(outcome)).await;
        }
        stored
    }

    pub(crate) async fn check_quota(
        &self,
        owner: UserId,
        except: Option<Uuid>,
        needed: u64,
    ) -> Result<(), FilesError> {
        match self.db.quota_usage(owner, except).await? {
            Some(usage) if needed > usage.room() => Err(quota_exceeded(usage)),
            _ => Ok(()),
        }
    }

    pub(crate) async fn stage_within_quota<S>(
        &self,
        owner: UserId,
        body: S,
    ) -> Result<StagedBlob, FilesError>
    where
        S: Stream<Item = Result<Bytes, BodyError>>,
    {
        let usage = match self.db.quota_usage(owner, None).await? {
            Some(usage) if usage.room() < self.max_upload_bytes => usage,
            _ => return self.store.stage(body, self.max_upload_bytes).await,
        };
        match self.store.stage(body, usage.room()).await {
            Err(FilesError::TooLarge { .. }) => Err(quota_exceeded(usage)),
            staged => staged,
        }
    }

    pub(crate) async fn finish_store(
        &self,
        owner: UserId,
        staged: StagedBlob,
        stored: Result<StoreOutcome, FilesError>,
    ) -> Result<StoreOutcome, FilesError> {
        let outcome = match stored {
            Ok(outcome) => outcome,
            Err(err) => {
                self.store.discard(staged).await;
                return Err(err);
            }
        };
        let committed = match &outcome {
            StoreOutcome::Unchanged(_) | StoreOutcome::Retyped(_) => {
                self.store.discard(staged).await;
                return Ok(outcome);
            }
            StoreOutcome::Created(node) => {
                let committed = self.store.commit(&staged, owner).await;
                if committed.is_err() {
                    self.rollback_node(owner, node.id).await;
                }
                committed
            }
            StoreOutcome::Versioned { .. } | StoreOutcome::Archived { .. } => {
                self.store.commit(&staged, owner).await
            }
        };
        if let Err(err) = committed {
            self.store.discard(staged).await;
            return Err(err.into());
        }
        Ok(outcome)
    }

    /// Removes the content of the blobs that no file or version points at any more. Called
    /// after the transaction that dropped the references has committed.
    pub(crate) async fn release_blobs(&self, owner: UserId, blobs: &[Uuid]) {
        let unreferenced = match self.db.unreferenced_blobs(blobs).await {
            Ok(unreferenced) => unreferenced,
            Err(err) => {
                tracing::warn!(error = %err, "failed to check blob references");
                return;
            }
        };
        for blob_id in unreferenced {
            if let Err(err) = self.store.remove(owner, blob_id).await {
                tracing::warn!(%blob_id, error = %err, "failed to remove blob");
            }
        }
    }

    pub(crate) async fn remove_content(&self, owner: UserId, deleted: DeletedNodes) {
        self.release_blobs(owner, &deleted.blobs).await;
    }

    pub(crate) async fn rollback_node(&self, owner: UserId, id: NodeId) {
        if let Err(err) = self.db.delete_node(owner, id).await {
            tracing::error!(node_id = %id, error = %err, "failed to roll back node");
        }
    }

    pub(crate) async fn save_folder(
        &self,
        owner: UserId,
        parent: Option<NodeId>,
        name: &str,
    ) -> Result<Node, FilesError> {
        for n in 0..MAX_NUMBERED_NAMES {
            let candidate = numbered_folder_name(name, n);
            match self.insert_folder(owner, parent, &candidate).await {
                Err(FilesError::Conflict) => {}
                other => return other,
            }
        }
        Err(FilesError::Conflict)
    }

    pub(crate) async fn remove_transfer_files(&self, id: Uuid) {
        if let Err(err) = self.store.remove_transfer(id).await {
            tracing::warn!(transfer_id = %id, error = %err, "failed to remove transfer files");
        }
    }
}

fn size_as_i64(staged: &StagedBlob) -> i64 {
    i64::try_from(staged.size).unwrap_or(i64::MAX)
}

pub(crate) fn new_content(
    staged: &StagedBlob,
    content_type: Option<&str>,
    name: &str,
    modified_at: Option<OffsetDateTime>,
) -> NewContent {
    NewContent {
        blob_id: staged.blob_id,
        size: size_as_i64(staged),
        sha256: staged.sha256.clone(),
        mime: resolve_mime(content_type, name),
        modified_at,
    }
}

pub(crate) fn resolve_mime(declared: Option<&str>, name: &str) -> String {
    declared
        .and_then(|value| value.parse::<mime_guess::mime::Mime>().ok())
        .map(|mime| mime.essence_str().to_owned())
        .filter(|essence| essence != FALLBACK_MIME)
        .or_else(|| {
            mime_guess::from_path(name)
                .first()
                .map(|mime| mime.essence_str().to_owned())
        })
        .unwrap_or_else(|| FALLBACK_MIME.to_owned())
}
