//! The primary's end: what a secondary asks for under `/internal/cluster`.

use std::time::{Duration, Instant};

use axum::{
    Json, Router,
    body::Body,
    extract::{FromRequestParts, Path, Query, State},
    http::{HeaderMap, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::get,
};
use bytes::Bytes;
use tokio::sync::mpsc;
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use db::{
    Db, DbError,
    replication::{Peer, Role, SnapshotPart},
};
use files::BlobStore;

use crate::{
    ClusterRole, VERSION,
    token::token_hash,
    wire::{self, Hello, LogBatch, LogQuery, MAX_WAIT_SECS},
};

const BATCH_ENTRIES: i64 = 500;
const POLL: Duration = Duration::from_millis(200);
const SNAPSHOT_BUFFER: usize = 256;

#[derive(Clone, Debug)]
pub struct ClusterServer {
    pub db: Db,
    pub store: BlobStore,
    pub role: ClusterRole,
}

pub fn routes(server: ClusterServer) -> Router {
    Router::new()
        .route(wire::HELLO, get(hello))
        .route(wire::LOG, get(log))
        .route(wire::SNAPSHOT, get(snapshot))
        .route(&format!("{}/{{blob_id}}", wire::BLOBS), get(blob))
        .with_state(server)
}

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("this instance is not a primary")]
    NotPrimary,
    #[error("the cluster token is missing or unknown")]
    Unauthorized,
    #[error("this primary runs version {VERSION}, the secondary {0}: upgrade both to the same")]
    VersionMismatch(String),
    #[error("the secondary is further than the primary's log: it has to rejoin")]
    Ahead,
    #[error("the log the secondary needs was pruned: it loads a new snapshot")]
    Stale,
    #[error("not found")]
    NotFound,
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("storage error: {0}")]
    Io(#[from] std::io::Error),
}

impl IntoResponse for ServeError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::NotPrimary => StatusCode::SERVICE_UNAVAILABLE,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::VersionMismatch(_) | Self::Ahead => StatusCode::CONFLICT,
            Self::Stale => StatusCode::GONE,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Db(_) | Self::Io(_) => {
                tracing::error!(error = %self, "serving a secondary failed");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        (status, self.to_string()).into_response()
    }
}

/// A request from a registered secondary running this version, to an instance that is primary.
struct Secondary(Peer);

impl FromRequestParts<ClusterServer> for Secondary {
    type Rejection = ServeError;

    async fn from_request_parts(
        parts: &mut Parts,
        server: &ClusterServer,
    ) -> Result<Self, ServeError> {
        let token = bearer(&parts.headers).ok_or(ServeError::Unauthorized)?;
        let peer = server
            .db
            .peer_by_token(&token_hash(token))
            .await?
            .ok_or(ServeError::Unauthorized)?;
        // The database, not the cached role: `cluster init` may have run a moment ago.
        let role = server.db.cluster_state().await?.map(|state| state.role);
        if role != Some(Role::Primary) {
            return Err(ServeError::NotPrimary);
        }
        let version = parts
            .headers
            .get(wire::VERSION_HEADER)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        if version != VERSION {
            return Err(ServeError::VersionMismatch(version.to_owned()));
        }
        Ok(Self(peer))
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

async fn hello(
    State(server): State<ClusterServer>,
    Secondary(peer): Secondary,
) -> Result<Json<Hello>, ServeError> {
    let state = server
        .db
        .cluster_state()
        .await?
        .ok_or(ServeError::NotPrimary)?;
    let head = server.db.log_position().await?.map_or(0, |head| head.seq);
    server.db.touch_peer(peer.id, None, None, VERSION).await?;
    Ok(Json(Hello {
        version: VERSION.to_owned(),
        name: state.name,
        instance_id: state.instance_id,
        epoch: state.epoch,
        head,
        peer: peer.name,
    }))
}

async fn log(
    State(server): State<ClusterServer>,
    Secondary(peer): Secondary,
    Query(query): Query<LogQuery>,
) -> Result<Json<LogBatch>, ServeError> {
    server
        .db
        .touch_peer(peer.id, Some(query.after), query.pending_blobs, VERSION)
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
            let head = server
                .db
                .log_position()
                .await?
                .map_or(head.seq, |head| head.seq);
            return Ok(Json(LogBatch { entries, head }));
        }
        tokio::time::sleep(POLL).await;
    }
}

async fn snapshot(
    State(server): State<ClusterServer>,
    Secondary(peer): Secondary,
) -> Result<Response, ServeError> {
    tracing::info!(secondary = %peer.name, "sending a snapshot");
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
    Secondary(_): Secondary,
    Path(blob_id): Path<Uuid>,
) -> Result<Response, ServeError> {
    let content = server
        .db
        .blob_content(blob_id)
        .await?
        .ok_or(ServeError::NotFound)?;
    let file = match server.store.open_blob(content.owner_id, blob_id).await {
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
