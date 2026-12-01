//! What a secondary does: load a snapshot once, then apply the primary's log as it grows.

use std::{collections::HashSet, pin::pin, time::Duration};

use futures_util::{Stream, StreamExt};

use db::{
    Db, TenantId,
    replication::{Applied, ClusterState, ReplicationSchema, Role, SnapshotLoad},
};
use files::BlobStore;

use crate::{
    ClusterError,
    blobs::{self, BlobQueue, FETCHERS},
    client::{LogReply, PeerClient},
    settings::{SharedConfig, SharedSettings, differences},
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
    settings: SharedSettings,
}

/// What the follower remembers between steps.
#[derive(Default)]
struct Session {
    schema: Option<ReplicationSchema>,
    /// Whether the blobs missing on disk were queued since this process started.
    scanned: bool,
    /// The primary this secondary last told where it is reached.
    announced: Option<String>,
}

impl Follower {
    /// Follows the primary whenever this instance is a secondary, until the process ends. It
    /// takes nothing from a primary whose `settings` differ from this instance's.
    pub fn spawn(db: Db, store: BlobStore, settings: SharedSettings) {
        let queue = BlobQueue::default();
        for _ in 0..FETCHERS {
            tokio::spawn(blobs::fetch(db.clone(), store.clone(), queue.clone()));
        }
        let follower = Self {
            db,
            store,
            queue,
            settings,
        };
        tokio::spawn(follower.run());
    }

    async fn run(self) {
        let mut session = Session::default();
        loop {
            let Some(state) = self.secondary_state().await else {
                session = Session::default();
                continue;
            };
            let step = self.step(&state, &mut session).await;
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

    async fn step(&self, state: &ClusterState, session: &mut Session) -> Result<(), ClusterError> {
        let (Some(url), Some(token)) = (&state.primary_url, &state.token) else {
            return Err(ClusterError::Invalid(
                "a secondary without a primary".to_owned(),
            ));
        };
        let client = PeerClient::new(url, token)?.at_epoch(state.epoch);
        if session.announced.as_deref() != Some(url.as_str()) {
            let hello = client.hello(state.url.as_deref()).await?;
            self.check_settings(&hello.config).await?;
            session.announced = Some(url.clone());
        }
        if session.schema.is_none() {
            session.schema = Some(self.db.replication_schema().await?);
        }
        let schema = session
            .schema
            .as_ref()
            .ok_or(ClusterError::Invalid(String::new()))?;
        match state.applied_seq {
            None => {
                self.load_snapshot(&client, schema).await?;
                session.scanned = true;
            }
            Some(applied) => {
                if !session.scanned {
                    self.queue_missing_blobs().await?;
                    session.scanned = true;
                }
                self.follow(&client, schema, state.epoch, applied).await?;
            }
        }
        Ok(())
    }

    /// Refuses a primary whose shared configuration differs from this instance's.
    async fn check_settings(&self, primary: &SharedConfig) -> Result<(), ClusterError> {
        let tenants = primary
            .tenants
            .iter()
            .map(|checks| TenantId(checks.tenant))
            .collect();
        let own = self.settings.shared(tenants).await;
        let found = differences(primary, &own);
        if found.is_empty() {
            return Ok(());
        }
        Err(ClusterError::Invalid(format!(
            "this instance's configuration differs from the primary's, so it takes nothing from \
             it: {}. Set the same values as on the primary and restart this server",
            found.join("; ")
        )))
    }

    async fn follow(
        &self,
        client: &PeerClient,
        schema: &ReplicationSchema,
        epoch: i64,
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
        if batch.epoch < epoch {
            return Err(ClusterError::OlderEpoch {
                url: client.url().to_owned(),
                epoch: batch.epoch,
                known: epoch,
            });
        }
        if batch.entries.is_empty() {
            return Ok(());
        }
        let blobs = Applied::of(&batch.entries)?;
        let missing = blobs::missing(&self.store, blobs.fetch).await?;
        let reserved = missing.len();
        self.queue.reserve(reserved);
        if let Err(err) = self.db.set_pending_blobs(self.queue.pending()).await {
            self.queue.unreserve(reserved);
            return Err(err.into());
        }
        if let Err(err) = self.db.apply_log(schema, &batch.entries).await {
            self.queue.unreserve(reserved);
            return Err(err.into());
        }
        self.queue.push_reserved(missing);
        blobs::release(&self.db, &self.store, &blobs.released).await?;
        Ok(())
    }

    async fn load_snapshot(
        &self,
        client: &PeerClient,
        schema: &ReplicationSchema,
    ) -> Result<(), ClusterError> {
        tracing::info!("loading a snapshot of the primary");
        let (seq, rows) = load(&self.db, client, schema).await?;
        tracing::info!(seq, rows, "loaded the primary's snapshot");
        self.remove_unreferenced_blobs().await?;
        self.queue_missing_blobs().await
    }

    /// Content no row points at after a snapshot: what an instance that rejoins had of its own,
    /// or what was deleted while a stale secondary was away.
    async fn remove_unreferenced_blobs(&self) -> Result<(), ClusterError> {
        let referenced = self
            .db
            .referenced_blobs()
            .await?
            .into_iter()
            .map(|blob| blob.blob_id)
            .collect::<HashSet<_>>();
        let mut removed = 0usize;
        for (owner, blob_id) in self.store.blob_ids().await? {
            if !referenced.contains(&blob_id) {
                self.store.remove(owner, blob_id).await?;
                removed += 1;
            }
        }
        if removed > 0 {
            tracing::info!(removed, "removed content the primary does not have");
        }
        Ok(())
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

/// Replaces every replicated row with the primary's snapshot; returns its seq and row count.
async fn load(
    db: &Db,
    client: &PeerClient,
    schema: &ReplicationSchema,
) -> Result<(i64, u64), ClusterError> {
    let mut lines = pin!(client.snapshot().await?);
    let (seq, epoch) = start_of(&mut lines).await?;
    let mut load = db.begin_snapshot_load(schema).await?;
    let rows = load_rows(&mut lines, &mut load).await?;
    load.finish(seq, epoch).await?;
    Ok((seq, rows))
}

/// The snapshot's position, its first line.
async fn start_of<S>(lines: &mut S) -> Result<(i64, i64), ClusterError>
where
    S: Stream<Item = Result<SnapshotLine, ClusterError>> + Unpin,
{
    match lines.next().await.transpose()? {
        Some(SnapshotLine::Start { seq, epoch }) => Ok((seq, epoch)),
        _ => Err(ClusterError::Invalid(
            "the snapshot does not start with its position".to_owned(),
        )),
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
