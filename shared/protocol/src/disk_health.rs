use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::UserId;

/// How a disk is doing, from the administrator's point of view, ordered from best to worst.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
#[serde(rename_all = "snake_case")]
pub enum DiskHealth {
    Ok,
    /// No SMART data: an unsupported bridge, a read error, or nothing collected yet.
    Unknown,
    /// An early sign; many disks live for years like this.
    Watch,
    /// The disk is degrading: plan a replacement.
    Replace,
    /// The disk says it is failing, or errors grow fast: back up now.
    Failing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
#[serde(rename_all = "snake_case")]
pub enum DiskKind {
    AtaHdd,
    AtaSsd,
    Nvme,
    Scsi,
    Unknown,
}

/// What a disk holds for this server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskRole {
    Data,
    Database,
    System,
}

/// What the collector got from the disk at its last check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
#[serde(rename_all = "snake_case")]
pub enum DiskReading {
    Ok,
    /// The disk was asleep and was not woken; its health is from an earlier check.
    Standby,
    /// The disk or its USB bridge does not answer SMART commands.
    Unsupported,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingLevel {
    Info,
    Watch,
    Replace,
    Failing,
}

/// One thing the assessment noticed, in plain words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub level: FindingLevel,
    /// Stable identifier of the rule, such as `reallocated_sectors`.
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    pub id: Uuid,
    pub host: String,
    pub kind: DiskKind,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub firmware: Option<String>,
    pub capacity_bytes: Option<u64>,
    pub roles: Vec<DiskRole>,
    /// The device path at the last check, such as `/dev/sda`; it can change when a USB disk is
    /// plugged in again.
    pub device: Option<String>,
    pub health: DiskHealth,
    pub findings: Vec<Finding>,
    pub reading: DiskReading,
    /// Why the last check got no data, in the collector's words.
    pub reading_message: Option<String>,
    pub power_on_hours: Option<u64>,
    pub temperature_c: Option<i32>,
    #[serde(with = "time::serde::rfc3339")]
    pub first_seen: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub last_seen: OffsetDateTime,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub retired_at: Option<OffsetDateTime>,
}

/// Whether disk health reports arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectorState {
    /// The server has no drop directory: `homespace-ctl disks setup` has not been run.
    NotSetUp,
    /// The drop directory exists but no report has arrived yet.
    Waiting,
    Current,
    /// Reports stopped arriving: the collector may have stopped.
    Stale,
}

/// The collector's last report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskCollector {
    pub host: String,
    #[serde(with = "time::serde::rfc3339")]
    pub collected_at: OffsetDateTime,
    pub collector_version: String,
    pub smartctl_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisksOverview {
    pub state: CollectorState,
    pub collector: Option<DiskCollector>,
    pub disks: Vec<Disk>,
}

/// The worst disk and whether reports arrive, for the server status page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskHealthSummary {
    pub worst: Option<DiskHealth>,
    pub state: CollectorState,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub last_report_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskSamplesQuery {
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub since: Option<OffsetDateTime>,
}

/// The counters of one check, for history charts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskSample {
    #[serde(with = "time::serde::rfc3339")]
    pub taken_at: OffsetDateTime,
    pub power_on_hours: Option<u64>,
    pub temperature_c: Option<i32>,
    pub reallocated: Option<u64>,
    pub pending: Option<u64>,
    pub offline_uncorrectable: Option<u64>,
    pub reported_uncorrect: Option<u64>,
    pub crc_errors: Option<u64>,
    pub spin_retry: Option<u64>,
    pub program_erase_failures: Option<u64>,
    pub media_errors: Option<u64>,
    pub error_log_entries: Option<u64>,
    pub unsafe_shutdowns: Option<u64>,
    pub percentage_used: Option<u8>,
    pub available_spare: Option<u8>,
    pub bytes_written: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateDisk {
    /// Marks a disk that was taken out of the server: its alerts are resolved and it is hidden.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    DiskHealth,
    DiskMissing,
    HealthStale,
    DiskConnection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "snake_case")
)]
#[serde(rename_all = "snake_case")]
pub enum AlertLevel {
    Watch,
    Replace,
    Failing,
}

/// Something about the server the administrators should know.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerAlert {
    pub id: Uuid,
    pub kind: AlertKind,
    /// The disk's id for disk alerts, `collector` for the collector.
    pub subject: String,
    pub level: AlertLevel,
    pub message: String,
    #[serde(with = "time::serde::rfc3339")]
    pub first_seen: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub last_seen: OffsetDateTime,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub acknowledged_at: Option<OffsetDateTime>,
    #[serde(default)]
    pub acknowledged_by: Option<UserId>,
}

impl ServerAlert {
    /// Unacknowledged and serious enough for a banner on every page.
    pub fn needs_attention(&self) -> bool {
        self.acknowledged_at.is_none() && self.level >= AlertLevel::Replace
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelResult {
    pub channel: String,
    pub error: Option<String>,
}

/// What sending a test notification through every configured channel did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertTestResult {
    pub channels: Vec<ChannelResult>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(level: AlertLevel, acknowledged: bool) -> ServerAlert {
        ServerAlert {
            id: Uuid::nil(),
            kind: AlertKind::DiskHealth,
            subject: "disk".to_owned(),
            level,
            message: String::new(),
            first_seen: OffsetDateTime::UNIX_EPOCH,
            last_seen: OffsetDateTime::UNIX_EPOCH,
            acknowledged_at: acknowledged.then_some(OffsetDateTime::UNIX_EPOCH),
            acknowledged_by: None,
        }
    }

    #[test]
    fn health_is_ordered_from_best_to_worst() {
        assert!(DiskHealth::Ok < DiskHealth::Unknown);
        assert!(DiskHealth::Unknown < DiskHealth::Watch);
        assert!(DiskHealth::Replace < DiskHealth::Failing);
    }

    #[test]
    fn an_unacknowledged_replace_alert_needs_attention() {
        assert!(alert(AlertLevel::Replace, false).needs_attention());
        assert!(alert(AlertLevel::Failing, false).needs_attention());
    }

    #[test]
    fn watch_or_acknowledged_alerts_need_no_banner() {
        assert!(!alert(AlertLevel::Watch, false).needs_attention());
        assert!(!alert(AlertLevel::Failing, true).needs_attention());
    }

    #[test]
    fn kinds_use_snake_case_on_the_wire() {
        assert_eq!(
            serde_json::to_string(&AlertKind::HealthStale).expect("json"),
            r#""health_stale""#
        );
        assert_eq!(
            serde_json::to_string(&CollectorState::NotSetUp).expect("json"),
            r#""not_set_up""#
        );
    }
}
