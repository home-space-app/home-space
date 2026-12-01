//! The triggers that write every change of a replicated table into `replication_log`. They are
//! installed by `cluster init` and again at each start of a primary (after the migrations, so a
//! new column or table is captured too), and removed when an instance leaves the cluster.

use sqlx::AssertSqlSafe;
use sqlx::{PgConnection, SqliteConnection};

use super::schema::{Kind, Schema, Table};
use crate::{DbError, backend::Conn};

const SQLITE_NOW: &str = "strftime('%Y-%m-%dT%H:%M:%f000Z')";
const NOT_REPLICATING: &str = "(SELECT replicating FROM change_device) = 0";
/// What a write on a fenced primary fails with; the same words as the Postgres function.
pub const FENCED: &str = "this instance is fenced: it is no longer the primary";

pub(crate) async fn install(conn: Conn<'_>, schema: &Schema) -> Result<(), DbError> {
    match conn {
        Conn::Postgres(conn) => install_postgres(conn, schema).await,
        Conn::Sqlite(conn) => install_sqlite(conn, schema).await,
    }
}

pub(crate) async fn uninstall(conn: Conn<'_>) -> Result<(), DbError> {
    match conn {
        Conn::Postgres(conn) => {
            let tables = sqlx::query_scalar::<_, String>(
                "SELECT DISTINCT c.relname::text FROM pg_trigger t \
                 JOIN pg_class c ON c.oid = t.tgrelid \
                 WHERE t.tgname IN ('replication_capture_write', 'replication_capture_update')",
            )
            .fetch_all(&mut *conn)
            .await?;
            for table in tables {
                drop_postgres_triggers(conn, &table).await?;
            }
        }
        Conn::Sqlite(conn) => {
            let triggers = sqlx::query_scalar::<_, String>(
                "SELECT name FROM sqlite_master \
                 WHERE type = 'trigger' AND name LIKE 'replication\\_%' ESCAPE '\\'",
            )
            .fetch_all(&mut *conn)
            .await?;
            for trigger in triggers {
                sqlx::query(AssertSqlSafe(format!("DROP TRIGGER {}", quoted(&trigger))))
                    .execute(&mut *conn)
                    .await?;
            }
        }
    }
    Ok(())
}

async fn drop_postgres_triggers(conn: &mut PgConnection, table: &str) -> Result<(), DbError> {
    for trigger in ["replication_capture_write", "replication_capture_update"] {
        sqlx::query(AssertSqlSafe(format!(
            "DROP TRIGGER IF EXISTS {trigger} ON {}",
            quoted(table)
        )))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn install_postgres(conn: &mut PgConnection, schema: &Schema) -> Result<(), DbError> {
    for table in &schema.tables {
        let name = quoted(&table.name);
        drop_postgres_triggers(conn, &table.name).await?;
        sqlx::query(AssertSqlSafe(format!(
            "CREATE CONSTRAINT TRIGGER replication_capture_write \
             AFTER INSERT OR DELETE ON {name} DEFERRABLE INITIALLY DEFERRED \
             FOR EACH ROW EXECUTE FUNCTION replication_capture()"
        )))
        .execute(&mut *conn)
        .await?;
        sqlx::query(AssertSqlSafe(format!(
            "CREATE CONSTRAINT TRIGGER replication_capture_update \
             AFTER UPDATE ON {name} DEFERRABLE INITIALLY DEFERRED \
             FOR EACH ROW WHEN (OLD.* IS DISTINCT FROM NEW.*) \
             EXECUTE FUNCTION replication_capture()"
        )))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn install_sqlite(conn: &mut SqliteConnection, schema: &Schema) -> Result<(), DbError> {
    uninstall(Conn::Sqlite(&mut *conn)).await?;
    for table in &schema.tables {
        for statement in sqlite_triggers(table) {
            sqlx::query(AssertSqlSafe(statement.as_str()))
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

fn sqlite_triggers(table: &Table) -> [String; 3] {
    let changed = table
        .columns
        .iter()
        .map(|column| {
            let name = quoted(&column.name);
            format!("OLD.{name} IS NOT NEW.{name}")
        })
        .collect::<Vec<_>>()
        .join(" OR ");
    [
        sqlite_trigger(table, "insert", "INSERT", NOT_REPLICATING, "NEW", "upsert"),
        sqlite_trigger(
            table,
            "update",
            "UPDATE",
            &format!("{NOT_REPLICATING} AND ({changed})"),
            "NEW",
            "upsert",
        ),
        sqlite_trigger(table, "delete", "DELETE", NOT_REPLICATING, "OLD", "delete"),
    ]
}

fn sqlite_trigger(
    table: &Table,
    suffix: &str,
    event: &str,
    when: &str,
    row: &str,
    op: &str,
) -> String {
    let blob = if table.has_column("blob_id") {
        format!("{row}.blob_id")
    } else {
        "NULL".to_owned()
    };
    format!(
        "CREATE TRIGGER {trigger} AFTER {event} ON {name} WHEN {when} \
         BEGIN \
             SELECT RAISE(ABORT, '{FENCED}') FROM replication_position \
             WHERE id = 1 AND fenced = 1; \
             UPDATE replication_position SET seq = seq + 1 WHERE id = 1; \
             INSERT INTO replication_log \
                 (seq, epoch, tx_id, table_name, op, row_data, blob_id, created_at) \
             SELECT seq, epoch, tx, '{table_name}', '{op}', {json}, {blob}, {SQLITE_NOW} \
             FROM replication_position WHERE id = 1; \
         END",
        trigger = quoted(&format!("replication_{}_{suffix}", table.name)),
        name = quoted(&table.name),
        table_name = table.name,
        json = sqlite_row_json(table, row),
    )
}

/// The row as a JSON object, in the form `value::decode` reads: blobs as hex, everything else as
/// stored.
pub(crate) fn sqlite_row_json(table: &Table, row: &str) -> String {
    let pairs = table
        .columns
        .iter()
        .map(|column| {
            let value = format!("{row}.{}", quoted(&column.name));
            let value = match column.kind {
                Kind::Bytes | Kind::Uuid => {
                    format!("CASE WHEN {value} IS NULL THEN NULL ELSE hex({value}) END")
                }
                _ => value,
            };
            format!("'{}', {value}", column.name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("json_object({pairs})")
}

pub(crate) fn quoted(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}
