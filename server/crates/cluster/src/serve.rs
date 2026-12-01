//! What the other instances ask for under `/internal/cluster`: a secondary its primary for the
//! log, a snapshot and blobs; any instance any other for its status; a new primary its
//! predecessor to hand over; an old primary the new one to take its unreplicated files.

use std::time::{Duration, Instant};

use axum::{
    Json, Router,
    body::Body,
    extract::{FromRequestParts, Path, Query, State},
    http::{HeaderMap, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use bytes::Bytes;
use futures_util::TryStreamExt;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use db::{
    Db, DbError, NodeId, NodeKind, Tenant, UserId,
    replication::{ClusterState, Member, Role, SnapshotPart},
};
use files::{Actor, BodyError, FileServices, FilesError, NewFile};

use crate::{
    ClusterRole, VERSION,
    settings::{SharedConfig, SharedSettings},
    token::token_hash,
    wire::{
        self, EpochStart, Handover, Hello, HelloQuery, LogBatch, LogQuery, MAX_WAIT_SECS,
        RecoveredQuery, Status,
    },
};

const BATCH_ENTRIES: i64 = 500;
const POLL: Duration = Duration::from_millis(200);
const SNAPSHOT_BUFFER: usize = 256;

#[derive(Clone, Debug)]
pub struct ClusterServer {
    pub db: Db,
    pub files: FileServices,
    pub role: ClusterRole,
    /// The configuration a secondary must share, sent when it signs in.
    pub settings: SharedSettings,
}

pub fn routes(server: ClusterServer) -> Router {
    Router::new()
        .route(wire::HELLO, get(hello))
        .route(wire::LOG, get(log))
        .route(wire::SNAPSHOT, get(snapshot))
        .route(&format!("{}/{{blob_id}}", wire::BLOBS), get(blob))
        .route(wire::STATUS, get(status))
        .route(wire::HANDOVER, post(handover))
        .route(wire::RESUME, post(resume))
        .route(wire::RECOVERED, post(recovered))
        .with_state(server)
}

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("this instance is not a primary")]
    NotPrimary,
    #[error("this instance is not taking writes")]
    Fenced,
    #[error("the cluster token is missing or unknown")]
    Unauthorized,
    #[error("this instance runs version {VERSION}, the other {0}: upgrade both to the same")]
    VersionMismatch(String),
    #[error("the secondary is further than the primary's log: it has to rejoin")]
    Ahead,
    #[error("the log the secondary needs was pruned: it loads a new snapshot")]
    Stale,
    #[error("not found")]
    NotFound,
    #[error("{0}")]
    Refused(FilesError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("storage error: {0}")]
    Files(#[from] FilesError),
    #[error("storage error: {0}")]
    Io(#[from] std::io::Error),
}

impl IntoResponse for ServeError {
    fn into_response(self) -> Response {
        let status = match &self {
            Self::NotPrimary | Self::Fenced => StatusCode::SERVICE_UNAVAILABLE,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::VersionMismatch(_) | Self::Ahead => StatusCode::CONFLICT,
            Self::Stale => StatusCode::GONE,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Refused(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Db(_) | Self::Files(_) | Self::Io(_) => {
                tracing::error!(error = %self, "answering another instance failed");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        (status, self.to_string()).into_response()
    }
}

/// A request from a member of the cluster running this version.
struct Peer(Member, ClusterState);

impl FromRequestParts<ClusterServer> for Peer {
    type Rejection = ServeError;

    async fn from_request_parts(
        parts: &mut Parts,
        server: &ClusterServer,
    ) -> Result<Self, ServeError> {
        let token = bearer(&parts.headers).ok_or(ServeError::Unauthorized)?;
        let member = server
            .db
            .member_by_token(&token_hash(token))
            .await?
            .ok_or(ServeError::Unauthorized)?;
        let version = header_str(&parts.headers, wire::VERSION_HEADER).unwrap_or_default();
        if version != VERSION {
            return Err(ServeError::VersionMismatch(version.to_owned()));
        }
        // The database, not the cached role: `homespace-ctl` may have changed it a moment ago.
        let state = server
            .db
            .cluster_state()
            .await?
            .ok_or(ServeError::NotPrimary)?;
        let theirs = header_str(&parts.headers, wire::EPOCH_HEADER)
            .and_then(|epoch| epoch.parse::<i64>().ok());
        if let Some(theirs) = theirs
            && theirs > state.epoch
            && state.writes()
        {
            server.db.fence().await?;
            tracing::error!(
                theirs,
                ours = state.epoch,
                member = %member.name,
                "another instance knows a newer epoch: this one stopped taking writes"
            );
            return Err(ServeError::Fenced);
        }
        Ok(Self(member, state))
    }
}

/// A request from a member to this instance while it is primary, fenced or not: a fenced
/// primary still hands out what it wrote.
struct Secondary(Member, ClusterState);

impl FromRequestParts<ClusterServer> for Secondary {
    type Rejection = ServeError;

    async fn from_request_parts(
        parts: &mut Parts,
        server: &ClusterServer,
    ) -> Result<Self, ServeError> {
        let Peer(member, state) = Peer::from_request_parts(parts, server).await?;
        if state.role != Role::Primary {
            return Err(ServeError::NotPrimary);
        }
        Ok(Self(member, state))
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    header_str(headers, header::AUTHORIZATION.as_str())?.strip_prefix("Bearer ")
}

async fn hello(
    State(server): State<ClusterServer>,
    Secondary(member, state): Secondary,
    Query(query): Query<HelloQuery>,
) -> Result<Json<Hello>, ServeError> {
    let head = server.db.log_position().await?.map_or(0, |head| head.seq);
    server
        .db
        .touch_member(member.id, None, None, VERSION)
        .await?;
    if let Some(url) = &query.url
        && state.writes()
    {
        server.db.set_member_url(member.id, url).await?;
    }
    Ok(Json(Hello {
        version: VERSION.to_owned(),
        name: state.name,
        instance_id: state.instance_id,
        epoch: state.epoch,
        head,
        peer: member.name,
        member_id: member.id,
        config: shared_config(&server).await?,
    }))
}

/// This instance's shared configuration, for its active tenants.
async fn shared_config(server: &ClusterServer) -> Result<SharedConfig, ServeError> {
    let tenants = server
        .db
        .list_tenants()
        .await?
        .into_iter()
        .filter(Tenant::is_active)
        .map(|tenant| tenant.id)
        .collect();
    Ok(server.settings.shared(tenants).await)
}

async fn log(
    State(server): State<ClusterServer>,
    Secondary(member, _): Secondary,
    Query(query): Query<LogQuery>,
) -> Result<Json<LogBatch>, ServeError> {
    server
        .db
        .touch_member(member.id, Some(query.after), query.pending_blobs, VERSION)
        .await?;
    let head = server
        .db
        .log_position()
        .await?
        .ok_or(ServeError::NotPrimary)?;
    if query.after > head.seq {
        return Err(ServeError::Ahead);
    }
    let stale = match server.db.oldest_log_seq().await? {
        Some(oldest) => query.after + 1 < oldest,
        None => query.after < head.seq,
    };
    if stale {
        return Err(ServeError::Stale);
    }
    let deadline = Instant::now() + Duration::from_secs(query.wait.min(MAX_WAIT_SECS));
    loop {
        let entries = server.db.log_entries(query.after, BATCH_ENTRIES).await?;
        if !entries.is_empty() || Instant::now() >= deadline {
            let head = server.db.log_position().await?.unwrap_or(head);
            return Ok(Json(LogBatch {
                entries,
                head: head.seq,
                epoch: head.epoch,
            }));
        }
        tokio::time::sleep(POLL).await;
    }
}

async fn snapshot(
    State(server): State<ClusterServer>,
    Secondary(member, _): Secondary,
) -> Result<Response, ServeError> {
    tracing::info!(secondary = %member.name, "sending a snapshot");
    let (lines, received) = mpsc::channel::<Result<Bytes, std::io::Error>>(SNAPSHOT_BUFFER);
    let db = server.db.clone();
    tokio::spawn(async move {
        let failed = lines.clone();
        let read = db
            .read_snapshot(|part| {
                let lines = lines.clone();
                async move { lines.send(Ok(snapshot_line(part))).await.is_ok() }
            })
            .await;
        if let Err(err) = read {
            tracing::error!(error = %err, "reading the snapshot failed");
            let _ = failed
                .send(Err(std::io::Error::other(err.to_string())))
                .await;
        }
    });
    let body = futures_util::stream::unfold(received, |mut received| async move {
        received.recv().await.map(|line| (line, received))
    });
    Ok((
        [(header::CONTENT_TYPE, "application/x-ndjson")],
        Body::from_stream(body),
    )
        .into_response())
}

/// One JSON line; the row is already JSON, so it is put in as it is rather than parsed again.
fn snapshot_line(part: SnapshotPart) -> Bytes {
    let line = match part {
        SnapshotPart::Start(position) => format!(
            "{{\"start\":{{\"seq\":{},\"epoch\":{}}}}}\n",
            position.seq, position.epoch
        ),
        SnapshotPart::Row { table, row } => format!(
            "{{\"row\":{{\"table\":{},\"row\":{row}}}}}\n",
            serde_json::Value::String(table)
        ),
    };
    Bytes::from(line)
}

async fn blob(
    State(server): State<ClusterServer>,
    Secondary(..): Secondary,
    Path(blob_id): Path<Uuid>,
) -> Result<Response, ServeError> {
    let content = server
        .db
        .blob_content(blob_id)
        .await?
        .ok_or(ServeError::NotFound)?;
    let file = match server
        .files
        .store()
        .open_blob(content.owner_id, blob_id)
        .await
    {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ServeError::NotFound);
        }
        Err(err) => return Err(err.into()),
    };
    Ok((
        [(header::CONTENT_LENGTH, content.size.to_string())],
        Body::from_stream(ReaderStream::new(file)),
    )
        .into_response())
}

async fn status(
    State(server): State<ClusterServer>,
    Peer(_, state): Peer,
) -> Result<Json<Status>, ServeError> {
    let head = match state.role {
        Role::Primary => server.db.log_position().await?.map(|head| head.seq),
        Role::Secondary => state.applied_seq,
    };
    let epochs = server
        .db
        .epochs()
        .await?
        .into_iter()
        .map(|epoch| EpochStart {
            epoch: epoch.epoch,
            first_seq: epoch.first_seq,
        })
        .collect();
    Ok(Json(Status {
        member_id: state.member_id,
        name: state.name,
        role: state.role.as_str().to_owned(),
        fenced: state.fenced,
        epoch: state.epoch,
        head,
        url: state.url,
        primary_url: state.primary_url,
        epochs,
    }))
}

/// Stops taking writes so the asking secondary can take over; answers with the last seq once
/// every commit under way is in the log.
async fn handover(
    State(server): State<ClusterServer>,
    Secondary(member, state): Secondary,
) -> Result<Json<Handover>, ServeError> {
    let head = server.db.fence().await?;
    tracing::warn!(to = %member.name, head, "handing over: this primary takes no more writes");
    Ok(Json(Handover {
        head,
        epoch: state.epoch,
    }))
}

async fn resume(
    State(server): State<ClusterServer>,
    Secondary(member, state): Secondary,
) -> Result<StatusCode, ServeError> {
    let newer = server
        .db
        .epochs()
        .await?
        .iter()
        .any(|epoch| epoch.epoch > state.epoch);
    if newer {
        return Err(ServeError::Fenced);
    }
    server.db.unfence().await?;
    tracing::warn!(by = %member.name, "the handover was called off: taking writes again");
    Ok(StatusCode::NO_CONTENT)
}

/// Takes a file an old primary wrote after it was replaced, into its owner's Lost & Found.
async fn recovered(
    State(server): State<ClusterServer>,
    Secondary(member, state): Secondary,
    Query(query): Query<RecoveredQuery>,
    body: Body,
) -> Result<StatusCode, ServeError> {
    if !state.writes() {
        return Err(ServeError::Fenced);
    }
    let owner = UserId(query.owner);
    let mut parts = query.path.split('/').collect::<Vec<_>>();
    let name = parts
        .pop()
        .filter(|name| !name.is_empty())
        .ok_or(ServeError::NotFound)?;
    let folders = match server.db.special_folders(owner).await {
        Ok(folders) => folders,
        Err(DbError::NotFound) => return Err(ServeError::NotFound),
        Err(err) => return Err(err.into()),
    };
    let mut parent = folders.lost_and_found_id;
    for folder in parts {
        parent = folder_in(&server.files, owner, parent, folder).await?;
    }
    let modified_at = query
        .modified_at
        .and_then(|at| OffsetDateTime::from_unix_timestamp(at).ok());
    let body = body.into_data_stream().map_err(|_| BodyError::Interrupted);
    let file = NewFile {
        parent: Some(parent),
        name,
        content_type: None,
        modified_at,
    };
    match server
        .files
        .nodes
        .upload(Actor::user(owner), file, body)
        .await
    {
        Ok(_) => {}
        Err(
            err @ (FilesError::QuotaExceeded { .. }
            | FilesError::TooLarge { .. }
            | FilesError::Conflict
            | FilesError::InvalidName),
        ) => return Err(ServeError::Refused(err)),
        Err(err) => return Err(err.into()),
    }
    tracing::info!(from = %member.name, %owner, path = %query.path, "took a recovered file");
    Ok(StatusCode::NO_CONTENT)
}

/// The folder `name` in `parent`, made if it is not there.
async fn folder_in(
    files: &FileServices,
    owner: UserId,
    parent: NodeId,
    name: &str,
) -> Result<NodeId, ServeError> {
    let existing = files.nodes.list(owner, Some(parent)).await?;
    if let Some(folder) = existing
        .iter()
        .find(|node| node.kind == NodeKind::Folder && node.name == name)
    {
        return Ok(folder.id);
    }
    match files
        .nodes
        .create_folder(Actor::user(owner), Some(parent), name)
        .await
    {
        Ok(folder) => Ok(folder.id),
        Err(err @ (FilesError::Conflict | FilesError::InvalidName)) => {
            Err(ServeError::Refused(err))
        }
        Err(err) => Err(err.into()),
    }
}
