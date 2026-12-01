//! What the replication code needs to know about each replicated table, read from the database
//! itself: so a migration that adds a column or a table needs no change here.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::{PgPool, SqlitePool};

use super::tables::REPLICATED;
use crate::{DbError, backend::Either};

const SQLITE_TIME_CHECK: &str = "GLOB '????-??-??T??:??:??.??????Z'";

/// How a column's values are written and read. Postgres knows all of them; SQLite stores UUIDs
/// and bytes as `BLOB`, JSON and arrays as `TEXT`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Uuid,
    Bytes,
    Time,
    Bool,
    Int,
    Text,
    Json,
    TextArray,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Column {
    pub(crate) name: String,
    pub(crate) kind: Kind,
}

#[derive(Clone, Debug)]
pub(crate) struct Table {
    pub(crate) name: String,
    pub(crate) columns: Vec<Column>,
    pub(crate) primary_key: Vec<String>,
    /// A single-column foreign key to the table itself (`nodes.parent_id`): a snapshot sends
    /// parents before their children.
    pub(crate) parent: Option<String>,
}

impl Table {
    pub(crate) fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|column| column.name == name)
    }

    pub(crate) fn has_column(&self, name: &str) -> bool {
        self.column(name).is_some()
    }
}

/// The replicated tables, parents before the tables that reference them.
#[derive(Clone, Debug)]
pub(crate) struct Schema {
    pub(crate) tables: Vec<Table>,
}

impl Schema {
    pub(crate) fn table(&self, name: &str) -> Option<&Table> {
        self.tables.iter().find(|table| table.name == name)
    }
}

#[derive(sqlx::FromRow)]
struct ColumnRow {
    table: String,
    name: String,
    data_type: String,
    check_sql: String,
}

#[derive(sqlx::FromRow)]
struct KeyRow {
    table: String,
    columns: String,
}

#[derive(sqlx::FromRow)]
struct ForeignKeyRow {
    table: String,
    columns: String,
    references: String,
}

pub(crate) async fn load(target: Either<&PgPool, &SqlitePool>) -> Result<Schema, DbError> {
    let (columns, keys, foreign_keys) = match target {
        Either::Postgres(pool) => postgres(pool).await?,
        Either::Sqlite(pool) => sqlite(pool).await?,
    };
    assemble(columns, &keys, &foreign_keys)
}

#[cfg(test)]
pub(crate) async fn table_names(
    target: Either<&PgPool, &SqlitePool>,
) -> Result<Vec<String>, DbError> {
    let names = match target {
        Either::Postgres(pool) => {
            sqlx::query_scalar::<_, String>(
                "SELECT table_name::text FROM information_schema.tables \
                 WHERE table_schema = 'public' AND table_type = 'BASE TABLE'",
            )
            .fetch_all(pool)
            .await?
        }
        Either::Sqlite(pool) => {
            sqlx::query_scalar::<_, String>("SELECT name FROM sqlite_master WHERE type = 'table'")
                .fetch_all(pool)
                .await?
        }
    };
    Ok(names)
}

type Introspected = (Vec<ColumnRow>, Vec<KeyRow>, Vec<ForeignKeyRow>);

async fn postgres(pool: &PgPool) -> Result<Introspected, DbError> {
    let columns = sqlx::query_as::<_, ColumnRow>(
        "SELECT table_name::text AS table, column_name::text AS name, \
         CASE WHEN data_type = 'ARRAY' THEN udt_name::text ELSE data_type::text END AS data_type, \
         '' AS check_sql \
         FROM information_schema.columns \
         WHERE table_schema = 'public' AND is_generated = 'NEVER' \
         ORDER BY table_name, ordinal_position",
    )
    .fetch_all(pool)
    .await?;
    let keys = sqlx::query_as::<_, KeyRow>(
        "SELECT c.conrelid::regclass::text AS table, \
         array_to_string(ARRAY(SELECT a.attname FROM unnest(c.conkey) WITH ORDINALITY k(n, i) \
             JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.n \
             ORDER BY k.i), ',') AS columns \
         FROM pg_constraint c JOIN pg_namespace ns ON ns.oid = c.connamespace \
         WHERE c.contype = 'p' AND ns.nspname = 'public'",
    )
    .fetch_all(pool)
    .await?;
    let foreign_keys = sqlx::query_as::<_, ForeignKeyRow>(
        "SELECT c.conrelid::regclass::text AS table, \
         array_to_string(ARRAY(SELECT a.attname FROM unnest(c.conkey) WITH ORDINALITY k(n, i) \
             JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.n \
             ORDER BY k.i), ',') AS columns, \
         c.confrelid::regclass::text AS references \
         FROM pg_constraint c JOIN pg_namespace ns ON ns.oid = c.connamespace \
         WHERE c.contype = 'f' AND ns.nspname = 'public'",
    )
    .fetch_all(pool)
    .await?;
    Ok((columns, keys, foreign_keys))
}

async fn sqlite(pool: &SqlitePool) -> Result<Introspected, DbError> {
    let columns = sqlx::query_as::<_, ColumnRow>(
        "SELECT m.name AS \"table\", c.name AS name, c.type AS data_type, m.sql AS check_sql \
         FROM sqlite_master m JOIN pragma_table_info(m.name) c \
         WHERE m.type = 'table' ORDER BY m.name, c.cid",
    )
    .fetch_all(pool)
    .await?;
    let keys = sqlx::query_as::<_, KeyRow>(
        "SELECT m.name AS \"table\", group_concat(c.name, ',' ORDER BY c.pk) AS columns \
         FROM sqlite_master m JOIN pragma_table_info(m.name) c \
         WHERE m.type = 'table' AND c.pk > 0 GROUP BY m.name",
    )
    .fetch_all(pool)
    .await?;
    let foreign_keys = sqlx::query_as::<_, ForeignKeyRow>(
        "SELECT m.name AS \"table\", group_concat(f.\"from\", ',' ORDER BY f.seq) AS columns, \
         f.\"table\" AS \"references\" \
         FROM sqlite_master m JOIN pragma_foreign_key_list(m.name) f \
         WHERE m.type = 'table' GROUP BY m.name, f.id",
    )
    .fetch_all(pool)
    .await?;
    Ok((columns, keys, foreign_keys))
}

fn kind_of(column: &ColumnRow) -> Result<Kind, DbError> {
    let kind = match column.data_type.as_str() {
        "uuid" => Kind::Uuid,
        "bytea" | "BLOB" => Kind::Bytes,
        "timestamp with time zone" => Kind::Time,
        "boolean" => Kind::Bool,
        "integer" | "bigint" | "smallint" => Kind::Int,
        "jsonb" => Kind::Json,
        "_text" => Kind::TextArray,
        "text" => Kind::Text,
        "TEXT"
            if column
                .check_sql
                .contains(&format!("({} {SQLITE_TIME_CHECK}", column.name)) =>
        {
            Kind::Time
        }
        "TEXT" => Kind::Text,
        "INTEGER"
            if column
                .check_sql
                .contains(&format!("({} IN (0, 1))", column.name)) =>
        {
            Kind::Bool
        }
        "INTEGER" => Kind::Int,
        _ => return Err(DbError::Invalid),
    };
    Ok(kind)
}

fn assemble(
    columns: Vec<ColumnRow>,
    keys: &[KeyRow],
    foreign_keys: &[ForeignKeyRow],
) -> Result<Schema, DbError> {
    let mut by_table = BTreeMap::<String, Vec<Column>>::new();
    for column in columns {
        if !REPLICATED.contains(&column.table.as_str()) {
            continue;
        }
        let kind = kind_of(&column)?;
        by_table.entry(column.table).or_default().push(Column {
            name: column.name,
            kind,
        });
    }
    // A replicated row may not point at a row a secondary does not have.
    if foreign_keys.iter().any(|key| {
        REPLICATED.contains(&key.table.as_str()) && !REPLICATED.contains(&key.references.as_str())
    }) {
        return Err(DbError::Invalid);
    }
    let mut tables = BTreeMap::new();
    for name in REPLICATED {
        let columns = by_table.remove(*name).ok_or(DbError::NotFound)?;
        let primary_key = keys
            .iter()
            .find(|key| key.table == *name)
            .map(|key| {
                key.columns
                    .split(',')
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .ok_or(DbError::Invalid)?;
        let parent = foreign_keys
            .iter()
            .find(|key| key.table == *name && key.references == *name && !key.columns.contains(','))
            .map(|key| key.columns.clone());
        tables.insert(
            (*name).to_owned(),
            Table {
                name: (*name).to_owned(),
                columns,
                primary_key,
                parent,
            },
        );
    }
    Ok(Schema {
        tables: parents_first(tables, foreign_keys)?,
    })
}

/// Orders the tables so that every table comes after the tables its foreign keys reference.
fn parents_first(
    mut tables: BTreeMap<String, Table>,
    foreign_keys: &[ForeignKeyRow],
) -> Result<Vec<Table>, DbError> {
    let mut ordered = Vec::with_capacity(tables.len());
    let mut placed = BTreeSet::new();
    while !tables.is_empty() {
        let ready = tables
            .keys()
            .find(|name| {
                foreign_keys.iter().all(|key| {
                    key.table != **name
                        || key.references == **name
                        || placed.contains(&key.references)
                        || !REPLICATED.contains(&key.references.as_str())
                })
            })
            .cloned()
            .ok_or(DbError::Invalid)?;
        placed.insert(ready.clone());
        ordered.push(tables.remove(&ready).ok_or(DbError::Invalid)?);
    }
    Ok(ordered)
}
