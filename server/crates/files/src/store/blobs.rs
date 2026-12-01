use std::{io, path::Path};

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use tokio::{fs, io::AsyncWriteExt};
use uuid::Uuid;

use db::UserId;

use super::{BLOBS_DIR, BlobStore, StagedBlob, TMP_DIR, ignore_missing, rename_into};
use crate::{BodyError, FilesError};

impl BlobStore {
    pub async fn stage<S>(&self, body: S, max_bytes: u64) -> Result<StagedBlob, FilesError>
    where
        S: Stream<Item = Result<Bytes, BodyError>>,
    {
        let blob_id = Uuid::now_v7();
        let path = self.root.join(TMP_DIR).join(blob_id.to_string());
        let staged = Self::write_stream(&path, body, max_bytes).await;
        match staged {
            Ok((size, sha256)) => Ok(StagedBlob {
                path,
                blob_id,
                size,
                sha256,
            }),
            Err(err) => {
                let _ = fs::remove_file(&path).await;
                Err(err)
            }
        }
    }

    pub async fn commit(&self, staged: &StagedBlob, owner: UserId) -> io::Result<()> {
        rename_into(&staged.path, &self.blob_path(owner, staged.blob_id)).await
    }

    /// Stages a copy of an existing blob under a new id, as a hard link where the file system
    /// allows it.
    pub async fn stage_copy(
        &self,
        owner: UserId,
        blob: Uuid,
        size: u64,
        sha256: Vec<u8>,
    ) -> io::Result<StagedBlob> {
        let blob_id = Uuid::now_v7();
        let path = self.root.join(TMP_DIR).join(blob_id.to_string());
        let source = self.blob_path(owner, blob);
        if fs::hard_link(&source, &path).await.is_err() {
            fs::copy(&source, &path).await?;
        }
        Ok(StagedBlob {
            path,
            blob_id,
            size,
            sha256,
        })
    }

    /// Stores content copied from another instance under the blob id it has there, if it is
    /// what that blob must hold. Returns `false`, and keeps nothing, when it is not.
    pub async fn receive<S>(
        &self,
        owner: UserId,
        blob_id: Uuid,
        body: S,
        size: u64,
        sha256: &[u8],
    ) -> Result<bool, FilesError>
    where
        S: Stream<Item = Result<Bytes, BodyError>>,
    {
        let staged = match self.stage(body, size).await {
            Ok(staged) => staged,
            Err(FilesError::TooLarge { .. }) => return Ok(false),
            Err(err) => return Err(err),
        };
        if staged.size != size || staged.sha256 != sha256 {
            self.discard(staged).await;
            return Ok(false);
        }
        let target = self.blob_path(owner, blob_id);
        if let Err(err) = rename_into(&staged.path, &target).await {
            self.discard(staged).await;
            return Err(err.into());
        }
        Ok(true)
    }

    pub async fn discard(&self, staged: StagedBlob) {
        let _ = fs::remove_file(&staged.path).await;
    }

    pub async fn open_blob(&self, owner: UserId, blob: Uuid) -> io::Result<fs::File> {
        fs::File::open(self.blob_path(owner, blob)).await
    }

    pub async fn has_blob(&self, owner: UserId, blob: Uuid) -> io::Result<bool> {
        fs::try_exists(self.blob_path(owner, blob)).await
    }

    pub async fn remove(&self, owner: UserId, blob: Uuid) -> io::Result<()> {
        ignore_missing(fs::remove_file(self.blob_path(owner, blob)).await)
    }

    /// Every blob on disk; names that are not ids are left out.
    pub async fn blob_ids(&self) -> io::Result<Vec<(UserId, Uuid)>> {
        let mut found = Vec::new();
        let mut owners = fs::read_dir(self.root.join(BLOBS_DIR)).await?;
        while let Some(owner) = owners.next_entry().await? {
            let Some(owner_id) = parse_id(&owner.file_name()) else {
                continue;
            };
            if !owner.file_type().await?.is_dir() {
                continue;
            }
            let mut blobs = fs::read_dir(owner.path()).await?;
            while let Some(blob) = blobs.next_entry().await? {
                if let Some(blob_id) = parse_id(&blob.file_name()) {
                    found.push((UserId(owner_id), blob_id));
                }
            }
        }
        Ok(found)
    }

    pub async fn remove_user(&self, owner: UserId) -> io::Result<()> {
        ignore_missing(fs::remove_dir_all(self.root.join(BLOBS_DIR).join(owner.to_string())).await)
    }

    async fn write_stream<S>(
        path: &Path,
        body: S,
        max_bytes: u64,
    ) -> Result<(u64, Vec<u8>), FilesError>
    where
        S: Stream<Item = Result<Bytes, BodyError>>,
    {
        futures_util::pin_mut!(body);
        let mut file = fs::File::create(path).await?;
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        while let Some(chunk) = body.next().await {
            let chunk = chunk?;
            size += chunk.len() as u64;
            if size > max_bytes {
                return Err(FilesError::TooLarge { limit: max_bytes });
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.sync_all().await?;
        Ok((size, hasher.finalize().to_vec()))
    }
}

fn parse_id(name: &std::ffi::OsStr) -> Option<Uuid> {
    name.to_str().and_then(|name| Uuid::parse_str(name).ok())
}
