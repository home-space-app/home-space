use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use db::{CollectorRecord, StoredDisk, UserId};
use protocol::{
    AlertTestResult, Disk, DiskCollector, DiskHealthSummary, DiskSample, DisksOverview, ServerAlert,
};

use crate::{Monitor, MonitorError};

/// What the trend chart shows when the client asks for no particular span.
const DEFAULT_SAMPLE_SPAN: Duration = Duration::days(365);
/// Older samples keep one a day.
const DAILY_SAMPLES_AFTER: Duration = Duration::days(90);
const SAMPLES_KEPT_FOR: Duration = Duration::days(3 * 365);

impl Monitor {
    pub async fn overview(&self, now: OffsetDateTime) -> Result<DisksOverview, MonitorError> {
        let collector = self.db.disk_collector().await?;
        Ok(DisksOverview {
            state: self.collector_state(collector.as_ref(), now).await,
            disks: self.current_disks().await?,
            collector: collector.map(DiskCollector::from_record),
        })
    }

    pub async fn disk(&self, disk: Uuid) -> Result<Disk, MonitorError> {
        Ok(self.existing_disk(disk).await?.disk)
    }

    /// The administration page's one-line status of the disks.
    pub async fn summary(&self, now: OffsetDateTime) -> Result<DiskHealthSummary, MonitorError> {
        let collector = self.db.disk_collector().await?;
        let disks = self.current_disks().await?;
        Ok(DiskHealthSummary {
            worst: disks.iter().map(|disk| disk.health).max(),
            state: self.collector_state(collector.as_ref(), now).await,
            last_report_at: collector.map(|collector| collector.collected_at),
        })
    }

    pub async fn samples(
        &self,
        disk: Uuid,
        since: Option<OffsetDateTime>,
        now: OffsetDateTime,
    ) -> Result<Vec<DiskSample>, MonitorError> {
        self.existing_disk(disk).await?;
        let since = since.unwrap_or(now - DEFAULT_SAMPLE_SPAN);
        Ok(self.db.disk_samples(disk, since).await?)
    }

    /// smartctl's JSON of the disk's latest check that had data.
    pub async fn report(&self, disk: Uuid) -> Result<serde_json::Value, MonitorError> {
        self.existing_disk(disk).await?;
        let report = self
            .db
            .disk_report(disk)
            .await?
            .ok_or(MonitorError::NotFound)?;
        serde_json::from_str(&report).map_err(MonitorError::StoredReport)
    }

    /// Marks a disk as taken out of the server, which resolves its alerts, or takes the mark back.
    pub async fn set_retired(
        &self,
        disk: Uuid,
        retired: bool,
        now: OffsetDateTime,
    ) -> Result<Disk, MonitorError> {
        let updated = if retired {
            let retired = self.db.retire_disk(disk, now).await?;
            if self.db.resolve_alerts_about(&disk.to_string(), now).await? > 0 {
                self.publish_alerts_changed().await?;
            }
            retired
        } else {
            self.db.restore_disk(disk).await?
        };
        updated
            .map(|stored| stored.disk)
            .ok_or(MonitorError::NotFound)
    }

    pub async fn alerts(&self) -> Result<Vec<ServerAlert>, MonitorError> {
        let alerts = self.db.open_alerts().await?;
        Ok(alerts.into_iter().map(ServerAlert::from).collect())
    }

    pub async fn acknowledge(
        &self,
        alert: Uuid,
        by: UserId,
        now: OffsetDateTime,
    ) -> Result<ServerAlert, MonitorError> {
        let acknowledged = self
            .db
            .acknowledge_alert(alert, by, now)
            .await?
            .ok_or(MonitorError::NotFound)?;
        self.publish_alerts_changed().await?;
        Ok(acknowledged.into())
    }

    /// Sends a test through every configured channel and says how each went.
    pub async fn send_test(&self) -> AlertTestResult {
        AlertTestResult {
            channels: self.notifier.send_test().await,
        }
    }

    /// Keeps the history small: one sample a day after 90 days, nothing after three years.
    pub async fn thin_history(&self, now: OffsetDateTime) -> Result<u64, MonitorError> {
        Ok(self
            .db
            .thin_disk_samples(now - DAILY_SAMPLES_AFTER, now - SAMPLES_KEPT_FOR)
            .await?)
    }

    async fn current_disks(&self) -> Result<Vec<Disk>, MonitorError> {
        let disks = self.db.disks().await?;
        Ok(disks.into_iter().map(|stored| stored.disk).collect())
    }

    async fn existing_disk(&self, disk: Uuid) -> Result<StoredDisk, MonitorError> {
        self.db.disk(disk).await?.ok_or(MonitorError::NotFound)
    }
}

trait FromRecord {
    fn from_record(record: CollectorRecord) -> Self;
}

impl FromRecord for DiskCollector {
    fn from_record(record: CollectorRecord) -> Self {
        Self {
            host: record.host,
            collected_at: record.collected_at,
            collector_version: record.collector_version,
            smartctl_version: record.smartctl_version,
        }
    }
}
