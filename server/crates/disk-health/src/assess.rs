use std::cmp::Reverse;

use time::OffsetDateTime;

use protocol::{DiskHealth, DiskKind, DiskReading, Finding, FindingLevel};

use crate::codes;
use crate::describe::DISK;
use crate::smart::{Metrics, Reading};

mod ata;
mod counter;
mod nvme;
mod scsi;
mod temperature;
#[cfg(test)]
mod testing;
mod trend;
mod verdict;
mod wear;

use trend::Trend;

/// An earlier check of the same disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sample {
    pub taken_at: OffsetDateTime,
    pub metrics: Metrics,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assessment {
    pub health: DiskHealth,
    pub findings: Vec<Finding>,
}

/// Decides how healthy a disk is from its latest reading and its earlier checks (`history`,
/// oldest first, without the latest).
pub fn assess(reading: &Reading, history: &[Sample], now: OffsetDateTime) -> Assessment {
    if !has_health_data(reading) {
        return unmonitored(NO_HEALTH_DATA, None);
    }
    let trend = Trend::new(history, now);
    let findings = kind_findings(reading, &trend)
        .into_iter()
        .chain(temperature::too_hot(reading, trend.previous()))
        .collect();
    from_findings(findings)
}

/// A disk the collector got no SMART data from (`Unsupported` or `Error`): health unknown, with
/// the collector's message.
pub fn unreadable(reading: DiskReading, message: Option<&str>) -> Assessment {
    let reason = match reading {
        DiskReading::Unsupported => UNSUPPORTED,
        DiskReading::Error => READ_FAILED,
        DiskReading::Standby => ASLEEP,
        DiskReading::Ok => NO_HEALTH_DATA,
    };
    unmonitored(reason, message)
}

/// The health a finding sets: Info findings and connection problems leave the disk's health alone.
pub(crate) fn health_set_by(finding: &Finding) -> Option<DiskHealth> {
    if finding.code == codes::CONNECTION {
        return None;
    }
    match finding.level {
        FindingLevel::Info => None,
        FindingLevel::Watch => Some(DiskHealth::Watch),
        FindingLevel::Replace => Some(DiskHealth::Replace),
        FindingLevel::Failing => Some(DiskHealth::Failing),
    }
}

const NO_HEALTH_DATA: &str = "returned no SMART health data";
const UNSUPPORTED: &str = "does not answer SMART commands, or its USB bridge does not pass them on";
const READ_FAILED: &str = "could not be read";
const ASLEEP: &str = "was asleep and was not woken";

/// Every disk that answers SMART gives an overall verdict: smartctl's `smart_status`, or NVMe's
/// critical warning bits.
fn has_health_data(reading: &Reading) -> bool {
    reading.passed.is_some() || reading.critical_warning.is_some()
}

fn kind_findings(reading: &Reading, trend: &Trend) -> Vec<Finding> {
    match reading.kind {
        DiskKind::AtaHdd | DiskKind::AtaSsd => ata::findings(reading, trend),
        DiskKind::Nvme => nvme::findings(reading, trend),
        DiskKind::Scsi => scsi::findings(reading, trend),
        DiskKind::Unknown => verdict::findings(reading),
    }
}

fn from_findings(mut findings: Vec<Finding>) -> Assessment {
    findings.sort_by_key(|finding| Reverse(finding.level));
    Assessment {
        health: findings
            .iter()
            .filter_map(health_set_by)
            .max()
            .unwrap_or(DiskHealth::Ok),
        findings,
    }
}

fn unmonitored(reason: &str, message: Option<&str>) -> Assessment {
    let collector_said = message
        .map(|message| format!(" The collector said: {message}"))
        .unwrap_or_default();
    Assessment {
        health: DiskHealth::Unknown,
        findings: vec![finding(
            FindingLevel::Info,
            codes::UNMONITORED,
            format!("{DISK} {reason}, so its health is not monitored.{collector_said}"),
        )],
    }
}

fn finding(level: FindingLevel, code: &str, message: String) -> Finding {
    Finding {
        level,
        code: code.to_owned(),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{NOW, ata_hdd, finding_codes};
    use super::*;

    #[test]
    fn a_disk_with_nothing_found_is_ok() {
        let assessment = assess(&ata_hdd(Metrics::default()), &[], NOW);
        assert_eq!(assessment.health, DiskHealth::Ok);
        assert!(assessment.findings.is_empty());
    }

    #[test]
    fn a_reading_without_a_verdict_is_unknown_not_ok() {
        let reading = Reading {
            passed: None,
            ..ata_hdd(Metrics::default())
        };
        let assessment = assess(&reading, &[], NOW);
        assert_eq!(assessment.health, DiskHealth::Unknown);
        assert_eq!(finding_codes(&assessment), [codes::UNMONITORED]);
    }

    #[test]
    fn findings_are_ordered_worst_first() {
        let reading = Reading {
            passed: Some(false),
            ..ata_hdd(Metrics {
                reallocated: Some(3),
                ..Metrics::default()
            })
        };
        let assessment = assess(&reading, &[], NOW);
        assert_eq!(
            finding_codes(&assessment),
            [codes::SMART_FAILED, codes::REALLOCATED_SECTORS]
        );
        assert_eq!(assessment.health, DiskHealth::Failing);
    }

    #[test]
    fn an_unsupported_disk_is_unknown_with_the_collectors_message() {
        let assessment = unreadable(DiskReading::Unsupported, Some("Unknown USB bridge"));
        assert_eq!(assessment.health, DiskHealth::Unknown);
        assert_eq!(assessment.findings[0].level, FindingLevel::Info);
        assert!(
            assessment.findings[0]
                .message
                .ends_with("Unknown USB bridge")
        );
    }

    #[test]
    fn an_unreadable_disk_without_a_message_still_says_it_is_unmonitored() {
        let assessment = unreadable(DiskReading::Error, None);
        assert_eq!(
            assessment.findings[0].message,
            "The disk could not be read, so its health is not monitored."
        );
    }

    #[test]
    fn info_and_connection_findings_leave_health_alone() {
        let connection = finding(FindingLevel::Watch, codes::CONNECTION, String::new());
        let info = finding(FindingLevel::Info, codes::UNSAFE_SHUTDOWNS, String::new());
        assert_eq!(health_set_by(&connection), None);
        assert_eq!(health_set_by(&info), None);
    }
}
