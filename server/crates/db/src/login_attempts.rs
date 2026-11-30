use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::{Db, DbError, TenantId};

impl Db {
    pub async fn begin_login_attempt(
        &self,
        tenant: TenantId,
        username: &str,
        source: &str,
        memory: Duration,
        block: impl FnOnce(u32) -> Option<Duration>,
    ) -> Result<Result<(), OffsetDateTime>, DbError> {
        let mut tx = self.pg()?.begin().await?;
        sqlx::query(
            "INSERT INTO login_attempts (tenant_id, username, source) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING",
        )
        .bind(tenant)
        .bind(username)
        .bind(source)
        .execute(&mut *tx)
        .await?;
        let (failures, blocked_until, last_failed_at) =
            sqlx::query_as::<_, (i32, Option<OffsetDateTime>, OffsetDateTime)>(
                "SELECT failures, blocked_until, last_failed_at FROM login_attempts \
                 WHERE tenant_id = $1 AND username = $2 AND source = $3 FOR UPDATE",
            )
            .bind(tenant)
            .bind(username)
            .bind(source)
            .fetch_one(&mut *tx)
            .await?;
        let now = OffsetDateTime::now_utc();
        if let Some(until) = blocked_until.filter(|until| *until > now) {
            tx.commit().await?;
            return Ok(Err(until));
        }
        let remembered = if last_failed_at < now - memory {
            0
        } else {
            failures
        };
        let failures = remembered.saturating_add(1);
        let blocked_until = block(failures.unsigned_abs()).map(|wait| now + wait);
        sqlx::query(
            "UPDATE login_attempts SET failures = $4, blocked_until = $5, last_failed_at = $6 \
             WHERE tenant_id = $1 AND username = $2 AND source = $3",
        )
        .bind(tenant)
        .bind(username)
        .bind(source)
        .bind(failures)
        .bind(blocked_until)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Ok(()))
    }

    pub async fn is_device_of_username(
        &self,
        tenant: TenantId,
        username: &str,
        device_id: Uuid,
    ) -> Result<bool, DbError> {
        let known = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM devices d JOIN users u ON u.id = d.user_id \
             WHERE u.tenant_id = $1 AND u.username = $2 AND d.id = $3)",
        )
        .bind(tenant)
        .bind(username)
        .bind(device_id)
        .fetch_one(self.pg()?)
        .await?;
        Ok(known)
    }

    pub async fn clear_login_attempts(
        &self,
        tenant: TenantId,
        username: &str,
        source: &str,
    ) -> Result<(), DbError> {
        sqlx::query(
            "DELETE FROM login_attempts WHERE tenant_id = $1 AND username = $2 AND source = $3",
        )
        .bind(tenant)
        .bind(username)
        .bind(source)
        .execute(self.pg()?)
        .await?;
        Ok(())
    }

    pub async fn take_back_login_attempt(
        &self,
        tenant: TenantId,
        username: &str,
        source: &str,
        block: impl FnOnce(u32) -> Option<Duration>,
    ) -> Result<(), DbError> {
        let mut tx = self.pg()?.begin().await?;
        let row = sqlx::query_as::<_, (i32, Option<OffsetDateTime>, OffsetDateTime)>(
            "SELECT failures, blocked_until, last_failed_at FROM login_attempts \
             WHERE tenant_id = $1 AND username = $2 AND source = $3 FOR UPDATE",
        )
        .bind(tenant)
        .bind(username)
        .bind(source)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((failures, blocked_until, last_failed_at)) = row {
            let failures = (failures - 1).max(0);
            let blocked_until = blocked_until
                .zip(block(failures as u32))
                .map(|(until, wait)| until.min(last_failed_at + wait));
            sqlx::query(
                "UPDATE login_attempts SET failures = $4, blocked_until = $5 \
                 WHERE tenant_id = $1 AND username = $2 AND source = $3",
            )
            .bind(tenant)
            .bind(username)
            .bind(source)
            .bind(failures)
            .bind(blocked_until)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn prune_login_attempts(&self, before: OffsetDateTime) -> Result<u64, DbError> {
        let pruned = sqlx::query(
            "DELETE FROM login_attempts WHERE last_failed_at < $1 \
             AND (blocked_until IS NULL OR blocked_until <= now())",
        )
        .bind(before)
        .execute(self.pg()?)
        .await?;
        Ok(pruned.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;

    const T: TenantId = TenantId::DEFAULT;
    const HOME: &str = "192.0.2.1";
    const ELSEWHERE: &str = "198.51.100.7";
    const DAY: Duration = Duration::days(1);

    fn after_two(failures: u32) -> Option<Duration> {
        (failures >= 2).then_some(Duration::minutes(1))
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn attempts_are_blocked_once_the_policy_says_so(pool: PgPool) {
        let db = Db::from_pool(pool);
        assert_eq!(
            db.begin_login_attempt(T, "alice", HOME, DAY, after_two)
                .await
                .expect("db"),
            Ok(())
        );
        assert_eq!(
            db.begin_login_attempt(T, "alice", HOME, DAY, after_two)
                .await
                .expect("db"),
            Ok(())
        );
        let blocked = db
            .begin_login_attempt(T, "alice", HOME, DAY, after_two)
            .await
            .expect("db");
        assert!(blocked.is_err());
        assert_eq!(
            db.begin_login_attempt(T, "bob", HOME, DAY, after_two)
                .await
                .expect("db"),
            Ok(())
        );
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn tenants_count_the_same_username_apart(pool: PgPool) {
        let db = Db::from_pool(pool);
        let other = crate::tenants::add_test_tenant(&db).await;
        for _ in 0..2 {
            db.begin_login_attempt(T, "admin", HOME, DAY, after_two)
                .await
                .expect("db")
                .expect("free");
        }
        assert!(
            db.begin_login_attempt(T, "admin", HOME, DAY, after_two)
                .await
                .expect("db")
                .is_err()
        );
        assert_eq!(
            db.begin_login_attempt(other, "admin", HOME, DAY, after_two)
                .await
                .expect("db"),
            Ok(())
        );
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn clearing_starts_the_count_again(pool: PgPool) {
        let db = Db::from_pool(pool);
        db.begin_login_attempt(T, "alice", HOME, DAY, |_| None)
            .await
            .expect("db")
            .expect("free");
        db.clear_login_attempts(T, "alice", HOME)
            .await
            .expect("clear");
        let failures = std::cell::Cell::new(0);
        db.begin_login_attempt(T, "alice", HOME, DAY, |count| {
            failures.set(count);
            None
        })
        .await
        .expect("db")
        .expect("free");
        assert_eq!(failures.get(), 1);
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn pruning_keeps_blocked_usernames(pool: PgPool) {
        let db = Db::from_pool(pool);
        db.begin_login_attempt(T, "alice", HOME, DAY, |_| None)
            .await
            .expect("db")
            .expect("free");
        db.begin_login_attempt(T, "bob", HOME, DAY, |_| Some(Duration::hours(1)))
            .await
            .expect("db")
            .expect("free");
        let later = OffsetDateTime::now_utc() + Duration::seconds(1);
        assert_eq!(db.prune_login_attempts(later).await.expect("prune"), 1);
        assert!(
            db.begin_login_attempt(T, "bob", HOME, DAY, |_| None)
                .await
                .expect("db")
                .is_err()
        );
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn a_block_holds_only_for_the_source_that_earned_it(pool: PgPool) {
        let db = Db::from_pool(pool);
        for _ in 0..2 {
            db.begin_login_attempt(T, "alice", ELSEWHERE, DAY, after_two)
                .await
                .expect("db")
                .expect("free");
        }
        assert!(
            db.begin_login_attempt(T, "alice", ELSEWHERE, DAY, after_two)
                .await
                .expect("db")
                .is_err()
        );
        assert_eq!(
            db.begin_login_attempt(T, "alice", HOME, DAY, after_two)
                .await
                .expect("db"),
            Ok(())
        );
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn clearing_one_source_keeps_the_block_of_another(pool: PgPool) {
        let db = Db::from_pool(pool);
        db.begin_login_attempt(T, "alice", ELSEWHERE, DAY, |_| Some(Duration::hours(1)))
            .await
            .expect("db")
            .expect("free");
        db.begin_login_attempt(T, "alice", HOME, DAY, |_| None)
            .await
            .expect("db")
            .expect("free");
        db.clear_login_attempts(T, "alice", HOME)
            .await
            .expect("clear");
        assert!(
            db.begin_login_attempt(T, "alice", ELSEWHERE, DAY, |_| None)
                .await
                .expect("db")
                .is_err()
        );
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn taking_an_attempt_back_leaves_the_ones_before_it(pool: PgPool) {
        let db = Db::from_pool(pool);
        for _ in 0..2 {
            db.begin_login_attempt(T, "alice", HOME, DAY, after_two)
                .await
                .expect("db")
                .expect("free");
        }
        db.take_back_login_attempt(T, "alice", HOME, after_two)
            .await
            .expect("take back");
        let failures = std::cell::Cell::new(0);
        db.begin_login_attempt(T, "alice", HOME, DAY, |count| {
            failures.set(count);
            None
        })
        .await
        .expect("db")
        .expect("the block is taken back too");
        assert_eq!(failures.get(), 2);
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn failures_older_than_the_memory_are_not_counted(pool: PgPool) {
        let db = Db::from_pool(pool);
        db.begin_login_attempt(T, "alice", HOME, DAY, |_| None)
            .await
            .expect("db")
            .expect("free");
        let failures = std::cell::Cell::new(0);
        db.begin_login_attempt(T, "alice", HOME, Duration::seconds(-1), |count| {
            failures.set(count);
            None
        })
        .await
        .expect("db")
        .expect("free");
        assert_eq!(failures.get(), 1);
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn rollback_preserves_a_block_earned_by_overlapping_failures(pool: PgPool) {
        let db = Db::from_pool(pool.clone());
        db.begin_login_attempt(T, "alice", HOME, DAY, after_two)
            .await
            .expect("db")
            .expect("first");
        db.begin_login_attempt(T, "alice", HOME, DAY, after_two)
            .await
            .expect("db")
            .expect("second");
        sqlx::query("UPDATE login_attempts SET blocked_until = now() - interval '1 second'")
            .execute(&pool)
            .await
            .expect("expire initial block");
        db.begin_login_attempt(T, "alice", HOME, DAY, after_two)
            .await
            .expect("db")
            .expect("third");
        db.take_back_login_attempt(T, "alice", HOME, after_two)
            .await
            .expect("undo first");
        assert!(
            db.begin_login_attempt(T, "alice", HOME, DAY, after_two)
                .await
                .expect("db")
                .is_err()
        );
        let failures: i32 =
            sqlx::query_scalar("SELECT failures FROM login_attempts WHERE username = 'alice'")
                .fetch_one(&pool)
                .await
                .expect("count");
        assert_eq!(failures, 2);
    }
}
