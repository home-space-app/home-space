use std::future::Future;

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

#[doc(hidden)]
pub fn run_on_postgres<Fut>(test_path: &'static str, test: fn(PgPool) -> Fut) -> Fut::Output
where
    Fut: Future,
    Fut::Output: TestTermination,
{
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

#[cfg(test)]
pub(crate) async fn sqlite_db() -> (Db, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let url = format!("sqlite://{}", dir.path().join("homespace.db").display());
    let db = Db::connect(&url).await.expect("sqlite");
    db.migrate().await.expect("migrate");
    (db, dir)
}

#[cfg(test)]
macro_rules! on_both_backends {
    ($($case:ident),+ $(,)?) => {
        mod postgres {
            $(
                #[sqlx::test(migrations = "../../migrations/postgres")]
                async fn $case(pool: sqlx::PgPool) {
                    super::$case($crate::Db::from_pool(pool)).await;
                }
            )+
        }

        mod sqlite {
            $(
                #[tokio::test]
                async fn $case() {
                    let (db, _dir) = $crate::testing::sqlite_db().await;
                    super::$case(db).await;
                }
            )+
        }
    };
}
