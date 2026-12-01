//! This instance's role in the cluster, and the moves between roles: init, join, promote, fence,
//! become a secondary, leave.

use sqlx::AssertSqlSafe;
use time::OffsetDateTime;
use uuid::Uuid;

use super::capture;
use crate::{
    Db, DbError,
    backend::{Conn, DbTx},
    params::DbTime,
};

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

    pub fn parse(role: &str) -> Option<Self> {
        match role {
            "primary" => Some(Self::Primary),
            "secondary" => Some(Self::Secondary),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClusterState {
    pub instance_id: Uuid,
    /// This instance's row in `cluster_members`; `None` for one set up before members existed.
    pub member_id: Option<Uuid>,
    pub name: String,
    pub role: Role,
    pub epoch: i64,
    /// Where the other instances reach this one.
    pub url: Option<String>,
    pub primary_url: Option<String>,
    /// This instance's own token: a secondary signs in to its primary with it, and every
    /// instance asks the others for their epoch with it.
    pub token: Option<String>,
    /// The last seq a secondary applied; `None` until its first snapshot is loaded.
    pub applied_seq: Option<i64>,
    pub pending_blobs: i64,
    pub last_contact: Option<OffsetDateTime>,
    pub last_error: Option<String>,
    /// A primary that commits no more changes: it is handing over, or saw a newer epoch.
    pub fenced: bool,
}

impl ClusterState {
    /// Whether this instance takes writes.
    pub fn writes(&self) -> bool {
        self.role == Role::Primary && !self.fenced
    }
}

#[derive(sqlx::FromRow)]
struct StateRow {
    instance_id: Uuid,
    member_id: Option<Uuid>,
    name: String,
    role: String,
    epoch: i64,
    url: Option<String>,
    primary_url: Option<String>,
    token: Option<String>,
    applied_seq: Option<i64>,
    pending_blobs: i64,
    last_contact: Option<OffsetDateTime>,
    last_error: Option<String>,
    fenced: i64,
}

impl TryFrom<StateRow> for ClusterState {
    type Error = DbError;

    fn try_from(row: StateRow) -> Result<Self, DbError> {
        Ok(Self {
            instance_id: row.instance_id,
            member_id: row.member_id,
            name: row.name,
            role: Role::parse(&row.role).ok_or(DbError::Invalid)?,
            epoch: row.epoch,
            url: row.url,
            primary_url: row.primary_url,
            token: row.token,
            applied_seq: row.applied_seq,
            pending_blobs: row.pending_blobs,
            last_contact: row.last_contact,
            last_error: row.last_error,
            fenced: row.fenced != 0,
        })
    }
}

/// How a new primary sets itself up.
#[derive(Clone, Copy, Debug)]
pub struct NewPrimary<'a> {
    pub name: &'a str,
    pub url: &'a str,
    pub token: &'a str,
    pub token_hash: &'a [u8],
}

/// How a new secondary finds its primary.
#[derive(Clone, Copy, Debug)]
pub struct NewSecondary<'a> {
    pub name: &'a str,
    pub url: &'a str,
    pub primary_url: &'a str,
    pub token: &'a str,
    /// Its row in `cluster_members`, as the primary registered it.
    pub member_id: Uuid,
}

const STATE: &str = "SELECT s.instance_id, s.member_id, s.name, s.role, s.epoch, s.url, \
                     s.primary_url, s.token, s.applied_seq, s.pending_blobs, s.last_contact, \
                     s.last_error, CAST(CASE WHEN p.fenced THEN 1 ELSE 0 END AS BIGINT) AS fenced \
                     FROM cluster_state s LEFT JOIN replication_position p ON p.id = 1 \
                     WHERE s.id = 1";
const FIRST_EPOCH: i64 = 1;
/// Tables only this instance's place in a cluster needs; emptied when it leaves.
const CLUSTER_TABLES: [&str; 6] = [
    "cluster_state",
    "cluster_progress",
    "cluster_members",
    "cluster_epochs",
    "replication_log",
    "replication_position",
];

impl Db {
    /// `None` on a standalone server.
    pub async fn cluster_state(&self) -> Result<Option<ClusterState>, DbError> {
        let row = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, StateRow>(STATE)
                .fetch_optional(pool)
                .await
        })?;
        row.map(ClusterState::try_from).transpose()
    }

    /// Makes a standalone server the primary of a new cluster: from now on every change is
    /// captured in the replication log. The primary is a member too, with its own token, so it
    /// can sign in to whichever instance is primary later.
    pub async fn init_primary(&self, primary: NewPrimary<'_>) -> Result<ClusterState, DbError> {
        let schema = self.replication_schema().await?;
        let member_id = Uuid::now_v7();
        let mut tx = self.begin().await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO cluster_state (id, instance_id, member_id, name, role, epoch, url, token) \
             VALUES (1, $1, $2, $3, 'primary', $4, $5, $6)"
        )
        .bind(Uuid::now_v7())
        .bind(member_id)
        .bind(primary.name)
        .bind(FIRST_EPOCH)
        .bind(primary.url)
        .bind(primary.token)
        .execute(conn)
        .await
        .map(drop))?;
        set_position(&mut tx, 0, FIRST_EPOCH).await?;
        capture::install(tx.conn(), &schema.0).await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO cluster_members (id, name, token_hash, url, created_at) \
             VALUES ($1, $2, $3, $4, $5)"
        )
        .bind(member_id)
        .bind(primary.name)
        .bind(primary.token_hash)
        .bind(primary.url)
        .bind(DbTime::now())
        .execute(conn)
        .await
        .map(drop))?;
        record_epoch(&mut tx, FIRST_EPOCH, member_id, 1).await?;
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

    /// Makes a standalone server a secondary. It copies the primary's data from its first
    /// snapshot on.
    pub async fn join_as_secondary(
        &self,
        secondary: NewSecondary<'_>,
    ) -> Result<ClusterState, DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO cluster_state \
             (id, instance_id, member_id, name, role, epoch, url, primary_url, token) \
             VALUES (1, $1, $2, $3, 'secondary', $4, $5, $6, $7)"
        )
        .bind(Uuid::now_v7())
        .bind(secondary.member_id)
        .bind(secondary.name)
        .bind(FIRST_EPOCH)
        .bind(secondary.url)
        .bind(secondary.primary_url)
        .bind(secondary.token)
        .execute(pool)
        .await
        .map(drop))?;
        self.cluster_state().await?.ok_or(DbError::NotFound)
    }

    /// Makes this instance standalone again: the capture triggers, the log and what it knew of
    /// the cluster go. The data stays.
    pub async fn leave_cluster(&self) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        capture::uninstall(tx.conn()).await?;
        for table in CLUSTER_TABLES {
            execute(tx.conn(), &format!("DELETE FROM {table}")).await?;
        }
        tx.commit().await
    }

    /// Stops this primary from committing any more changes, and returns the last seq it wrote.
    /// On Postgres this waits for the commits already under way, which hold the position row.
    pub async fn fence(&self) -> Result<i64, DbError> {
        let seq = on_backend!(self.backend.writer(), |pool| {
            sqlx::query_scalar::<_, i64>(
                "UPDATE replication_position SET fenced = $1 WHERE id = 1 RETURNING seq",
            )
            .bind(true)
            .fetch_optional(pool)
            .await
        })?;
        seq.ok_or(DbError::NotFound)
    }

    /// Takes writes again after a switchover that did not finish.
    pub async fn unfence(&self) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE replication_position SET fenced = $1 WHERE id = 1"
        )
        .bind(false)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    /// Makes this secondary the primary of a new epoch, which begins right after the last seq
    /// it applied. Whatever its old primary wrote after that is not part of the cluster any
    /// more.
    pub async fn promote(&self) -> Result<ClusterState, DbError> {
        let schema = self.replication_schema().await?;
        let state = self.cluster_state().await?.ok_or(DbError::NotFound)?;
        let (Role::Secondary, Some(applied)) = (state.role, state.applied_seq) else {
            return Err(DbError::Invalid);
        };
        let member_id = state.member_id.unwrap_or(state.instance_id);
        let mut tx = self.begin().await?;
        let newest = on_backend!(tx.conn(), |conn| {
            sqlx::query_scalar::<_, Option<i64>>("SELECT max(epoch) FROM cluster_epochs")
                .fetch_one(conn)
                .await
        })?;
        let epoch = newest.unwrap_or(0).max(state.epoch) + 1;
        set_position(&mut tx, applied, epoch).await?;
        for table in ["replication_log", "cluster_progress"] {
            execute(tx.conn(), &format!("DELETE FROM {table}")).await?;
        }
        capture::install(tx.conn(), &schema.0).await?;
        record_epoch(&mut tx, epoch, member_id, applied + 1).await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE cluster_state SET role = 'primary', epoch = $1, primary_url = NULL, \
             applied_seq = NULL, pending_blobs = 0, last_error = NULL WHERE id = 1"
        )
        .bind(epoch)
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        self.cluster_state().await?.ok_or(DbError::NotFound)
    }

    /// Makes this instance a secondary of `primary_url`: a primary that handed over or was
    /// replaced, or a secondary whose primary changed. With `applied`, it follows from there,
    /// since its data matches the new primary's up to that seq; without, it loads a snapshot.
    pub async fn become_secondary(
        &self,
        primary_url: &str,
        token: &str,
        applied: Option<i64>,
        epoch: i64,
    ) -> Result<ClusterState, DbError> {
        let mut tx = self.begin().await?;
        capture::uninstall(tx.conn()).await?;
        for table in ["replication_log", "cluster_progress"] {
            execute(tx.conn(), &format!("DELETE FROM {table}")).await?;
        }
        if let Some(applied) = applied {
            set_position(&mut tx, applied, epoch).await?;
        } else {
            execute(tx.conn(), "DELETE FROM replication_position").await?;
        }
        on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE cluster_state SET role = 'secondary', primary_url = $1, token = $2, \
             applied_seq = $3, epoch = $4, last_error = NULL WHERE id = 1"
        )
        .bind(primary_url)
        .bind(token)
        .bind(applied)
        .bind(epoch)
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        self.cluster_state().await?.ok_or(DbError::NotFound)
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
}

/// Where the log continues, unfenced.
async fn set_position(tx: &mut DbTx, seq: i64, epoch: i64) -> Result<(), DbError> {
    on_backend!(tx.conn(), |conn| sqlx::query(
        "INSERT INTO replication_position (id, seq, epoch, tx, fenced) VALUES (1, $1, $2, 0, $3) \
         ON CONFLICT (id) DO UPDATE SET seq = excluded.seq, epoch = excluded.epoch, \
         fenced = excluded.fenced"
    )
    .bind(seq)
    .bind(epoch)
    .bind(false)
    .execute(conn)
    .await
    .map(drop))?;
    Ok(())
}

/// Written after the capture triggers are in place, so it is the new epoch's first entry.
async fn record_epoch(
    tx: &mut DbTx,
    epoch: i64,
    member_id: Uuid,
    first_seq: i64,
) -> Result<(), DbError> {
    on_backend!(tx.conn(), |conn| sqlx::query(
        "INSERT INTO cluster_epochs (epoch, member_id, first_seq, started_at) \
         VALUES ($1, $2, $3, $4)"
    )
    .bind(epoch)
    .bind(member_id)
    .bind(first_seq)
    .bind(DbTime::now())
    .execute(conn)
    .await
    .map(drop))?;
    Ok(())
}

async fn execute(conn: Conn<'_>, sql: &str) -> Result<(), DbError> {
    on_backend!(conn, |conn| sqlx::query(AssertSqlSafe(sql))
        .execute(conn)
        .await
        .map(drop))?;
    Ok(())
}
