use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use protocol::{DiskReading, DiskRole};

/// The file the collector writes into the drop directory.
pub const REPORT_FILE: &str = "disks.json";
/// The report format this crate writes and reads.
pub const REPORT_FORMAT: u32 = 1;

/// What `homespace-ctl disks collect` found on the host, as written to [`REPORT_FILE`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CollectorReport {
    pub format: u32,
    #[serde(with = "time::serde::rfc3339")]
    pub collected_at: OffsetDateTime,
    pub host: String,
    pub collector_version: String,
    pub smartctl_version: Option<String>,
    pub disks: Vec<CollectedDisk>,
}

/// One disk as the collector saw it, with smartctl's JSON passed on unchanged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CollectedDisk {
    /// The disk's lasting name: its WWN, or model and serial (see [`crate::identity`]).
    pub identity: String,
    pub device: String,
    pub roles: Vec<DiskRole>,
    pub status: DiskReading,
    pub message: Option<String>,
    pub smartctl_exit: Option<i32>,
    pub smartctl: Option<serde_json::Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error("not a disk health report: {0}")]
    Json(#[from] serde_json::Error),
    #[error("disk health report format {found} is newer than this version reads ({REPORT_FORMAT})")]
    UnsupportedFormat { found: u32 },
}

impl CollectorReport {
    /// Reads a report, refusing a format newer than [`REPORT_FORMAT`].
    pub fn parse(text: &str) -> Result<Self, ReportError> {
        let report: Self = serde_json::from_str(text)?;
        if report.format > REPORT_FORMAT {
            return Err(ReportError::UnsupportedFormat {
                found: report.format,
            });
        }
        Ok(report)
    }

    pub fn to_json(&self) -> Result<String, ReportError> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(format: u32) -> CollectorReport {
        CollectorReport {
            format,
            collected_at: OffsetDateTime::UNIX_EPOCH,
            host: "pi".to_owned(),
            collector_version: "0.15.2".to_owned(),
            smartctl_version: Some("7.3".to_owned()),
            disks: vec![CollectedDisk {
                identity: "wwn:5000c500a1b2c3d4".to_owned(),
                device: "/dev/sda".to_owned(),
                roles: vec![DiskRole::Data],
                status: DiskReading::Ok,
                message: None,
                smartctl_exit: Some(0),
                smartctl: Some(serde_json::json!({ "model_name": "WDC WD40EFRX" })),
            }],
        }
    }

    #[test]
    fn a_report_survives_a_round_trip() {
        let written = report(REPORT_FORMAT).to_json().expect("json");
        assert_eq!(
            CollectorReport::parse(&written).expect("parse"),
            report(REPORT_FORMAT)
        );
    }

    #[test]
    fn a_newer_format_is_refused() {
        let written = report(REPORT_FORMAT + 1).to_json().expect("json");
        assert!(matches!(
            CollectorReport::parse(&written),
            Err(ReportError::UnsupportedFormat { found }) if found == REPORT_FORMAT + 1
        ));
    }

    #[test]
    fn other_json_is_not_a_report() {
        assert!(matches!(
            CollectorReport::parse("{}"),
            Err(ReportError::Json(_))
        ));
    }
}
