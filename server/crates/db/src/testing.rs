use std::{
    future::Future,
    sync::{Condvar, Mutex, PoisonError},
};

use sqlx::{
    PgPool,
    postgres::PgPoolOptions,
    testing::{TestArgs, TestFn, TestTermination},
};

use crate::{Db, DbError, backend::POSTGRES_MIGRATOR};

mod rows;

pub use rows::{
    CountedTable, accept_new_devices, add_tenant, backdate_authentication,
    backdate_refresh_token_revocations, backdate_second_factor, backdate_session_authentication,
    backdate_session_second_factor, copy_password, count_rows, end_login_blocks, expire_sessions,
    expire_share, expire_transfers, link_identity, login_failures, refuse_new_devices,
    remove_password, session_auth_methods,
};

const UNREACHABLE_DATABASE_URL: &str = "postgres://unused:unused@localhost/unused";

const SQLX_SHARED_CONNECTIONS_PER_PROCESS: usize = 20;
const SQLX_CONNECTIONS_PER_TEST: usize = 5;
const CONCURRENT_POSTGRES_TESTS: usize =
    SQLX_SHARED_CONNECTIONS_PER_PROCESS / SQLX_CONNECTIONS_PER_TEST;

static POSTGRES_TEST_SLOTS: TestSlots = TestSlots::new(CONCURRENT_POSTGRES_TESTS);

struct TestSlots {
    free: Mutex<usize>,
    released: Condvar,
}

impl TestSlots {
    const fn new(count: usize) -> Self {
        Self {
            free: Mutex::new(count),
            released: Condvar::new(),
        }
    }

    fn take(&self) -> TestSlot<'_> {
        let free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        let mut free = self
            .released
            .wait_while(free, |free| *free == 0)
            .unwrap_or_else(PoisonError::into_inner);
        *free -= 1;
        TestSlot { slots: self }
    }

    fn give_back(&self) {
        *self.free.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.released.notify_one();
    }
}

struct TestSlot<'a> {
    slots: &'a TestSlots,
}

impl Drop for TestSlot<'_> {
    fn drop(&mut self) {
        self.slots.give_back();
    }
}

#[doc(hidden)]
pub fn run_on_postgres<Fut>(test_path: &'static str, test: fn(PgPool) -> Fut) -> Fut::Output
where
    Fut: Future,
    Fut::Output: TestTermination,
{
    let _slot = POSTGRES_TEST_SLOTS.take();
    let mut args = TestArgs::new(test_path);
    args.migrator(&POSTGRES_MIGRATOR);
    test.run_test(args)
}

#[doc(hidden)]
pub fn postgres_db(pool: PgPool) -> Db {
    Db::from_pool(pool)
}

pub async fn unreachable_db() -> Result<Db, DbError> {
    let pool = PgPoolOptions::new().connect_lazy(UNREACHABLE_DATABASE_URL)?;
    pool.close().await;
    Ok(Db::from_pool(pool))
}

#[doc(hidden)]
pub fn run_on_sqlite<Fut>(test: fn(Db) -> Fut) -> Fut::Output
where
    Fut: Future,
{
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime")
        .block_on(async {
            let (db, _dir) = sqlite_db().await;
            test(db).await
        })
}

/// A fresh, migrated SQLite database in a temporary directory, which lives as long as the
/// returned directory.
pub async fn sqlite_db() -> (Db, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let url = format!("sqlite://{}", dir.path().join("homespace.db").display());
    let db = Db::connect(&url).await.expect("sqlite");
    db.migrate().await.expect("migrate");
    (db, dir)
}
