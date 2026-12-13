use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use db::{CollectorRecord, DiskCheck, StoredDisk};
use disk_health::{
    Assessment, CollectedDisk, CollectorReport, Metrics, Observed, Reading, Sample, assess, codes,
    disk_label, finding_message, health_message, parse_reading, unreadable,
};
use protocol::{AlertKind, AlertLevel, DiskHealth, DiskKind, DiskReading, FindingLevel};

use crate::alerting::Check;
use crate::{Monitor, MonitorError};

/// Covers every window the rules compare against (30 days) with a check to spare.
const HISTORY_FOR_ASSESSMENT: Duration = Duration::days(31);
const NANOS_PER_MICRO: u32 = 1_000;

/// One disk of a report, with the report it came in.
struct Reported<'a> {
    report: &'a CollectorReport,
    disk: &'a CollectedDisk,
}

impl Monitor {
    /// Stores a collector report and raises or resolves the alerts it calls for. A report that is
    /// not newer than the last one is ignored; returns whether this one was taken.
    pub async fn ingest(
        &self,
        report: &CollectorReport,
        now: OffsetDateTime,
    ) -> Result<bool, MonitorError> {
        if !self.is_newer(report).await? {
            return Ok(false);
        }
        let mut reported = Vec::with_capacity(report.disks.len());
        for disk in &report.disks {
            reported.push(self.ingest_disk(&Reported { report, disk }, now).await?);
        }
        self.check_missing(&report.host, &reported, now).await?;
        self.db
            .save_disk_collector(&CollectorRecord {
                host: report.host.clone(),
                collected_at: report.collected_at,
                received_at: now,
                collector_version: report.collector_version.clone(),
                smartctl_version: report.smartctl_version.clone(),
            })
            .await?;
        self.check(now).await?;
        Ok(true)
    }

    async fn is_newer(&self, report: &CollectorReport) -> Result<bool, MonitorError> {
        let last = self.db.disk_collector().await?;
        let collected_at = to_stored_precision(report.collected_at);
        Ok(last.is_none_or(|last| collected_at > last.collected_at))
    }

    async fn ingest_disk(
        &self,
        reported: &Reported<'_>,
        now: OffsetDateTime,
    ) -> Result<Uuid, MonitorError> {
        let previous = self.db.disk_by_identity(&reported.disk.identity).await?;
        match (reported.disk.status, &reported.disk.smartctl, previous) {
            (DiskReading::Ok, Some(smartctl), previous) => {
                let reading = parse_reading(smartctl, reported.disk.smartctl_exit);
                let report_json = smartctl.to_string();
                self.ingest_reading(reported, &reading, &report_json, previous.as_ref(), now)
                    .await
            }
            (DiskReading::Standby, _, Some(previous)) => {
                self.ingest_standby(reported, &previous).await
            }
            (status, _, previous) => {
                let assessment = unreadable(status, reported.disk.message.as_deref());
                self.save_unreadable(reported, &assessment, previous.as_ref())
                    .await
            }
        }
    }

    async fn ingest_reading(
        &self,
        reported: &Reported<'_>,
        reading: &Reading,
        report_json: &str,
        previous: Option<&StoredDisk>,
        now: OffsetDateTime,
    ) -> Result<Uuid, MonitorError> {
        let collected_at = reported.report.collected_at;
        let history = match previous {
            Some(previous) => self.history(previous.disk.id, collected_at).await?,
            None => Vec::new(),
        };
        let assessment = assess(reading, &history, collected_at);
        let id = self
            .db
            .save_disk_check(&DiskCheck {
                kind: reading.kind,
                model: reading.model.as_deref(),
                serial: reading.serial.as_deref(),
                firmware: reading.firmware.as_deref(),
                capacity_bytes: reading.capacity_bytes,
                health: assessment.health,
                findings: &assessment.findings,
                reading: DiskReading::Ok,
                power_on_hours: reading.metrics.power_on_hours,
                temperature_c: reading.metrics.temperature_c,
                last_report: Some(report_json),
                ..reported.check()
            })
            .await?;
        self.db
            .add_disk_sample(id, &reading.metrics.to_sample(collected_at))
            .await?;
        let label = disk_label(
            &reported.disk.roles,
            reading.model.as_deref(),
            reading.capacity_bytes,
        );
        let change = MetricsChange {
            latest: &reading.metrics,
            previous: history.last().map(|sample| &sample.metrics),
        };
        self.update_disk_alerts(id, reported, &label, &assessment, &change, now)
            .await?;
        Ok(id)
    }

    /// A sleeping disk was not woken: it keeps what its last check found.
    async fn ingest_standby(
        &self,
        reported: &Reported<'_>,
        previous: &StoredDisk,
    ) -> Result<Uuid, MonitorError> {
        let disk = &previous.disk;
        let id = self
            .db
            .save_disk_check(&DiskCheck {
                kind: disk.kind,
                model: disk.model.as_deref(),
                serial: disk.serial.as_deref(),
                firmware: disk.firmware.as_deref(),
                capacity_bytes: disk.capacity_bytes,
                health: disk.health,
                findings: &disk.findings,
                power_on_hours: disk.power_on_hours,
                temperature_c: disk.temperature_c,
                ..reported.check()
            })
            .await?;
        Ok(id)
    }

    /// No SMART data: the health is unknown, but an alert from earlier checks stays open, since
    /// a disk that stops answering is no reason to call it recovered.
    async fn save_unreadable(
        &self,
        reported: &Reported<'_>,
        assessment: &Assessment,
        previous: Option<&StoredDisk>,
    ) -> Result<Uuid, MonitorError> {
        let disk = previous.map(|previous| &previous.disk);
        let id = self
            .db
            .save_disk_check(&DiskCheck {
                kind: disk.map_or(DiskKind::Unknown, |disk| disk.kind),
                model: disk.and_then(|disk| disk.model.as_deref()),
                serial: disk.and_then(|disk| disk.serial.as_deref()),
                firmware: disk.and_then(|disk| disk.firmware.as_deref()),
                capacity_bytes: disk.and_then(|disk| disk.capacity_bytes),
                health: assessment.health,
                findings: &assessment.findings,
                ..reported.check()
            })
            .await?;
        Ok(id)
    }

    async fn history(
        &self,
        disk: Uuid,
        collected_at: OffsetDateTime,
    ) -> Result<Vec<Sample>, MonitorError> {
        let samples = self
            .db
            .disk_samples(disk, collected_at - HISTORY_FOR_ASSESSMENT)
            .await?;
        Ok(samples
            .iter()
            .filter(|sample| sample.taken_at < collected_at)
            .map(|sample| Sample {
                taken_at: sample.taken_at,
                metrics: Metrics::from(sample),
            })
            .collect())
    }

    async fn update_disk_alerts(
        &self,
        id: Uuid,
        reported: &Reported<'_>,
        label: &str,
        assessment: &Assessment,
        change: &MetricsChange<'_>,
        now: OffsetDateTime,
    ) -> Result<(), MonitorError> {
        let subject = id.to_string();
        let watch_stays_in_apps = reported.disk.roles.is_empty();
        let message = health_message(label, assessment);
        let health = Check {
            kind: AlertKind::DiskHealth,
            subject: &subject,
            observed: alert_level(assessment.health).map(|level| Observed {
                level,
                got_worse: change.grew(Metrics::damage_grew_since),
            }),
            message: &message,
            watch_stays_in_apps,
        };
        self.update_alert(&health, now).await?;
        let connection = assessment
            .findings
            .iter()
            .find(|finding| finding.code == codes::CONNECTION);
        let message =
            connection.map_or_else(String::new, |finding| finding_message(label, finding));
        let connection = Check {
            kind: AlertKind::DiskConnection,
            subject: &subject,
            observed: connection
                .and_then(|finding| finding_alert_level(finding.level))
                .map(|level| Observed {
                    level,
                    got_worse: change.grew(Metrics::crc_grew_since),
                }),
            message: &message,
            watch_stays_in_apps,
        };
        self.update_alert(&connection, now).await
    }

    /// A disk the server uses that the collector did not find raises an alert until it is back
    /// or marked as removed.
    async fn check_missing(
        &self,
        host: &str,
        reported: &[Uuid],
        now: OffsetDateTime,
    ) -> Result<(), MonitorError> {
        for stored in self.db.disks().await? {
            let disk = &stored.disk;
            if disk.host != host || disk.roles.is_empty() {
                continue;
            }
            let missing = !reported.contains(&disk.id);
            let label = disk_label(&disk.roles, disk.model.as_deref(), disk.capacity_bytes);
            let message = format!(
                "{label} was not found by the last disk check. If you took it out, mark it as \
                 removed on the administration page."
            );
            let subject = disk.id.to_string();
            let check = Check {
                kind: AlertKind::DiskMissing,
                subject: &subject,
                observed: missing.then_some(Observed {
                    level: AlertLevel::Replace,
                    got_worse: false,
                }),
                message: &message,
                watch_stays_in_apps: false,
            };
            self.update_alert(&check, now).await?;
        }
        Ok(())
    }
}

impl<'a> Reported<'a> {
    /// The parts of a check every kind of reading shares.
    fn check(&self) -> DiskCheck<'a> {
        DiskCheck {
            identity: &self.disk.identity,
            host: &self.report.host,
            kind: DiskKind::Unknown,
            model: None,
            serial: None,
            firmware: None,
            capacity_bytes: None,
            roles: &self.disk.roles,
            device: Some(&self.disk.device),
            health: DiskHealth::Unknown,
            findings: &[],
            reading: self.disk.status,
            reading_message: self.disk.message.as_deref(),
            power_on_hours: None,
            temperature_c: None,
            last_report: None,
            at: self.report.collected_at,
        }
    }
}

struct MetricsChange<'a> {
    latest: &'a Metrics,
    previous: Option<&'a Metrics>,
}

impl MetricsChange<'_> {
    fn grew(&self, grew_since: fn(&Metrics, &Metrics) -> bool) -> bool {
        self.previous
            .is_some_and(|previous| grew_since(self.latest, previous))
    }
}

/// The database keeps microseconds, so the same report read again must compare equal.
fn to_stored_precision(at: OffsetDateTime) -> OffsetDateTime {
    let whole_micros = at.nanosecond() - at.nanosecond() % NANOS_PER_MICRO;
    at.replace_nanosecond(whole_micros).unwrap_or(at)
}

fn alert_level(health: DiskHealth) -> Option<AlertLevel> {
    match health {
        DiskHealth::Ok | DiskHealth::Unknown => None,
        DiskHealth::Watch => Some(AlertLevel::Watch),
        DiskHealth::Replace => Some(AlertLevel::Replace),
        DiskHealth::Failing => Some(AlertLevel::Failing),
    }
}

fn finding_alert_level(level: FindingLevel) -> Option<AlertLevel> {
    match level {
        FindingLevel::Info => None,
        FindingLevel::Watch => Some(AlertLevel::Watch),
        FindingLevel::Replace => Some(AlertLevel::Replace),
        FindingLevel::Failing => Some(AlertLevel::Failing),
    }
}
