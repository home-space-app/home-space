use tempfile::TempDir;

use crate::Db;

pub(crate) async fn sqlite_db() -> (Db, TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let url = format!("sqlite://{}", dir.path().join("homespace.db").display());
    let db = Db::connect(&url).await.expect("sqlite");
    db.migrate().await.expect("migrate");
    (db, dir)
}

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
