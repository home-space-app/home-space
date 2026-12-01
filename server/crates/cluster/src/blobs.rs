//! A secondary copies the content of each file and version from its primary after the row that
//! points at it. Blobs never change once written, so each one is fetched once.

use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use futures_util::TryStreamExt;
use tokio::sync::Notify;
use uuid::Uuid;

use db::{Db, replication::BlobRef};
use files::{BlobStore, BodyError};

use crate::{ClusterError, client::PeerClient};

pub(crate) const FETCHERS: usize = 4;
const IDLE: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(10);
/// How often the count of blobs still to copy is written down while copying.
const REPORT: Duration = Duration::from_secs(5);

/// The blobs still to fetch, each once.
#[derive(Clone, Debug, Default)]
pub(crate) struct BlobQueue {
    inner: Arc<Mutex<Queued>>,
    added: Arc<Notify>,
}

#[derive(Debug, Default)]
struct Queued {
    order: VecDeque<BlobRef>,
    ids: HashSet<Uuid>,
    in_flight: usize,
    /// Blobs of a batch being applied, counted as pending before its rows commit: whoever
    /// sees the batch applied also sees its blobs pending.
    reserved: usize,
}

impl BlobQueue {
    pub(crate) fn push(&self, blobs: impl IntoIterator<Item = BlobRef>) {
        let mut queued = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        for blob in blobs {
            if queued.ids.insert(blob.blob_id) {
                queued.order.push_back(blob);
            }
        }
        drop(queued);
        self.added.notify_waiters();
    }

    /// Counts `count` blobs as pending before they are pushed with `push_reserved`.
    pub(crate) fn reserve(&self, count: usize) {
        let mut queued = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        queued.reserved += count;
    }

    /// Gives back a reservation without pushing, when the batch did not apply.
    pub(crate) fn unreserve(&self, count: usize) {
        let mut queued = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        queued.reserved = queued.reserved.saturating_sub(count);
    }

    pub(crate) fn push_reserved(&self, blobs: Vec<BlobRef>) {
        let count = blobs.len();
        self.push(blobs);
        self.unreserve(count);
    }

    fn take(&self) -> Option<BlobRef> {
        let mut queued = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let blob = queued.order.pop_front()?;
        queued.in_flight += 1;
        Some(blob)
    }

    fn done(&self, blob: BlobRef, again: bool) {
        let mut queued = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        queued.in_flight = queued.in_flight.saturating_sub(1);
        if again {
            queued.order.push_back(blob);
        } else {
            queued.ids.remove(&blob.blob_id);
        }
    }

    /// Blobs waiting or being fetched.
    pub(crate) fn pending(&self) -> i64 {
        let queued = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        i64::try_from(queued.order.len() + queued.in_flight + queued.reserved).unwrap_or(i64::MAX)
    }

    pub(crate) fn clear(&self) {
        let mut queued = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        queued.order.clear();
        queued.ids.clear();
    }
}

/// The blobs that are not on this instance's disk.
pub(crate) async fn missing(
    store: &BlobStore,
    blobs: impl IntoIterator<Item = BlobRef>,
) -> Result<Vec<BlobRef>, ClusterError> {
    let mut missing = Vec::new();
    for blob in blobs {
        if !store.has_blob(blob.owner, blob.blob_id).await? {
            missing.push(blob);
        }
    }
    Ok(missing)
}

/// Queues every blob a row points at that is not on this instance's disk.
pub(crate) async fn queue_missing(
    store: &BlobStore,
    queue: &BlobQueue,
    blobs: impl IntoIterator<Item = BlobRef>,
) -> Result<usize, ClusterError> {
    let missing = missing(store, blobs).await?;
    let count = missing.len();
    queue.push(missing);
    Ok(count)
}

/// Removes the content of blobs no row points at any more.
pub(crate) async fn release(
    db: &Db,
    store: &BlobStore,
    blobs: &[BlobRef],
) -> Result<(), ClusterError> {
    let ids = blobs.iter().map(|blob| blob.blob_id).collect::<Vec<_>>();
    let unreferenced = db.unreferenced_blobs(&ids).await?;
    for blob in blobs {
        if unreferenced.contains(&blob.blob_id) {
            store.remove(blob.owner, blob.blob_id).await?;
        }
    }
    Ok(())
}

/// Takes blobs off the queue and copies them from the primary, until the process ends.
pub(crate) async fn fetch(db: Db, store: BlobStore, queue: BlobQueue) {
    let mut reported = Instant::now();
    loop {
        let Some(blob) = queue.take() else {
            let _ = tokio::time::timeout(IDLE, queue.added.notified()).await;
            continue;
        };
        if let Err(err) = fetch_one(&db, &store, blob).await {
            tracing::warn!(blob_id = %blob.blob_id, error = %err, "copying a blob failed");
            queue.done(blob, true);
            tokio::time::sleep(RETRY).await;
        } else {
            queue.done(blob, false);
        }
        let pending = queue.pending();
        if pending == 0 || reported.elapsed() >= REPORT {
            report_pending(&db, pending).await;
            reported = Instant::now();
        }
    }
}

async fn report_pending(db: &Db, pending: i64) {
    if let Err(err) = db.set_pending_blobs(pending).await {
        tracing::warn!(error = %err, "recording the blobs still to copy failed");
    }
}

async fn fetch_one(db: &Db, store: &BlobStore, blob: BlobRef) -> Result<(), ClusterError> {
    let Some(content) = db.blob_content(blob.blob_id).await? else {
        return Ok(());
    };
    if store.has_blob(content.owner_id, blob.blob_id).await? {
        return Ok(());
    }
    let state = db.cluster_state().await?;
    let (Some(url), Some(token)) = (
        state
            .as_ref()
            .and_then(|state| state.primary_url.as_deref()),
        state.as_ref().and_then(|state| state.token.as_deref()),
    ) else {
        return Ok(());
    };
    let client = PeerClient::new(url, token)?;
    let body = client
        .blob(blob.blob_id)
        .await?
        .ok_or(ClusterError::BlobMissing(blob.blob_id))?
        .map_err(|_| BodyError::Interrupted);
    let size = u64::try_from(content.size).unwrap_or(0);
    let received = store
        .receive(content.owner_id, blob.blob_id, body, size, &content.sha256)
        .await?;
    if received {
        Ok(())
    } else {
        Err(ClusterError::BlobMismatch(blob.blob_id))
    }
}
