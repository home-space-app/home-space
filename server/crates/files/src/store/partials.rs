use std::{
    collections::HashSet,
    io,
    path::Path,
    time::{Duration, SystemTime},
};

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt, BufWriter},
};
use uuid::Uuid;

use super::{BlobStore, HASH_BUFFER, StagedBlob, TMP_DIR, UPLOADS_DIR, ignore_missing};
use crate::{BodyError, FilesError};

const WRITE_BUFFER: usize = 2 * 1024 * 1024;

impl BlobStore {
    pub async fn create_partial(&self, upload: Uuid) -> io::Result<()> {
        fs::File::create(self.partial_path(upload)).await.map(drop)
    }

    pub async fn partial_len(&self, upload: Uuid) -> Result<u64, FilesError> {
        match fs::metadata(self.partial_path(upload)).await {
            Ok(meta) => Ok(meta.len()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Err(FilesError::NotFound),
            Err(err) => Err(err.into()),
        }
    }

    pub async fn append<S>(
        &self,
        upload: Uuid,
        offset: u64,
        size: u64,
        body: S,
        mut on_written: impl FnMut(&[u8]),
    ) -> Result<u64, FilesError>
    where
        S: Stream<Item = Result<Bytes, BodyError>>,
    {
        let file = match fs::OpenOptions::new()
            .append(true)
            .open(self.partial_path(upload))
            .await
        {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(FilesError::NotFound),
            Err(err) => return Err(err.into()),
        };
        let current = file.metadata().await?.len();
        if current != offset {
            return Err(FilesError::OffsetMismatch { current });
        }
        let mut file = BufWriter::with_capacity(WRITE_BUFFER, file);
        futures_util::pin_mut!(body);
        let mut len = offset;
        let written = async {
            while let Some(chunk) = body.next().await {
                let chunk = chunk?;
                if len + chunk.len() as u64 > size {
                    return Err(FilesError::TooLarge { limit: size });
                }
                file.write_all(&chunk).await?;
                len += chunk.len() as u64;
                on_written(&chunk);
            }
            Ok(())
        }
        .await;
        let flushed = file.flush().await;
        written?;
        flushed?;
        file.get_ref().sync_all().await?;
        Ok(len)
    }

    pub async fn hash_partial(&self, upload: Uuid) -> io::Result<Sha256> {
        let mut file = fs::File::open(self.partial_path(upload)).await?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; HASH_BUFFER];
        loop {
            let read = file.read(&mut buffer).await?;
            if read == 0 {
                return Ok(hasher);
            }
            hasher.update(&buffer[..read]);
        }
    }

    pub fn adopt_partial(&self, upload: Uuid, size: u64, sha256: Vec<u8>) -> StagedBlob {
        StagedBlob {
            path: self.partial_path(upload),
            blob_id: Uuid::now_v7(),
            size,
            sha256,
        }
    }

    pub async fn remove_partial(&self, upload: Uuid) -> io::Result<()> {
        ignore_missing(fs::remove_file(self.partial_path(upload)).await)
    }

    pub async fn sweep(&self, live: &HashSet<Uuid>, older_than: Duration) -> io::Result<usize> {
        let cutoff = SystemTime::now()
            .checked_sub(older_than)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let staged = Self::sweep_dir(&self.root.join(TMP_DIR), cutoff, |_| true).await?;
        let orphans = Self::sweep_dir(&self.root.join(UPLOADS_DIR), cutoff, |name| {
            name.parse::<Uuid>().map_or(true, |id| !live.contains(&id))
        })
        .await?;
        Ok(staged + orphans)
    }

    async fn sweep_dir(
        dir: &Path,
        cutoff: SystemTime,
        removable: impl Fn(&str) -> bool,
    ) -> io::Result<usize> {
        let mut removed = 0;
        let mut entries = fs::read_dir(dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let meta = entry.metadata().await?;
            let stale = meta.modified().is_ok_and(|at| at < cutoff);
            let name = entry.file_name();
            if meta.is_file() && stale && removable(&name.to_string_lossy()) {
                match fs::remove_file(entry.path()).await {
                    Ok(()) => removed += 1,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                }
            }
        }
        Ok(removed)
    }
}
