//! Reading every replicated row at one point of the log, for a secondary that joins.

use sqlx::AssertSqlSafe;
use std::future::Future;

use futures_util::TryStreamExt;

use super::{
    LogPosition,
    capture::{quoted, sqlite_row_json},
    schema::Table,
};
use crate::{Db, DbError, backend::Either};

/// A part of a snapshot, in the order a secondary loads it: the position first, then each
/// table's rows, parents before children.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotPart {
    Start(LogPosition),
    /// A row as a JSON object, in the same form as `LogEntry::row`.
    Row {
        table: String,
        row: String,
    },
}

const POSITION: &str = "SELECT seq, epoch FROM replication_position WHERE id = 1";

impl Db {
    /// Reads the snapshot in one read-only transaction and hands each part to `emit`, which
    /// returns `false` to stop early.
    pub async fn read_snapshot<F, Fut>(&self, mut emit: F) -> Result<(), DbError>
    where
        F: FnMut(SnapshotPart) -> Fut,
        Fut: Future<Output = bool>,
    {
        let schema = self.replication_schema().await?;
        match self.backend.reader() {
            Either::Postgres(pool) => {
                let mut tx = pool.begin().await?;
                sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
                    .execute(&mut *tx)
                    .await?;
                let position = sqlx::query_as::<_, LogPosition>(POSITION)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or(DbError::NotFound)?;
                if !emit(SnapshotPart::Start(position)).await {
                    return Ok(());
                }
                for table in &schema.0.tables {
                    let sql = rows_sql(table, "CAST(to_jsonb(t) AS TEXT)");
                    let mut rows = sqlx::query_scalar::<_, String>(AssertSqlSafe(sql.as_str()))
                        .fetch(&mut *tx);
                    while let Some(row) = rows.try_next().await? {
                        let part = SnapshotPart::Row {
                            table: table.name.clone(),
                            row,
                        };
                        if !emit(part).await {
                            return Ok(());
                        }
                    }
                }
            }
            Either::Sqlite(pool) => {
                let mut tx = pool.begin().await?;
                let position = sqlx::query_as::<_, LogPosition>(POSITION)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or(DbError::NotFound)?;
                if !emit(SnapshotPart::Start(position)).await {
                    return Ok(());
                }
                for table in &schema.0.tables {
                    let sql = rows_sql(table, &sqlite_row_json(table, "t"));
                    let mut rows = sqlx::query_scalar::<_, String>(AssertSqlSafe(sql.as_str()))
                        .fetch(&mut *tx);
                    while let Some(row) = rows.try_next().await? {
                        let part = SnapshotPart::Row {
                            table: table.name.clone(),
                            row,
                        };
                        if !emit(part).await {
                            return Ok(());
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// Selects the table's rows as JSON; a table that references itself lists parents first.
fn rows_sql(table: &Table, json: &str) -> String {
    let name = quoted(&table.name);
    match (&table.parent, table.primary_key.as_slice()) {
        (Some(parent), [key]) => {
            let (parent, key) = (quoted(parent), quoted(key));
            format!(
                "WITH RECURSIVE ordered (node, depth) AS ( \
                     SELECT {key}, 0 FROM {name} WHERE {parent} IS NULL \
                     UNION ALL \
                     SELECT child.{key}, ordered.depth + 1 FROM {name} child \
                     JOIN ordered ON child.{parent} = ordered.node \
                 ) SELECT {json} FROM {name} t JOIN ordered ON ordered.node = t.{key} \
                 ORDER BY ordered.depth"
            )
        }
        _ => format!("SELECT {json} FROM {name} t"),
    }
}
