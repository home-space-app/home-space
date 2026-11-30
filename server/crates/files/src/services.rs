use std::time::Duration;

use db::{Db, UserId};
use events::Events;

use crate::{
    BlobStore, DuplicateService, FilesError, NodeService, TransferService, TrashService,
    UploadService, VersionService, content::ContentStore,
};

pub const DEFAULT_CHUNK_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct FilesConfig {
    pub max_upload_bytes: u64,
    pub chunk_bytes: u64,
    pub transfer_ttl: Duration,
    pub max_transfer_bytes: Option<u64>,
}

impl FilesConfig {
    pub fn new(max_upload_bytes: u64) -> Self {
        Self {
            max_upload_bytes,
            chunk_bytes: DEFAULT_CHUNK_BYTES,
            transfer_ttl: crate::DEFAULT_TRANSFER_TTL,
            max_transfer_bytes: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct FileServices {
    pub nodes: NodeService,
    pub versions: VersionService,
    pub trash: TrashService,
    pub uploads: UploadService,
    pub transfers: TransferService,
    pub duplicates: DuplicateService,
    content: ContentStore,
}

impl FileServices {
    pub fn new(db: Db, store: BlobStore, config: FilesConfig, events: Events) -> Self {
        let content = ContentStore::new(db, store, config.max_upload_bytes, events);
        let uploads = UploadService::new(content.clone(), config.chunk_bytes);
        Self {
            nodes: NodeService::new(content.clone()),
            versions: VersionService::new(content.clone()),
            trash: TrashService::new(content.clone()),
            transfers: TransferService::new(
                content.clone(),
                uploads.clone(),
                config.transfer_ttl,
                config.max_transfer_bytes,
            ),
            uploads,
            duplicates: DuplicateService::new(content.clone()),
            content,
        }
    }

    pub fn store(&self) -> &BlobStore {
        &self.content.store
    }

    pub async fn ping(&self) -> Result<(), FilesError> {
        Ok(self.content.db.ping().await?)
    }

    pub async fn delete_due_users(&self) -> Result<Vec<UserId>, FilesError> {
        let mut deleted = Vec::new();
        for user in self.content.db.due_deletions().await? {
            match self.delete_user(user).await {
                Ok(true) => deleted.push(user),
                Ok(false) => {}
                Err(err) => {
                    tracing::error!(%user, error = %err, "deleting a user failed; will retry");
                }
            }
        }
        Ok(deleted)
    }

    async fn delete_user(&self, user: UserId) -> Result<bool, FilesError> {
        let Some(left) = self.content.db.due_user_leftovers(user).await? else {
            return Ok(false);
        };
        self.content.store.remove_user(user).await?;
        for transfer in left.transfers {
            self.content.store.remove_transfer(transfer).await?;
        }
        for upload in left.uploads {
            self.content.store.remove_partial(upload).await?;
        }
        Ok(self.content.db.delete_due_user(user).await?)
    }
}

#[cfg(test)]
mod tests;
