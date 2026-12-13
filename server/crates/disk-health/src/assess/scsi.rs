use protocol::Finding;

use super::ata::{REALLOCATED_LEVELS, UNCORRECTABLE_LEVELS};
use super::counter::{CounterRule, Noun};
use super::trend::Trend;
use super::verdict;
use crate::codes;
use crate::smart::Reading;

const COUNTER_RULES: [CounterRule; 2] = [
    CounterRule {
        code: codes::GROWN_DEFECTS,
        noun: Noun::new("grown defect", "grown defects"),
        count: |metrics| metrics.reallocated,
        levels: REALLOCATED_LEVELS,
        advice: None,
    },
    CounterRule {
        code: codes::UNCORRECTED_ERRORS,
        noun: Noun::new("uncorrected error", "uncorrected errors"),
        count: |metrics| metrics.reported_uncorrect,
        levels: UNCORRECTABLE_LEVELS,
        advice: None,
    },
];

/// The rules for SCSI/SAS disks: their health status, grown defects and uncorrected errors, at
/// the levels of their ATA counterparts.
pub(super) fn findings(reading: &Reading, trend: &Trend) -> Vec<Finding> {
    let counters = COUNTER_RULES
        .iter()
        .filter_map(|rule| rule.assess(&reading.metrics, trend));
    verdict::findings(reading)
        .into_iter()
        .chain(counters)
        .collect()
}

#[cfg(test)]
mod tests {
    use protocol::{DiskHealth, DiskKind};

    use super::super::testing::{assessed, finding_codes, reading, sample};
    use super::*;
    use crate::smart::Metrics;

    fn defects(count: u64) -> Metrics {
        Metrics {
            reallocated: Some(count),
            ..Metrics::default()
        }
    }

    #[test]
    fn grown_defects_are_watched() {
        let assessment = assessed(&reading(DiskKind::Scsi, defects(3)), &[]);
        assert_eq!(finding_codes(&assessment), [codes::GROWN_DEFECTS]);
        assert_eq!(assessment.health, DiskHealth::Watch);
    }

    #[test]
    fn growing_grown_defects_mean_replace() {
        let history = [sample(10, defects(3))];
        let assessment = assessed(&reading(DiskKind::Scsi, defects(5)), &history);
        assert_eq!(assessment.health, DiskHealth::Replace);
    }

    #[test]
    fn uncorrected_errors_are_watched() {
        let errors = Metrics {
            reported_uncorrect: Some(2),
            ..Metrics::default()
        };
        let assessment = assessed(&reading(DiskKind::Scsi, errors), &[]);
        assert_eq!(finding_codes(&assessment), [codes::UNCORRECTED_ERRORS]);
    }

    #[test]
    fn a_failed_health_status_is_failing() {
        let failed = Reading {
            passed: Some(false),
            ..reading(DiskKind::Scsi, Metrics::default())
        };
        assert_eq!(assessed(&failed, &[]).health, DiskHealth::Failing);
    }
}
