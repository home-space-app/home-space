use std::{
    io,
    path::{Path, PathBuf},
};

use tokio::fs;
use uuid::Uuid;

use db::UserId;

const BLOBS_DIR: &str = "blobs";
/// Where version content lived before blob ids; moved into `blobs/` by `BlobStore::open`.
const LEGACY_VERSIONS_DIR: &str = "versions";
const TMP_DIR: &str = "tmp";
const UPLOADS_DIR: &str = "uploads";
const TRANSFERS_DIR: &str = "transfers";
const HASH_BUFFER: usize = 1024 * 1024;

mod blobs;
mod partials;
mod transfers;

/// Content written but not yet referenced by a file or version. `commit` moves it to
/// `blobs/<owner>/<blob_id>`, where it stays unchanged until no row points at it any more.
#[derive(Debug)]
pub struct StagedBlob {
    path: PathBuf,
    pub blob_id: Uuid,
    pub size: u64,
    pub sha256: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct BlobStore {
    root: PathBuf,
}

impl BlobStore {
    pub async fn open(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        fs::create_dir_all(root.join(BLOBS_DIR)).await?;
        fs::create_dir_all(root.join(TMP_DIR)).await?;
        fs::create_dir_all(root.join(UPLOADS_DIR)).await?;
        fs::create_dir_all(root.join(TRANSFERS_DIR)).await?;
        let store = Self { root };
        store.move_legacy_versions().await?;
        Ok(store)
    }

    /// Versions were stored at `versions/<owner>/<version id>`. The blob id of an existing
    /// version is its id, so each file moves to `blobs/<owner>/<version id>` (a rename on the
    /// same disk).
    async fn move_legacy_versions(&self) -> io::Result<()> {
        let legacy = self.root.join(LEGACY_VERSIONS_DIR);
        let mut owners = match fs::read_dir(&legacy).await {
            Ok(owners) => owners,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        let mut moved = 0usize;
        while let Some(owner) = owners.next_entry().await? {
            if owner.file_type().await?.is_dir() {
                moved += self
                    .move_legacy_owner(&owner.path(), &owner.file_name())
                    .await?;
            }
        }
        fs::remove_dir(&legacy).await?;
        if moved > 0 {
            tracing::info!(moved, "moved version files into blobs/");
        }
        Ok(())
    }

    async fn move_legacy_owner(&self, dir: &Path, owner: &std::ffi::OsStr) -> io::Result<usize> {
        let target = self.root.join(BLOBS_DIR).join(owner);
        fs::create_dir_all(&target).await?;
        let mut moved = 0;
        let mut versions = fs::read_dir(dir).await?;
        while let Some(version) = versions.next_entry().await? {
            fs::rename(version.path(), target.join(version.file_name())).await?;
            moved += 1;
        }
        fs::remove_dir(dir).await?;
        Ok(moved)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub async fn disk_space(&self) -> io::Result<Option<protocol::DiskSpace>> {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || disk_space(&root))
            .await
            .map_err(io::Error::other)?
    }

    fn partial_path(&self, upload: Uuid) -> PathBuf {
        self.root.join(UPLOADS_DIR).join(upload.to_string())
    }

    pub fn blob_path(&self, owner: UserId, blob: Uuid) -> PathBuf {
        self.root
            .join(BLOBS_DIR)
            .join(owner.to_string())
            .join(blob.to_string())
    }
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

async fn rename_into(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir).await?;
    }
    fs::rename(from, to).await
}

#[cfg(unix)]
fn disk_space(path: &Path) -> io::Result<Option<protocol::DiskSpace>> {
    let stats = rustix::fs::statvfs(path)?;
    let block = stats.f_frsize;
    Ok(Some(protocol::DiskSpace {
        total: stats.f_blocks.saturating_mul(block),
        available: stats.f_bavail.saturating_mul(block),
    }))
}

#[cfg(not(unix))]
fn disk_space(_path: &Path) -> io::Result<Option<protocol::DiskSpace>> {
    Ok(None)
}

#[cfg(test)]
mod tests;
