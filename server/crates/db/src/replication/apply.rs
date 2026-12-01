//! Writing rows that came from a primary: log entries on a running secondary, and every row of a
//! snapshot when it joins.

use sqlx::AssertSqlSafe;
use uuid::Uuid;

use super::{
    LogEntry, LogOp, ReplicationSchema,
    capture::quoted,
    schema::{Kind, Table},
    value::{self, Value},
};
use crate::{
    Db, DbError, UserId,
    backend::{Conn, DbTx},
};

/// Content a row points at: where it is stored is `blobs/<owner>/<blob_id>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlobRef {
    pub owner: UserId,
    pub blob_id: Uuid,
}

/// What a batch of log entries means for the blob store of a secondary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Blobs a written row points at, which may be missing here.
    pub fetch: Vec<BlobRef>,
    /// Blobs a deleted row pointed at, which may be unreferenced now.
    pub released: Vec<BlobRef>,
}

impl Applied {
    /// The blobs the entries point at, known before they are applied.
    pub fn of(entries: &[LogEntry]) -> Result<Self, DbError> {
        let mut applied = Self::default();
        for entry in entries {
            if let Some(blob_id) = entry.blob_id {
                let blob = BlobRef {
                    owner: owner_of(&entry.row)?,
                    blob_id,
                };
                match entry.op {
                    LogOp::Upsert => applied.fetch.push(blob),
                    LogOp::Delete => applied.released.push(blob),
                }
            }
        }
        Ok(applied)
    }
}

impl Db {
    /// Applies the entries in one transaction and records the last one as applied.
    pub async fn apply_log(
        &self,
        schema: &ReplicationSchema,
        entries: &[LogEntry],
    ) -> Result<Applied, DbError> {
        let Some(last) = entries.last() else {
            return Ok(Applied::default());
        };
        let applied = Applied::of(entries)?;
        let mut tx = self.begin().await?;
        start_replicating(tx.conn()).await?;
        for entry in entries {
            let table = schema.0.table(&entry.table).ok_or(DbError::Invalid)?;
            match entry.op {
                LogOp::Upsert => upsert(tx.conn(), table, &entry.row).await?,
                LogOp::Delete => delete(tx.conn(), table, &entry.row).await?,
            }
        }
        finish_replicating(&mut tx, last.seq, last.epoch).await?;
        tx.commit().await?;
        Ok(applied)
    }

    /// Starts replacing every replicated row with a primary's snapshot. Nothing is visible until
    /// `SnapshotLoad::finish`.
    pub async fn begin_snapshot_load(
        &self,
        schema: &ReplicationSchema,
    ) -> Result<SnapshotLoad, DbError> {
        let mut tx = self.begin().await?;
        start_replicating(tx.conn()).await?;
        for table in schema.0.tables.iter().rev() {
            sqlx_execute(tx.conn(), &format!("DELETE FROM {}", quoted(&table.name))).await?;
        }
        Ok(SnapshotLoad {
            tx,
            schema: schema.clone(),
        })
    }
}

pub struct SnapshotLoad {
    tx: DbTx,
    schema: ReplicationSchema,
}

impl SnapshotLoad {
    pub async fn row(&mut self, table: &str, row: &serde_json::Value) -> Result<(), DbError> {
        let table = self.schema.0.table(table).ok_or(DbError::Invalid)?;
        upsert(self.tx.conn(), table, row).await
    }

    /// Commits the snapshot, taken at `seq` of the primary's log.
    pub async fn finish(mut self, seq: i64, epoch: i64) -> Result<(), DbError> {
        finish_replicating(&mut self.tx, seq, epoch).await?;
        self.tx.commit().await
    }
}

fn owner_of(row: &serde_json::Value) -> Result<UserId, DbError> {
    match value::decode(Kind::Uuid, &row["owner_id"])? {
        Value::Uuid(owner) => Ok(UserId(owner)),
        _ => Err(DbError::Invalid),
    }
}

async fn start_replicating(mut conn: Conn<'_>) -> Result<(), DbError> {
    match conn.reborrow() {
        Conn::Postgres(conn) => {
            sqlx::query("SELECT set_config('homespace.replicating', 'on', true)")
                .execute(conn)
                .await?;
        }
        Conn::Sqlite(conn) => {
            sqlx::query("UPDATE change_device SET replicating = 1")
                .execute(&mut *conn)
                .await?;
            sqlx::query("PRAGMA defer_foreign_keys = ON")
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

async fn finish_replicating(tx: &mut DbTx, seq: i64, epoch: i64) -> Result<(), DbError> {
    let mut conn = tx.conn();
    on_backend!(conn.reborrow(), |conn| sqlx::query(
        "INSERT INTO replication_position (id, seq, epoch, tx) VALUES (1, $1, $2, 0) \
         ON CONFLICT (id) DO UPDATE SET seq = excluded.seq, epoch = excluded.epoch, fenced = $3"
    )
    .bind(seq)
    .bind(epoch)
    .bind(false)
    .execute(conn)
    .await
    .map(drop))?;
    // Only while this instance is still a secondary: a promotion in between wins.
    let updated = on_backend!(conn.reborrow(), |conn| sqlx::query(
        "UPDATE cluster_state SET applied_seq = $1, \
         epoch = CASE WHEN epoch < $2 THEN $2 ELSE epoch END \
         WHERE id = 1 AND role = 'secondary'"
    )
    .bind(seq)
    .bind(epoch)
    .execute(conn)
    .await
    .map(|done| done.rows_affected()))?;
    if updated != 1 {
        return Err(DbError::Invalid);
    }
    match conn {
        Conn::Postgres(conn) => reset_sequences(conn).await,
        Conn::Sqlite(conn) => {
            sqlx::query("UPDATE change_device SET replicating = 0")
                .execute(conn)
                .await?;
            Ok(())
        }
    }
}

/// Rows arrive with their ids, so a sequence (`node_changes.seq`, `tenants.id`) would hand out
/// ids already taken once this instance writes itself. SQLite's AUTOINCREMENT follows explicit
/// ids on its own.
async fn reset_sequences(conn: &mut sqlx::PgConnection) -> Result<(), DbError> {
    let columns = sqlx::query_as::<_, (String, String)>(
        "SELECT table_name::text, column_name::text FROM information_schema.columns \
         WHERE table_schema = 'public' \
         AND (column_default LIKE 'nextval(%' OR is_identity = 'YES')",
    )
    .fetch_all(&mut *conn)
    .await?;
    for (table, column) in columns {
        if !super::tables::REPLICATED.contains(&table.as_str()) {
            continue;
        }
        sqlx::query(AssertSqlSafe(format!(
            "SELECT setval(pg_get_serial_sequence($1, $2), \
             GREATEST(COALESCE(max({name}), 0), 1), COALESCE(max({name}), 0) > 0) \
             FROM {from}",
            name = quoted(&column),
            from = quoted(&table),
        )))
        .bind(&table)
        .bind(&column)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn sqlx_execute(conn: Conn<'_>, sql: &str) -> Result<(), DbError> {
    on_backend!(conn, |conn| sqlx::query(AssertSqlSafe(sql))
        .execute(conn)
        .await
        .map(drop))?;
    Ok(())
}

/// The columns of `table` the row has, with their values decoded for this backend. A column
/// the row lacks keeps its default; the primary key must be there.
fn values_of(
    table: &Table,
    row: &serde_json::Value,
) -> Result<Vec<(String, Kind, Value)>, DbError> {
    let object = row.as_object().ok_or(DbError::Invalid)?;
    let mut values = Vec::with_capacity(table.columns.len());
    for column in &table.columns {
        if let Some(json) = object.get(&column.name) {
            values.push((
                column.name.clone(),
                column.kind,
                value::decode(column.kind, json)?,
            ));
        }
    }
    let has_key = table
        .primary_key
        .iter()
        .all(|key| values.iter().any(|(name, ..)| name == key));
    if has_key {
        Ok(values)
    } else {
        Err(DbError::Invalid)
    }
}

async fn upsert(conn: Conn<'_>, table: &Table, row: &serde_json::Value) -> Result<(), DbError> {
    let values = values_of(table, row)?;
    let names = values
        .iter()
        .map(|(name, ..)| quoted(name))
        .collect::<Vec<_>>();
    let placeholders = (1..=values.len())
        .map(|n| format!("${n}"))
        .collect::<Vec<_>>();
    let updates = values
        .iter()
        .filter(|(name, ..)| !table.primary_key.contains(name))
        .map(|(name, ..)| format!("{0} = excluded.{0}", quoted(name)))
        .collect::<Vec<_>>();
    let key = table
        .primary_key
        .iter()
        .map(|name| quoted(name))
        .collect::<Vec<_>>()
        .join(", ");
    let on_conflict = if updates.is_empty() {
        "DO NOTHING".to_owned()
    } else {
        format!("DO UPDATE SET {}", updates.join(", "))
    };
    let sql = format!(
        "INSERT INTO {} ({}) VALUES ({}) ON CONFLICT ({key}) {on_conflict}",
        quoted(&table.name),
        names.join(", "),
        placeholders.join(", "),
    );
    execute_with(conn, &sql, &values).await
}

async fn delete(conn: Conn<'_>, table: &Table, row: &serde_json::Value) -> Result<(), DbError> {
    let values = values_of(table, row)?
        .into_iter()
        .filter(|(name, ..)| table.primary_key.contains(name))
        .collect::<Vec<_>>();
    let condition = values
        .iter()
        .enumerate()
        .map(|(at, (name, ..))| format!("{} = ${}", quoted(name), at + 1))
        .collect::<Vec<_>>()
        .join(" AND ");
    let sql = format!("DELETE FROM {} WHERE {condition}", quoted(&table.name));
    execute_with(conn, &sql, &values).await
}

async fn execute_with(
    conn: Conn<'_>,
    sql: &str,
    values: &[(String, Kind, Value)],
) -> Result<(), DbError> {
    match conn {
        Conn::Postgres(conn) => {
            let mut query = sqlx::query(AssertSqlSafe(sql));
            for (_, kind, value) in values {
                query = value::bind_postgres(query, *kind, value);
            }
            query.execute(conn).await?;
        }
        Conn::Sqlite(conn) => {
            let mut query = sqlx::query(AssertSqlSafe(sql));
            for (_, _, value) in values {
                query = value::bind_sqlite(query, value);
            }
            query.execute(conn).await?;
        }
    }
    Ok(())
}
