use std::collections::BTreeSet;

use sqlx::{PgPool, SqlitePool};

use crate::{backend::Either, testing::sqlite_db};

const BACKEND_OWN_TABLES: [&str; 5] = [
    "_sqlx_migrations",
    "sqlite_sequence",
    "change_device",
    "search_entries",
    "search_fts",
];

const SQLITE_TIME: &str = "GLOB '????-??-??T??:??:??.??????Z'";

const UNIQUE_NAMES_ON_POSTGRES: &str = "owner_id,parent_id,kind,name";
const UNIQUE_NAMES_ON_SQLITE: &str = "owner_id,?,kind,name";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Column {
    table: String,
    name: String,
    nullable: bool,
    storage: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, sqlx::FromRow)]
struct PrimaryKey {
    table: String,
    columns: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, sqlx::FromRow)]
struct ForeignKey {
    table: String,
    columns: String,
    references: String,
    referenced: String,
    on_delete: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, sqlx::FromRow)]
struct Unique {
    table: String,
    columns: String,
    partial: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct Schema {
    columns: BTreeSet<Column>,
    primary_keys: BTreeSet<PrimaryKey>,
    foreign_keys: BTreeSet<ForeignKey>,
    uniques: BTreeSet<Unique>,
}

#[derive(sqlx::FromRow)]
struct PostgresColumn {
    table: String,
    name: String,
    nullable: bool,
    data_type: String,
}

#[derive(sqlx::FromRow)]
struct SqliteColumn {
    table: String,
    name: String,
    nullable: bool,
    declared: String,
    table_sql: String,
}

fn shared_table(table: &str) -> bool {
    !BACKEND_OWN_TABLES
        .iter()
        .any(|own| table == *own || table.starts_with(&format!("{own}_")))
}

fn sqlite_storage_of(postgres_type: &str) -> &'static str {
    match postgres_type {
        "uuid" | "bytea" => "BLOB",
        "integer" | "bigint" | "smallint" | "boolean" => "INTEGER",
        "text" | "timestamp with time zone" | "jsonb" | "ARRAY" => "TEXT",
        other => panic!("no SQLite storage chosen for the Postgres type {other}"),
    }
}

fn only_shared<T: Ord>(rows: Vec<T>, table: impl Fn(&T) -> &str) -> BTreeSet<T> {
    rows.into_iter()
        .filter(|row| shared_table(table(row)))
        .collect()
}

async fn postgres_schema(pool: &PgPool) -> Schema {
    let columns = sqlx::query_as::<_, PostgresColumn>(
        "SELECT table_name::text AS table, column_name::text AS name, \
         is_nullable = 'YES' AS nullable, data_type::text AS data_type \
         FROM information_schema.columns WHERE table_schema = 'public'",
    )
    .fetch_all(pool)
    .await
    .expect("postgres columns")
    .into_iter()
    .filter(|column| shared_table(&column.table))
    .map(|column| Column {
        storage: sqlite_storage_of(&column.data_type).to_owned(),
        table: column.table,
        name: column.name,
        nullable: column.nullable,
    })
    .collect::<Vec<_>>();
    let primary_keys = sqlx::query_as::<_, PrimaryKey>(
        "SELECT c.conrelid::regclass::text AS table, \
         array_to_string(ARRAY(SELECT a.attname FROM unnest(c.conkey) WITH ORDINALITY k(n, i) \
             JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.n \
             ORDER BY k.i), ',') AS columns \
         FROM pg_constraint c JOIN pg_namespace ns ON ns.oid = c.connamespace \
         WHERE c.contype = 'p' AND ns.nspname = 'public'",
    )
    .fetch_all(pool)
    .await
    .expect("postgres primary keys");
    let foreign_keys = sqlx::query_as::<_, ForeignKey>(
        "SELECT c.conrelid::regclass::text AS table, \
         array_to_string(ARRAY(SELECT a.attname FROM unnest(c.conkey) WITH ORDINALITY k(n, i) \
             JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.n \
             ORDER BY k.i), ',') AS columns, \
         c.confrelid::regclass::text AS references, \
         array_to_string(ARRAY(SELECT a.attname FROM unnest(c.confkey) WITH ORDINALITY k(n, i) \
             JOIN pg_attribute a ON a.attrelid = c.confrelid AND a.attnum = k.n \
             ORDER BY k.i), ',') AS referenced, \
         CASE c.confdeltype WHEN 'c' THEN 'CASCADE' WHEN 'r' THEN 'RESTRICT' \
             WHEN 'n' THEN 'SET NULL' WHEN 'd' THEN 'SET DEFAULT' ELSE 'NO ACTION' END \
             AS on_delete \
         FROM pg_constraint c JOIN pg_namespace ns ON ns.oid = c.connamespace \
         WHERE c.contype = 'f' AND ns.nspname = 'public'",
    )
    .fetch_all(pool)
    .await
    .expect("postgres foreign keys");
    let uniques = sqlx::query_as::<_, Unique>(
        "SELECT t.relname::text AS table, \
         array_to_string(ARRAY(SELECT COALESCE(a.attname::text, '?') \
             FROM unnest(ix.indkey::int2[]) WITH ORDINALITY k(n, i) \
             LEFT JOIN pg_attribute a ON a.attrelid = ix.indrelid AND a.attnum = k.n \
             ORDER BY k.i), ',') AS columns, \
         ix.indpred IS NOT NULL AS partial \
         FROM pg_index ix JOIN pg_class t ON t.oid = ix.indrelid \
         JOIN pg_namespace ns ON ns.oid = t.relnamespace \
         WHERE ns.nspname = 'public' AND ix.indisunique AND NOT ix.indisprimary",
    )
    .fetch_all(pool)
    .await
    .expect("postgres unique indexes");
    Schema {
        columns: only_shared(columns, |column| &column.table),
        primary_keys: only_shared(primary_keys, |key| &key.table),
        foreign_keys: only_shared(foreign_keys, |key| &key.table),
        uniques: only_shared(uniques, |unique| &unique.table),
    }
}

async fn sqlite_columns(pool: &SqlitePool) -> Vec<SqliteColumn> {
    sqlx::query_as::<_, SqliteColumn>(
        "SELECT m.name AS \"table\", c.name AS name, \
         c.\"notnull\" = 0 AND c.pk = 0 AS nullable, c.type AS declared, m.sql AS table_sql \
         FROM sqlite_master m JOIN pragma_table_info(m.name) c \
         WHERE m.type = 'table'",
    )
    .fetch_all(pool)
    .await
    .expect("sqlite columns")
}

async fn sqlite_schema(pool: &SqlitePool) -> Schema {
    let columns = sqlite_columns(pool)
        .await
        .into_iter()
        .map(|column| Column {
            table: column.table,
            name: column.name,
            nullable: column.nullable,
            storage: column.declared,
        })
        .collect::<Vec<_>>();
    let primary_keys = sqlx::query_as::<_, PrimaryKey>(
        "SELECT m.name AS \"table\", group_concat(c.name, ',' ORDER BY c.pk) AS columns \
         FROM sqlite_master m JOIN pragma_table_info(m.name) c \
         WHERE m.type = 'table' AND c.pk > 0 GROUP BY m.name",
    )
    .fetch_all(pool)
    .await
    .expect("sqlite primary keys");
    let foreign_keys = sqlx::query_as::<_, ForeignKey>(
        "SELECT m.name AS \"table\", group_concat(f.\"from\", ',' ORDER BY f.seq) AS columns, \
         f.\"table\" AS \"references\", group_concat(f.\"to\", ',' ORDER BY f.seq) AS referenced, \
         f.on_delete AS on_delete \
         FROM sqlite_master m JOIN pragma_foreign_key_list(m.name) f \
         WHERE m.type = 'table' GROUP BY m.name, f.id",
    )
    .fetch_all(pool)
    .await
    .expect("sqlite foreign keys");
    let uniques = sqlx::query_as::<_, Unique>(
        "SELECT m.name AS \"table\", \
         (SELECT group_concat(coalesce(i.name, '?'), ',' ORDER BY i.seqno) \
             FROM pragma_index_info(l.name) i) AS columns, \
         l.partial = 1 AS partial \
         FROM sqlite_master m JOIN pragma_index_list(m.name) l \
         WHERE m.type = 'table' AND l.\"unique\" = 1 AND l.origin <> 'pk'",
    )
    .fetch_all(pool)
    .await
    .expect("sqlite unique indexes")
    .into_iter()
    .map(with_null_parents_equal)
    .collect::<Vec<_>>();
    Schema {
        columns: only_shared(columns, |column| &column.table),
        primary_keys: only_shared(primary_keys, |key| &key.table),
        foreign_keys: only_shared(foreign_keys, |key| &key.table),
        uniques: only_shared(uniques, |unique| &unique.table),
    }
}

fn with_null_parents_equal(unique: Unique) -> Unique {
    if unique.table == "nodes" && unique.columns == UNIQUE_NAMES_ON_SQLITE {
        Unique {
            columns: UNIQUE_NAMES_ON_POSTGRES.to_owned(),
            ..unique
        }
    } else {
        unique
    }
}

fn without<T: Ord + Clone>(rows: &BTreeSet<T>, others: &BTreeSet<T>) -> Vec<T> {
    rows.difference(others).cloned().collect()
}

fn sqlite_pool(db: &crate::Db) -> &SqlitePool {
    match db.backend.writer() {
        Either::Sqlite(pool) => pool,
        Either::Postgres(_) => panic!("a SQLite database"),
    }
}

#[sqlx::test(migrations = "../../migrations/postgres")]
async fn both_backends_migrate_to_the_same_tables_and_keys(pool: PgPool) {
    let (sqlite, _dir) = sqlite_db().await;
    let postgres = postgres_schema(&pool).await;
    let sqlite = sqlite_schema(sqlite_pool(&sqlite)).await;
    assert_eq!(
        (
            without(&postgres.columns, &sqlite.columns),
            without(&sqlite.columns, &postgres.columns)
        ),
        (vec![], vec![]),
        "columns only on Postgres, then only on SQLite"
    );
    assert_eq!(
        (
            without(&postgres.primary_keys, &sqlite.primary_keys),
            without(&sqlite.primary_keys, &postgres.primary_keys)
        ),
        (vec![], vec![]),
        "primary keys only on Postgres, then only on SQLite"
    );
    assert_eq!(
        (
            without(&postgres.foreign_keys, &sqlite.foreign_keys),
            without(&sqlite.foreign_keys, &postgres.foreign_keys)
        ),
        (vec![], vec![]),
        "foreign keys only on Postgres, then only on SQLite"
    );
    assert_eq!(
        (
            without(&postgres.uniques, &sqlite.uniques),
            without(&sqlite.uniques, &postgres.uniques)
        ),
        (vec![], vec![]),
        "unique indexes only on Postgres, then only on SQLite"
    );
}

#[sqlx::test(migrations = "../../migrations/postgres")]
async fn sqlite_checks_every_time_and_boolean_column(pool: PgPool) {
    let (sqlite, _dir) = sqlite_db().await;
    let postgres = sqlx::query_as::<_, (String, String, String)>(
        "SELECT table_name::text, column_name::text, data_type::text \
         FROM information_schema.columns WHERE table_schema = 'public' \
         AND data_type IN ('timestamp with time zone', 'boolean')",
    )
    .fetch_all(&pool)
    .await
    .expect("postgres columns");
    let sqlite_tables = sqlite_columns(sqlite_pool(&sqlite)).await;
    let unchecked = postgres
        .into_iter()
        .filter(|(table, _, _)| shared_table(table))
        .filter(|(table, column, data_type)| {
            let check = if data_type == "boolean" {
                format!("{column} IN (0, 1)")
            } else {
                format!("{column} {SQLITE_TIME}")
            };
            !sqlite_tables
                .iter()
                .any(|sqlite| sqlite.table == *table && sqlite.table_sql.contains(&check))
        })
        .collect::<Vec<_>>();
    assert_eq!(unchecked, vec![]);
}
