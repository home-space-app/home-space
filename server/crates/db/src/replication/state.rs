//! This instance's role in the cluster, and on a primary the secondaries it serves.

use sqlx::AssertSqlSafe;
use time::OffsetDateTime;
use uuid::Uuid;

use super::capture;
use crate::{Db, DbError, params::DbTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Primary,
    Secondary,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClusterState {
    pub instance_id: Uuid,
    pub name: String,
    pub role: Role,
    pub epoch: i64,
    pub primary_url: Option<String>,
    pub token: Option<String>,
    /// The last seq a secondary applied; `None` until its first snapshot is loaded.
    pub applied_seq: Option<i64>,
    pub pending_blobs: i64,
    pub last_contact: Option<OffsetDateTime>,
    pub last_error: Option<String>,
}

#[derive(sqlx::FromRow)]
struct StateRow {
    instance_id: Uuid,
    name: String,
    role: String,
    epoch: i64,
    primary_url: Option<String>,
    token: Option<String>,
    applied_seq: Option<i64>,
    pending_blobs: i64,
    last_contact: Option<OffsetDateTime>,
    last_error: Option<String>,
}

impl TryFrom<StateRow> for ClusterState {
    type Error = DbError;

    fn try_from(row: StateRow) -> Result<Self, DbError> {
        Ok(Self {
            instance_id: row.instance_id,
            name: row.name,
            role: match row.role.as_str() {
                "primary" => Role::Primary,
                "secondary" => Role::Secondary,
                _ => return Err(DbError::Invalid),
            },
            epoch: row.epoch,
            primary_url: row.primary_url,
            token: row.token,
            applied_seq: row.applied_seq,
            pending_blobs: row.pending_blobs,
            last_contact: row.last_contact,
            last_error: row.last_error,
        })
    }
}

/// A secondary registered on a primary.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct Peer {
    pub id: Uuid,
    pub name: String,
    pub created_at: OffsetDateTime,
    pub last_seen_at: Option<OffsetDateTime>,
    pub applied_seq: Option<i64>,
    pub pending_blobs: Option<i64>,
    pub version: Option<String>,
}

const STATE_COLUMNS: &str = "instance_id, name, role, epoch, primary_url, token, applied_seq, \
                             pending_blobs, last_contact, last_error";
const PEER_COLUMNS: &str =
    "id, name, created_at, last_seen_at, applied_seq, pending_blobs, version";
const FIRST_EPOCH: i64 = 1;

impl Db {
    /// `None` on a standalone server.
    pub async fn cluster_state(&self) -> Result<Option<ClusterState>, DbError> {
        let row = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, StateRow>(AssertSqlSafe(format!(
                "SELECT {STATE_COLUMNS} FROM cluster_state WHERE id = 1"
            )))
            .fetch_optional(pool)
            .await
        })?;
        row.map(ClusterState::try_from).transpose()
    }

    /// Makes a standalone server the primary of a new cluster: from now on every change is
    /// captured in the replication log.
    pub async fn init_primary(&self, name: &str) -> Result<ClusterState, DbError> {
        let schema = self.replication_schema().await?;
        let mut tx = self.begin().await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO cluster_state (id, instance_id, name, role, epoch) \
             VALUES (1, $1, $2, 'primary', $3)"
        )
        .bind(Uuid::now_v7())
        .bind(name)
        .bind(FIRST_EPOCH)
        .execute(conn)
        .await
        .map(drop))?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO replication_position (id, seq, epoch, tx) VALUES (1, 0, $1, 0) \
             ON CONFLICT (id) DO UPDATE SET epoch = excluded.epoch"
        )
        .bind(FIRST_EPOCH)
        .execute(conn)
        .await
        .map(drop))?;
        capture::install(tx.conn(), &schema.0).await?;
        tx.commit().await?;
        self.cluster_state().await?.ok_or(DbError::NotFound)
    }

    /// Captures changes again with the triggers for the current schema; a primary does this at
    /// each start, after the migrations.
    pub async fn install_capture(&self) -> Result<(), DbError> {
        let schema = self.replication_schema().await?;
        let mut tx = self.begin().await?;
        capture::install(tx.conn(), &schema.0).await?;
        tx.commit().await
    }

    /// Makes a standalone server the secondary of `primary_url`. It copies the primary's data
    /// from its first snapshot on.
    pub async fn join_as_secondary(
        &self,
        name: &str,
        primary_url: &str,
        token: &str,
    ) -> Result<ClusterState, DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO cluster_state (id, instance_id, name, role, epoch, primary_url, token) \
             VALUES (1, $1, $2, 'secondary', $3, $4, $5)"
        )
        .bind(Uuid::now_v7())
        .bind(name)
        .bind(FIRST_EPOCH)
        .bind(primary_url)
        .bind(token)
        .execute(pool)
        .await
        .map(drop))?;
        self.cluster_state().await?.ok_or(DbError::NotFound)
    }

    /// Makes this instance standalone again: the capture triggers, the log and the peers go.
    /// The data stays.
    pub async fn leave_cluster(&self) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        capture::uninstall(tx.conn()).await?;
        for table in [
            "cluster_state",
            "cluster_peers",
            "replication_log",
            "replication_position",
        ] {
            on_backend!(tx.conn(), |conn| sqlx::query(AssertSqlSafe(format!(
                "DELETE FROM {table}"
            )))
            .execute(conn)
            .await
            .map(drop))?;
        }
        tx.commit().await
    }

    /// Forgets what a secondary applied, so it loads a new snapshot.
    pub async fn restart_from_snapshot(&self) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE cluster_state SET applied_seq = NULL WHERE id = 1"
        )
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn record_contact(&self, error: Option<&str>) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE cluster_state SET last_contact = CASE WHEN $1 IS NULL THEN $2 \
             ELSE last_contact END, last_error = $1 WHERE id = 1"
        )
        .bind(error)
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn set_pending_blobs(&self, pending: i64) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE cluster_state SET pending_blobs = $1 WHERE id = 1 AND pending_blobs <> $1"
        )
        .bind(pending)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn add_peer(&self, name: &str, token_hash: &[u8]) -> Result<Peer, DbError> {
        let peer = on_backend!(self.backend.writer(), |pool| {
            sqlx::query_as::<_, Peer>(AssertSqlSafe(format!(
                "INSERT INTO cluster_peers (id, name, token_hash, created_at) \
                 VALUES ($1, $2, $3, $4) RETURNING {PEER_COLUMNS}"
            )))
            .bind(Uuid::now_v7())
            .bind(name)
            .bind(token_hash)
            .bind(DbTime::now())
            .fetch_one(pool)
            .await
        })?;
        Ok(peer)
    }

    pub async fn remove_peer(&self, name: &str) -> Result<bool, DbError> {
        let removed = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM cluster_peers WHERE name = $1"
        )
        .bind(name)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(removed > 0)
    }

    pub async fn peers(&self) -> Result<Vec<Peer>, DbError> {
        let peers = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, Peer>(AssertSqlSafe(format!(
                "SELECT {PEER_COLUMNS} FROM cluster_peers ORDER BY name"
            )))
            .fetch_all(pool)
            .await
        })?;
        Ok(peers)
    }

    pub async fn peer_by_token(&self, token_hash: &[u8]) -> Result<Option<Peer>, DbError> {
        let peer = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, Peer>(AssertSqlSafe(format!(
                "SELECT {PEER_COLUMNS} FROM cluster_peers WHERE token_hash = $1"
            )))
            .bind(token_hash)
            .fetch_optional(pool)
            .await
        })?;
        Ok(peer)
    }

    /// Records that a secondary asked for more of the log, and how far it got.
    pub async fn touch_peer(
        &self,
        id: Uuid,
        applied_seq: Option<i64>,
        pending_blobs: Option<i64>,
        version: &str,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE cluster_peers SET last_seen_at = $2, \
             applied_seq = COALESCE($3, applied_seq), \
             pending_blobs = COALESCE($4, pending_blobs), version = $5 WHERE id = $1"
        )
        .bind(id)
        .bind(DbTime::now())
        .bind(applied_seq)
        .bind(pending_blobs)
        .bind(version)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }
}
