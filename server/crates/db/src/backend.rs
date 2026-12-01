use std::{str::FromStr, time::Duration};

use sqlx::{
    PgConnection, PgPool, Postgres, Sqlite, SqliteConnection, SqlitePool, Transaction,
    migrate::Migrator,
    postgres::{PgConnectOptions, PgPoolOptions},
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use uuid::Uuid;

use crate::{
    DEVICE_SETTING, DbError,
    name_order::{DEFAULT_COLLATION, compare_names},
};

const PG_MAX_CONNECTIONS: u32 = 10;
const SQLITE_READERS: u32 = 8;
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const SQLITE_SCHEME: &str = "sqlite:";

pub(crate) static POSTGRES_MIGRATOR: Migrator = sqlx::migrate!("../../migrations/postgres");
static SQLITE_MIGRATOR: Migrator = sqlx::migrate!("../../migrations/sqlite");

macro_rules! on_backend {
    ($target:expr, |$it:ident| $body:expr) => {
        match $target {
            $crate::backend::Either::Postgres($it) => $body,
            $crate::backend::Either::Sqlite($it) => $body,
        }
    };
    ($target:expr, postgres: $pg:expr, sqlite: $lite:expr, |$it:ident, $sql:ident| $body:expr) => {
        match $target {
            $crate::backend::Either::Postgres($it) => {
                let $sql = $pg;
                $body
            }
            $crate::backend::Either::Sqlite($it) => {
                let $sql = $lite;
                $body
            }
        }
    };
}

macro_rules! in_ids {
    (postgres, $param:literal) => {
        concat!("= ANY(", $param, ")")
    };
    (sqlite, $param:literal) => {
        concat!("IN (SELECT unhex(value) FROM json_each(", $param, "))")
    };
}

pub(crate) enum Either<P, S> {
    Postgres(P),
    Sqlite(S),
}

pub(crate) type Conn<'a> = Either<&'a mut PgConnection, &'a mut SqliteConnection>;

impl Conn<'_> {
    pub(crate) fn reborrow(&mut self) -> Conn<'_> {
        match self {
            Self::Postgres(conn) => Either::Postgres(&mut **conn),
            Self::Sqlite(conn) => Either::Sqlite(&mut **conn),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Backend {
    Postgres(PgPool),
    Sqlite(SqlitePools),
}

#[derive(Clone, Debug)]
pub(crate) struct SqlitePools {
    reader: SqlitePool,
    writer: SqlitePool,
}

impl Backend {
    pub(crate) async fn connect(url: &str, password: Option<&str>) -> Result<Self, DbError> {
        if !url.starts_with(SQLITE_SCHEME) {
            return connect_postgres(url, password).await.map(Self::Postgres);
        }
        if password.is_some() {
            return Err(DbError::PasswordForSqlite);
        }
        SqlitePools::connect(url).await.map(Self::Sqlite)
    }

    pub(crate) fn reader(&self) -> Either<&PgPool, &SqlitePool> {
        match self {
            Self::Postgres(pool) => Either::Postgres(pool),
            Self::Sqlite(pools) => Either::Sqlite(&pools.reader),
        }
    }

    pub(crate) fn writer(&self) -> Either<&PgPool, &SqlitePool> {
        match self {
            Self::Postgres(pool) => Either::Postgres(pool),
            Self::Sqlite(pools) => Either::Sqlite(&pools.writer),
        }
    }

    pub(crate) async fn migrate(&self) -> Result<(), DbError> {
        match self {
            Self::Postgres(pool) => POSTGRES_MIGRATOR.run(pool).await?,
            Self::Sqlite(pools) => SQLITE_MIGRATOR.run(&pools.writer).await?,
        }
        Ok(())
    }
}

async fn connect_postgres(url: &str, password: Option<&str>) -> Result<PgPool, DbError> {
    let mut options: PgConnectOptions = url.parse()?;
    if let Some(password) = password {
        options = options.password(password);
    }
    let pool = PgPoolOptions::new()
        .max_connections(PG_MAX_CONNECTIONS)
        .connect_with(options)
        .await?;
    Ok(pool)
}

impl SqlitePools {
    async fn connect(url: &str) -> Result<Self, DbError> {
        let options = SqliteConnectOptions::from_str(url)?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(SQLITE_BUSY_TIMEOUT)
            .pragma("recursive_triggers", "ON")
            .collation(DEFAULT_COLLATION, compare_names);
        let writer = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await?;
        let reader = SqlitePoolOptions::new()
            .max_connections(SQLITE_READERS)
            .connect_with(options.read_only(true))
            .await?;
        Ok(Self { reader, writer })
    }
}

pub(crate) enum DbTx {
    Postgres(Transaction<'static, Postgres>),
    Sqlite {
        tx: Transaction<'static, Sqlite>,
        for_device: bool,
    },
}

impl DbTx {
    pub(crate) async fn begin(backend: &Backend, device: Option<Uuid>) -> Result<Self, DbError> {
        match backend {
            Backend::Postgres(pool) => {
                let mut tx = pool.begin().await?;
                if let Some(device) = device {
                    sqlx::query("SELECT set_config($1, $2, true)")
                        .bind(DEVICE_SETTING)
                        .bind(device.to_string())
                        .execute(&mut *tx)
                        .await?;
                }
                Ok(Self::Postgres(tx))
            }
            Backend::Sqlite(pools) => {
                let mut tx = pools.writer.begin_with("BEGIN IMMEDIATE").await?;
                // Marks the transaction for replication (see replication_position.tx); a no-op
                // on a standalone server, which has no position row.
                sqlx::query("UPDATE replication_position SET tx = tx + 1 WHERE id = 1")
                    .execute(&mut *tx)
                    .await?;
                if let Some(device) = device {
                    sqlx::query("UPDATE change_device SET device_id = $1")
                        .bind(device)
                        .execute(&mut *tx)
                        .await?;
                }
                Ok(Self::Sqlite {
                    tx,
                    for_device: device.is_some(),
                })
            }
        }
    }

    pub(crate) fn conn(&mut self) -> Conn<'_> {
        match self {
            Self::Postgres(tx) => Either::Postgres(&mut **tx),
            Self::Sqlite { tx, .. } => Either::Sqlite(&mut **tx),
        }
    }

    pub(crate) async fn commit(self) -> Result<(), DbError> {
        match self {
            Self::Postgres(tx) => tx.commit().await?,
            Self::Sqlite { mut tx, for_device } => {
                if for_device {
                    sqlx::query("UPDATE change_device SET device_id = NULL")
                        .execute(&mut *tx)
                        .await?;
                }
                tx.commit().await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sqlite_refuses_a_database_password() {
        let refused = Backend::connect("sqlite::memory:", Some("secret")).await;
        assert!(matches!(refused, Err(DbError::PasswordForSqlite)));
    }
}
