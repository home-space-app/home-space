//! Moving the primary role: a planned switchover, run on the secondary that takes over, and the
//! rejoin of an old primary that kept writing after it was replaced.

use std::time::{Duration, Instant};

use db::{
    Db,
    replication::{ClusterState, Role},
};
use files::BlobStore;

use crate::{
    ClusterError,
    client::PeerClient,
    recover::{RecoveryReport, recover_files},
    wire::Status,
};

const POLL: Duration = Duration::from_millis(200);

fn invalid(message: &str) -> ClusterError {
    ClusterError::Invalid(message.to_owned())
}

/// Makes this secondary the primary without losing a write: the primary stops taking writes,
/// this instance applies the rest of its log and copies the content, then promotes itself. The
/// old primary notices the new epoch and follows. If this instance does not catch up within
/// `timeout`, the primary takes writes again and nothing changes.
pub async fn switchover(db: &Db, timeout: Duration) -> Result<ClusterState, ClusterError> {
    let state = db
        .cluster_state()
        .await?
        .ok_or_else(|| invalid("this instance is standalone"))?;
    if state.role != Role::Secondary {
        return Err(invalid(
            "run the switchover on the secondary that is to become the primary",
        ));
    }
    if state.applied_seq.is_none() {
        return Err(invalid(
            "this secondary is still loading its first snapshot",
        ));
    }
    let (Some(url), Some(token)) = (&state.primary_url, &state.token) else {
        return Err(invalid("this secondary has no primary"));
    };
    let primary = PeerClient::new(url, token)?.at_epoch(state.epoch);
    let handover = primary.handover().await?;
    tracing::info!(head = handover.head, "the primary stopped taking writes");
    if let Err(err) = catch_up(db, handover.head, timeout).await {
        if let Err(err) = primary.resume().await {
            tracing::error!(error = %err, "the primary could not be told to take writes again");
        }
        return Err(err);
    }
    Ok(db.promote().await?)
}

/// Waits until this secondary applied `head` and copied every blob.
async fn catch_up(db: &Db, head: i64, timeout: Duration) -> Result<(), ClusterError> {
    let deadline = Instant::now() + timeout;
    loop {
        let now = db
            .cluster_state()
            .await?
            .ok_or_else(|| invalid("this instance left the cluster"))?;
        if now.applied_seq >= Some(head) && now.pending_blobs == 0 {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(ClusterError::Invalid(format!(
                "this secondary did not catch up within {} s (applied {:?} of {head}, {} blobs \
                 to copy); the primary takes writes again. Is this server running?",
                timeout.as_secs(),
                now.applied_seq,
                now.pending_blobs
            )));
        }
        tokio::time::sleep(POLL).await;
    }
}

/// What a rejoin did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejoined {
    pub primary: String,
    pub url: String,
    pub recovered: RecoveryReport,
}

/// Makes this instance a secondary of the current primary again, from a fresh snapshot. An old
/// primary first sends the files it wrote after it was replaced into their owners' Lost & Found
/// on the primary, in `folder`.
pub async fn rejoin(
    db: &Db,
    store: &BlobStore,
    primary_url: Option<&str>,
    token: Option<&str>,
    folder: &str,
) -> Result<Rejoined, ClusterError> {
    let state = db
        .cluster_state()
        .await?
        .ok_or_else(|| invalid("this instance is standalone; use `cluster join`"))?;
    let token = token.or(state.token.as_deref()).ok_or_else(|| {
        invalid("this instance has no token: pass the one `cluster add-secondary` printed")
    })?;
    let (leader, url) = match primary_url {
        Some(url) => (PeerClient::new(url, token)?.status().await?, url.to_owned()),
        None => find_primary(db, &state, token).await?,
    };
    if !leader.is_primary() || leader.fenced {
        return Err(ClusterError::Invalid(format!(
            "{} is not taking writes: rejoin the instance that is",
            leader.name
        )));
    }
    if state.writes() && leader.epoch <= state.epoch {
        return Err(invalid(
            "this instance is the primary and nothing newer replaced it",
        ));
    }
    let client = PeerClient::new(&url, token)?;
    let recovered = match (state.role, leader.first_seq_after(state.epoch)) {
        (Role::Primary, Some(next)) => recover_files(db, store, &client, next, folder).await?,
        _ => RecoveryReport::default(),
    };
    db.become_secondary(&url, token, None, leader.epoch).await?;
    Ok(Rejoined {
        primary: leader.name,
        url,
        recovered,
    })
}

/// The primary at the newest epoch among the members this instance knows.
async fn find_primary(
    db: &Db,
    state: &ClusterState,
    token: &str,
) -> Result<(Status, String), ClusterError> {
    let mut best: Option<(Status, String)> = None;
    for member in db.members().await? {
        let Some(url) = member.url else {
            continue;
        };
        if Some(member.id) == state.member_id || Some(&url) == state.url.as_ref() {
            continue;
        }
        let Ok(status) = PeerClient::new(&url, token)?.status().await else {
            continue;
        };
        let better = status.is_primary()
            && !status.fenced
            && best
                .as_ref()
                .is_none_or(|(current, _)| status.epoch > current.epoch);
        if better {
            best = Some((status, url));
        }
    }
    best.ok_or_else(|| invalid("no other instance answers as primary; pass its URL with --primary"))
}
