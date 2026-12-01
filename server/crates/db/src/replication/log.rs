use serde::{Deserialize, Serialize};
use sqlx::AssertSqlSafe;
use uuid::Uuid;

use crate::{Db, DbError, params::DbTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogOp {
    Upsert,
    Delete,
}

/// One captured row change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub seq: i64,
    pub epoch: i64,
    pub tx_id: i64,
    pub table: String,
    pub op: LogOp,
    /// The row as written, or as it was before a delete.
    pub row: serde_json::Value,
    pub blob_id: Option<Uuid>,
}

/// The log's newest seq and the epoch it was written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct LogPosition {
    pub seq: i64,
    pub epoch: i64,
}

#[derive(sqlx::FromRow)]
struct EntryRow {
    seq: i64,
    epoch: i64,
    tx_id: i64,
    table_name: String,
    op: String,
    row_data: String,
    blob_id: Option<Uuid>,
}

impl TryFrom<EntryRow> for LogEntry {
    type Error = DbError;

    fn try_from(row: EntryRow) -> Result<Self, DbError> {
        Ok(Self {
            seq: row.seq,
            epoch: row.epoch,
            tx_id: row.tx_id,
            table: row.table_name,
            op: match row.op.as_str() {
                "upsert" => LogOp::Upsert,
                "delete" => LogOp::Delete,
                _ => return Err(DbError::Invalid),
            },
            row: serde_json::from_str(&row.row_data).map_err(|_| DbError::Invalid)?,
            blob_id: row.blob_id,
        })
    }
}

const ENTRY_COLUMNS: &str =
    "seq, epoch, tx_id, table_name, op, CAST(row_data AS TEXT) AS row_data, blob_id";

impl Db {
    pub async fn log_position(&self) -> Result<Option<LogPosition>, DbError> {
        let position = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, LogPosition>(
                "SELECT seq, epoch FROM replication_position WHERE id = 1",
            )
            .fetch_optional(pool)
            .await
        })?;
        Ok(position)
    }

    /// The oldest seq still kept, if the log is not empty.
    pub async fn oldest_log_seq(&self) -> Result<Option<i64>, DbError> {
        let oldest = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_scalar::<_, Option<i64>>("SELECT min(seq) FROM replication_log")
                .fetch_one(pool)
                .await
        })?;
        Ok(oldest)
    }

    /// The entries after `after`: about `limit` of them, but never part of a transaction, so a
    /// secondary that applies them in one transaction reaches a state the primary had.
    pub async fn log_entries(&self, after: i64, limit: i64) -> Result<Vec<LogEntry>, DbError> {
        let mut rows = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, EntryRow>(AssertSqlSafe(format!(
                "SELECT {ENTRY_COLUMNS} FROM replication_log \
                 WHERE seq > $1 ORDER BY seq LIMIT $2"
            )))
            .bind(after)
            .bind(limit)
            .fetch_all(pool)
            .await
        })?;
        if let Some(last) = rows.last()
            && i64::try_from(rows.len()).unwrap_or(i64::MAX) >= limit
        {
            let (seq, tx_id) = (last.seq, last.tx_id);
            let rest = on_backend!(self.backend.reader(), |pool| {
                sqlx::query_as::<_, EntryRow>(AssertSqlSafe(format!(
                    "SELECT {ENTRY_COLUMNS} FROM replication_log \
                     WHERE seq > $1 AND seq < COALESCE( \
                         (SELECT min(seq) FROM replication_log WHERE seq > $1 AND tx_id <> $2), \
                         $3) \
                     ORDER BY seq"
                )))
                .bind(seq)
                .bind(tx_id)
                .bind(i64::MAX)
                .fetch_all(pool)
                .await
            })?;
            rows.extend(rest);
        }
        rows.into_iter().map(LogEntry::try_from).collect()
    }

    /// Drops the entries every secondary has applied, and the ones older than `before` even if
    /// a secondary still needs them: that secondary has to start again from a snapshot.
    pub async fn prune_log(
        &self,
        applied_by_all: Option<i64>,
        before: time::OffsetDateTime,
    ) -> Result<u64, DbError> {
        let removed = on_backend!(self.backend.writer(), |pool| {
            sqlx::query(
                "DELETE FROM replication_log \
                 WHERE ($1 IS NOT NULL AND seq <= $1) OR created_at < $2",
            )
            .bind(applied_by_all)
            .bind(DbTime(before))
            .execute(pool)
            .await
            .map(|done| done.rows_affected())
        })?;
        Ok(removed)
    }
}
