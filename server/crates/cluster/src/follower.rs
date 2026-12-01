//! What a secondary does: load a snapshot once, then apply the primary's log as it grows.

use std::{pin::pin, time::Duration};

use futures_util::{Stream, StreamExt};

use db::{
    Db,
    replication::{ClusterState, ReplicationSchema, Role, SnapshotLoad},
};
use files::BlobStore;

use crate::{
    ClusterError,
    blobs::{self, BlobQueue, FETCHERS},
    client::{LogReply, PrimaryClient},
    wire::{MAX_WAIT_SECS, SnapshotLine},
};

const IDLE: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(5);
/// How long a log request waits on the primary; under `MAX_WAIT_SECS`.
const WAIT_SECS: u64 = 25;
const _: () = assert!(WAIT_SECS <= MAX_WAIT_SECS);

pub struct Follower {
    db: Db,
    store: BlobStore,
    queue: BlobQueue,
}

impl Follower {
    /// Follows the primary whenever this instance is a secondary, until the process ends.
    pub fn spawn(db: Db, store: BlobStore) {
        let queue = BlobQueue::default();
        for _ in 0..FETCHERS {
            tokio::spawn(blobs::fetch(db.clone(), store.clone(), queue.clone()));
        }
        let follower = Self { db, store, queue };
        tokio::spawn(follower.run());
    }

    async fn run(self) {
        let mut schema = None;
        let mut scanned = false;
        loop {
            let Some(state) = self.secondary_state().await else {
                scanned = false;
                continue;
            };
            let step = self.step(&state, &mut schema, &mut scanned).await;
            self.record(step).await;
        }
    }

    /// This instance's state while it is a secondary. Otherwise waits a little and returns
    /// `None`.
    async fn secondary_state(&self) -> Option<ClusterState> {
        match self.db.cluster_state().await {
            Ok(Some(state)) if state.role == Role::Secondary => return Some(state),
            Ok(_) => {
                self.queue.clear();
                tokio::time::sleep(IDLE).await;
            }
            Err(err) => {
                tracing::warn!(error = %err, "reading the cluster state failed");
                tokio::time::sleep(RETRY).await;
            }
        }
        None
    }

    async fn record(&self, step: Result<(), ClusterError>) {
        let error = step.err().map(|err| err.to_string());
        if let Err(err) = self.db.record_contact(error.as_deref()).await {
            tracing::warn!(error = %err, "recording the primary's contact failed");
        }
        if let Some(error) = error {
            tracing::warn!(%error, "following the primary failed");
            tokio::time::sleep(RETRY).await;
        }
    }

    async fn step(
        &self,
        state: &ClusterState,
        schema: &mut Option<ReplicationSchema>,
        scanned: &mut bool,
    ) -> Result<(), ClusterError> {
        let (Some(url), Some(token)) = (&state.primary_url, &state.token) else {
            return Err(ClusterError::Invalid(
                "a secondary without a primary".to_owned(),
            ));
        };
        let client = PrimaryClient::new(url, token)?;
        if schema.is_none() {
            *schema = Some(self.db.replication_schema().await?);
        }
        let schema = schema
            .as_ref()
            .ok_or(ClusterError::Invalid(String::new()))?;
        match state.applied_seq {
            None => {
                self.load_snapshot(&client, schema).await?;
                *scanned = true;
            }
            Some(applied) => {
                if !*scanned {
                    self.queue_missing_blobs().await?;
                    *scanned = true;
                }
                self.follow(&client, schema, applied).await?;
            }
        }
        Ok(())
    }

    async fn follow(
        &self,
        client: &PrimaryClient,
        schema: &ReplicationSchema,
        applied: i64,
    ) -> Result<(), ClusterError> {
        let pending = self.queue.pending();
        self.db.set_pending_blobs(pending).await?;
        let batch = match client.log(applied, WAIT_SECS, pending).await? {
            LogReply::Batch(batch) => batch,
            LogReply::Stale => {
                tracing::warn!(applied, "the primary pruned the log this secondary needs");
                self.db.restart_from_snapshot().await?;
                return Ok(());
            }
        };
        if batch.entries.is_empty() {
            return Ok(());
        }
        let applied = self.db.apply_log(schema, &batch.entries).await?;
        blobs::queue_missing(&self.store, &self.queue, applied.fetch).await?;
        blobs::release(&self.db, &self.store, &applied.released).await?;
        Ok(())
    }

    async fn load_snapshot(
        &self,
        client: &PrimaryClient,
        schema: &ReplicationSchema,
    ) -> Result<(), ClusterError> {
        tracing::info!("loading a snapshot of the primary");
        let mut lines = pin!(client.snapshot().await?);
        let Some(SnapshotLine::Start { seq, epoch }) = lines.next().await.transpose()? else {
            return Err(ClusterError::Invalid(
                "the snapshot does not start with its position".to_owned(),
            ));
        };
        let mut load = self.db.begin_snapshot_load(schema).await?;
        let rows = load_rows(&mut lines, &mut load).await?;
        load.finish(seq, epoch).await?;
        tracing::info!(seq, rows, "loaded the primary's snapshot");
        self.queue_missing_blobs().await
    }

    async fn queue_missing_blobs(&self) -> Result<(), ClusterError> {
        let referenced = self.db.referenced_blobs().await?;
        let missing = blobs::queue_missing(&self.store, &self.queue, referenced).await?;
        if missing > 0 {
            tracing::info!(missing, "copying content from the primary");
        }
        Ok(())
    }
}

async fn load_rows<S>(lines: &mut S, load: &mut SnapshotLoad) -> Result<u64, ClusterError>
where
    S: Stream<Item = Result<SnapshotLine, ClusterError>> + Unpin,
{
    let mut rows = 0u64;
    while let Some(line) = lines.next().await {
        let SnapshotLine::Row { table, row } = line? else {
            return Err(ClusterError::Invalid("a second start".to_owned()));
        };
        load.row(&table, &row).await?;
        rows += 1;
    }
    Ok(rows)
}
