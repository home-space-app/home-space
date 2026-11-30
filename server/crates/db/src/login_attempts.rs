use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::{Db, DbError, TenantId, params::DbTime};

macro_rules! attempt_for_update {
    (postgres) => {
        concat!(attempt_for_update!(sqlite), " FOR UPDATE")
    };
    (sqlite) => {
        "SELECT failures, blocked_until, last_failed_at FROM login_attempts \
         WHERE tenant_id = $1 AND username = $2 AND source = $3"
    };
}

impl Db {
    pub async fn begin_login_attempt(
        &self,
        tenant: TenantId,
        username: &str,
        source: &str,
        memory: Duration,
        block: impl FnOnce(u32) -> Option<Duration>,
    ) -> Result<Result<(), OffsetDateTime>, DbError> {
        let mut tx = self.begin().await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO login_attempts (tenant_id, username, source) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING",
        )
        .bind(tenant)
        .bind(username)
        .bind(source)
        .execute(conn)
        .await
        .map(drop))?;
        let (failures, blocked_until, last_failed_at) = on_backend!(
            tx.conn(),
            postgres: attempt_for_update!(postgres),
            sqlite: attempt_for_update!(sqlite),
            |conn, sql| sqlx::query_as::<_, (i32, Option<OffsetDateTime>, OffsetDateTime)>(sql)
                .bind(tenant)
                .bind(username)
                .bind(source)
                .fetch_one(conn)
                .await
        )?;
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
        on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE login_attempts SET failures = $4, blocked_until = $5, last_failed_at = $6 \
             WHERE tenant_id = $1 AND username = $2 AND source = $3",
        )
        .bind(tenant)
        .bind(username)
        .bind(source)
        .bind(failures)
        .bind(blocked_until.map(DbTime))
        .bind(DbTime(now))
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        Ok(Ok(()))
    }

    pub async fn is_device_of_username(
        &self,
        tenant: TenantId,
        username: &str,
        device_id: Uuid,
    ) -> Result<bool, DbError> {
        let known = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM devices d JOIN users u ON u.id = d.user_id \
             WHERE u.tenant_id = $1 AND u.username = $2 AND d.id = $3)",
        )
        .bind(tenant)
        .bind(username)
        .bind(device_id)
        .fetch_one(pool)
        .await)?;
        Ok(known)
    }

    pub async fn clear_login_attempts(
        &self,
        tenant: TenantId,
        username: &str,
        source: &str,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM login_attempts WHERE tenant_id = $1 AND username = $2 AND source = $3",
        )
        .bind(tenant)
        .bind(username)
        .bind(source)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn take_back_login_attempt(
        &self,
        tenant: TenantId,
        username: &str,
        source: &str,
        block: impl FnOnce(u32) -> Option<Duration>,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        let row = on_backend!(
            tx.conn(),
            postgres: attempt_for_update!(postgres),
            sqlite: attempt_for_update!(sqlite),
            |conn, sql| sqlx::query_as::<_, (i32, Option<OffsetDateTime>, OffsetDateTime)>(sql)
                .bind(tenant)
                .bind(username)
                .bind(source)
                .fetch_optional(conn)
                .await
        )?;
        if let Some((failures, blocked_until, last_failed_at)) = row {
            let failures = (failures - 1).max(0);
            let blocked_until = blocked_until
                .zip(block(failures as u32))
                .map(|(until, wait)| until.min(last_failed_at + wait));
            on_backend!(tx.conn(), |conn| sqlx::query(
                "UPDATE login_attempts SET failures = $4, blocked_until = $5 \
                 WHERE tenant_id = $1 AND username = $2 AND source = $3",
            )
            .bind(tenant)
            .bind(username)
            .bind(source)
            .bind(failures)
            .bind(blocked_until.map(DbTime))
            .execute(conn)
            .await
            .map(drop))?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn prune_login_attempts(&self, before: OffsetDateTime) -> Result<u64, DbError> {
        let pruned = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM login_attempts WHERE last_failed_at < $1 \
             AND (blocked_until IS NULL OR blocked_until <= $2)",
        )
        .bind(DbTime(before))
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(pruned)
    }
}

#[cfg(test)]
mod tests {
    use time::OffsetDateTime;

    use super::*;
    use crate::params::DbTime;

    const T: TenantId = TenantId::DEFAULT;
    const HOME: &str = "192.0.2.1";
    const ELSEWHERE: &str = "198.51.100.7";
    const DAY: Duration = Duration::days(1);

    fn after_two(failures: u32) -> Option<Duration> {
        (failures >= 2).then_some(Duration::minutes(1))
    }

    #[db::test]
    async fn attempts_are_blocked_once_the_policy_says_so(db: Db) {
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

    #[db::test]
    async fn tenants_count_the_same_username_apart(db: Db) {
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

    #[db::test]
    async fn clearing_starts_the_count_again(db: Db) {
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

    #[db::test]
    async fn pruning_keeps_blocked_usernames(db: Db) {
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

    #[db::test]
    async fn a_block_holds_only_for_the_source_that_earned_it(db: Db) {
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

    #[db::test]
    async fn clearing_one_source_keeps_the_block_of_another(db: Db) {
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

    #[db::test]
    async fn taking_an_attempt_back_leaves_the_ones_before_it(db: Db) {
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

    #[db::test]
    async fn failures_older_than_the_memory_are_not_counted(db: Db) {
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

    #[db::test]
    async fn rollback_preserves_a_block_earned_by_overlapping_failures(db: Db) {
        db.begin_login_attempt(T, "alice", HOME, DAY, after_two)
            .await
            .expect("db")
            .expect("first");
        db.begin_login_attempt(T, "alice", HOME, DAY, after_two)
            .await
            .expect("db")
            .expect("second");
        let a_second_ago = DbTime(OffsetDateTime::now_utc() - time::Duration::seconds(1));
        on_backend!(db.backend.writer(), |pool| sqlx::query(
            "UPDATE login_attempts SET blocked_until = $1"
        )
        .bind(a_second_ago)
        .execute(pool)
        .await
        .map(drop))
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
        let failures = on_backend!(db.backend.reader(), |pool| sqlx::query_scalar::<_, i32>(
            "SELECT failures FROM login_attempts WHERE username = 'alice'"
        )
        .fetch_one(pool)
        .await)
        .expect("count");
        assert_eq!(failures, 2);
    }
}
