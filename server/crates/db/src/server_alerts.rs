//! Alerts for the operator's administrators (docs/todo/disk-health.md, D7). Local to each
//! instance, like the disks they are about.

use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use protocol::{AlertKind, AlertLevel, ServerAlert};

use crate::{Db, DbError, TenantId, UserId, params::DbTime};

macro_rules! alert_columns {
    () => {
        "id, kind, subject, level, message, first_seen, last_seen, last_notified, \
         acknowledged_by, acknowledged_at"
    };
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct StoredAlert {
    pub id: Uuid,
    pub kind: AlertKind,
    pub subject: String,
    pub level: AlertLevel,
    pub message: String,
    pub first_seen: OffsetDateTime,
    pub last_seen: OffsetDateTime,
    pub last_notified: Option<OffsetDateTime>,
    pub acknowledged_by: Option<UserId>,
    pub acknowledged_at: Option<OffsetDateTime>,
}

/// Opens an alert, or updates the open one about the same subject.
#[derive(Clone, Copy, Debug)]
pub struct AlertWrite<'a> {
    pub kind: AlertKind,
    pub subject: &'a str,
    pub level: AlertLevel,
    pub message: &'a str,
    pub at: OffsetDateTime,
    /// The administrators were told now.
    pub notified: bool,
    pub clear_acknowledgement: bool,
}

impl From<StoredAlert> for ServerAlert {
    fn from(stored: StoredAlert) -> Self {
        Self {
            id: stored.id,
            kind: stored.kind,
            subject: stored.subject,
            level: stored.level,
            message: stored.message,
            first_seen: stored.first_seen,
            last_seen: stored.last_seen,
            acknowledged_at: stored.acknowledged_at,
            acknowledged_by: stored.acknowledged_by,
        }
    }
}

impl Db {
    pub async fn open_alerts(&self) -> Result<Vec<StoredAlert>, DbError> {
        let alerts = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, StoredAlert>(concat!(
                "SELECT ",
                alert_columns!(),
                " FROM server_alerts WHERE resolved_at IS NULL ORDER BY first_seen, id"
            ))
            .fetch_all(pool)
            .await
        })?;
        Ok(alerts)
    }

    pub async fn open_alert(
        &self,
        kind: AlertKind,
        subject: &str,
    ) -> Result<Option<StoredAlert>, DbError> {
        let alert = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, StoredAlert>(concat!(
                "SELECT ",
                alert_columns!(),
                " FROM server_alerts WHERE kind = $1 AND subject = $2 AND resolved_at IS NULL"
            ))
            .bind(kind)
            .bind(subject)
            .fetch_optional(pool)
            .await
        })?;
        Ok(alert)
    }

    pub async fn save_alert(&self, write: &AlertWrite<'_>) -> Result<StoredAlert, DbError> {
        if let Some(updated) = self.update_open_alert(write).await? {
            return Ok(updated);
        }
        let at = DbTime::from(write.at);
        let alert = on_backend!(self.backend.writer(), |pool| {
            sqlx::query_as::<_, StoredAlert>(concat!(
                "INSERT INTO server_alerts \
                 (id, kind, subject, level, message, first_seen, last_seen, last_notified) \
                 VALUES ($1, $2, $3, $4, $5, $6, $6, CASE WHEN $7 THEN $6 END) RETURNING ",
                alert_columns!()
            ))
            .bind(Uuid::now_v7())
            .bind(write.kind)
            .bind(write.subject)
            .bind(write.level)
            .bind(write.message)
            .bind(at)
            .bind(write.notified)
            .fetch_one(pool)
            .await
        })?;
        Ok(alert)
    }

    async fn update_open_alert(
        &self,
        write: &AlertWrite<'_>,
    ) -> Result<Option<StoredAlert>, DbError> {
        let alert = on_backend!(self.backend.writer(), |pool| {
            sqlx::query_as::<_, StoredAlert>(concat!(
                "UPDATE server_alerts SET level = $3, message = $4, last_seen = $5, \
                 last_notified = CASE WHEN $6 THEN $5 ELSE last_notified END, \
                 acknowledged_by = CASE WHEN $7 THEN NULL ELSE acknowledged_by END, \
                 acknowledged_at = CASE WHEN $7 THEN NULL ELSE acknowledged_at END \
                 WHERE kind = $1 AND subject = $2 AND resolved_at IS NULL RETURNING ",
                alert_columns!()
            ))
            .bind(write.kind)
            .bind(write.subject)
            .bind(write.level)
            .bind(write.message)
            .bind(DbTime::from(write.at))
            .bind(write.notified)
            .bind(write.clear_acknowledgement)
            .fetch_optional(pool)
            .await
        })?;
        Ok(alert)
    }

    /// Resolves the open alert of `kind` about `subject`; whether there was one.
    pub async fn resolve_alert(
        &self,
        kind: AlertKind,
        subject: &str,
        at: OffsetDateTime,
    ) -> Result<bool, DbError> {
        let resolved = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE server_alerts SET resolved_at = $3 \
             WHERE kind = $1 AND subject = $2 AND resolved_at IS NULL"
        )
        .bind(kind)
        .bind(subject)
        .bind(DbTime::from(at))
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(resolved > 0)
    }

    /// Resolves every open alert about `subject`, such as a disk that was taken out.
    pub async fn resolve_alerts_about(
        &self,
        subject: &str,
        at: OffsetDateTime,
    ) -> Result<u64, DbError> {
        let resolved = on_backend!(self.backend.writer(), |pool| {
            sqlx::query(
            "UPDATE server_alerts SET resolved_at = $2 WHERE subject = $1 AND resolved_at IS NULL"
        )
        .bind(subject)
        .bind(DbTime::from(at))
        .execute(pool)
        .await
        .map(|done| done.rows_affected())
        })?;
        Ok(resolved)
    }

    /// Records that `user` saw an open alert; `None` when no open alert has `id`.
    pub async fn acknowledge_alert(
        &self,
        id: Uuid,
        user: UserId,
        at: OffsetDateTime,
    ) -> Result<Option<StoredAlert>, DbError> {
        let alert = on_backend!(self.backend.writer(), |pool| {
            sqlx::query_as::<_, StoredAlert>(concat!(
                "UPDATE server_alerts SET acknowledged_by = $2, \
                 acknowledged_at = COALESCE(acknowledged_at, $3) \
                 WHERE id = $1 AND resolved_at IS NULL RETURNING ",
                alert_columns!()
            ))
            .bind(id)
            .bind(user)
            .bind(DbTime::from(at))
            .fetch_optional(pool)
            .await
        })?;
        Ok(alert)
    }

    /// The active administrators of the operator's tenant, who are told about the server.
    pub async fn operator_admins(&self) -> Result<Vec<UserId>, DbError> {
        let admins = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_scalar::<_, UserId>(
                "SELECT id FROM users WHERE tenant_id = $1 AND is_admin = $2 \
             AND disabled_at IS NULL AND delete_at IS NULL ORDER BY id",
            )
            .bind(TenantId::DEFAULT)
            .bind(true)
            .fetch_all(pool)
            .await
        })?;
        Ok(admins)
    }
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::*;

    const DISK: &str = "0198c0de-0000-7000-8000-000000000001";

    fn write(level: AlertLevel, at: OffsetDateTime) -> AlertWrite<'static> {
        AlertWrite {
            kind: AlertKind::DiskHealth,
            subject: DISK,
            level,
            message: "The data disk has 8 reallocated sectors.",
            at,
            notified: true,
            clear_acknowledgement: false,
        }
    }

    async fn admin(db: &Db, name: &str) -> UserId {
        let user = db
            .create_user(TenantId::DEFAULT, name, "hash")
            .await
            .expect("user");
        db.set_admin(user.id, true).await.expect("admin");
        user.id
    }

    #[db::test]
    async fn saving_twice_updates_the_open_alert(db: Db) {
        let now = OffsetDateTime::now_utc();
        let first = db
            .save_alert(&write(AlertLevel::Watch, now))
            .await
            .expect("raise");
        let later = now + Duration::hours(6);
        let second = db
            .save_alert(&write(AlertLevel::Replace, later))
            .await
            .expect("update");
        assert_eq!(second.id, first.id);
        assert_eq!(second.level, AlertLevel::Replace);
        assert_eq!(db.open_alerts().await.expect("open").len(), 1);
    }

    #[db::test]
    async fn a_quiet_update_keeps_the_last_notification(db: Db) {
        let now = OffsetDateTime::now_utc();
        db.save_alert(&write(AlertLevel::Watch, now))
            .await
            .expect("raise");
        let quiet = AlertWrite {
            notified: false,
            ..write(AlertLevel::Watch, now + Duration::hours(6))
        };
        let stored = db.save_alert(&quiet).await.expect("update");
        assert_eq!(
            stored.last_notified.map(OffsetDateTime::unix_timestamp),
            Some(now.unix_timestamp())
        );
    }

    #[db::test]
    async fn acknowledging_records_who_and_clearing_removes_it(db: Db) {
        let now = OffsetDateTime::now_utc();
        let admin = admin(&db, "admin").await;
        let alert = db
            .save_alert(&write(AlertLevel::Watch, now))
            .await
            .expect("raise");
        let acknowledged = db
            .acknowledge_alert(alert.id, admin, now)
            .await
            .expect("acknowledge")
            .expect("open");
        assert_eq!(acknowledged.acknowledged_by, Some(admin));
        let escalated = AlertWrite {
            clear_acknowledgement: true,
            ..write(AlertLevel::Failing, now)
        };
        let stored = db.save_alert(&escalated).await.expect("escalate");
        assert_eq!(stored.acknowledged_at, None);
        assert_eq!(stored.acknowledged_by, None);
    }

    #[db::test]
    async fn a_resolved_alert_is_not_open_and_a_new_one_can_follow(db: Db) {
        let now = OffsetDateTime::now_utc();
        let first = db
            .save_alert(&write(AlertLevel::Watch, now))
            .await
            .expect("raise");
        assert!(
            db.resolve_alert(AlertKind::DiskHealth, DISK, now)
                .await
                .expect("resolve")
        );
        assert!(db.open_alerts().await.expect("open").is_empty());
        let again = db
            .save_alert(&write(AlertLevel::Watch, now))
            .await
            .expect("again");
        assert_ne!(again.id, first.id);
    }

    #[db::test]
    async fn resolving_a_subject_resolves_each_kind(db: Db) {
        let now = OffsetDateTime::now_utc();
        db.save_alert(&write(AlertLevel::Watch, now))
            .await
            .expect("health");
        let missing = AlertWrite {
            kind: AlertKind::DiskMissing,
            ..write(AlertLevel::Replace, now)
        };
        db.save_alert(&missing).await.expect("missing");
        assert_eq!(
            db.resolve_alerts_about(DISK, now).await.expect("resolve"),
            2
        );
    }

    #[db::test]
    async fn acknowledging_a_resolved_alert_finds_nothing(db: Db) {
        let now = OffsetDateTime::now_utc();
        let admin = admin(&db, "admin").await;
        let alert = db
            .save_alert(&write(AlertLevel::Watch, now))
            .await
            .expect("raise");
        db.resolve_alert(AlertKind::DiskHealth, DISK, now)
            .await
            .expect("resolve");
        assert_eq!(
            db.acknowledge_alert(alert.id, admin, now)
                .await
                .expect("acknowledge"),
            None
        );
    }

    #[db::test]
    async fn only_active_operator_admins_are_told(db: Db) {
        let admin = admin(&db, "admin").await;
        let disabled = self::admin(&db, "former").await;
        db.create_user(TenantId::DEFAULT, "member", "hash")
            .await
            .expect("member");
        let other = crate::tenants::add_test_tenant(&db).await;
        let elsewhere = db.create_user(other, "boss", "hash").await.expect("boss");
        db.set_admin(elsewhere.id, true).await.expect("admin");
        db.set_disabled(disabled, true).await.expect("disable");
        assert_eq!(db.operator_admins().await.expect("admins"), vec![admin]);
    }
}
