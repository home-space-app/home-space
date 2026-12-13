use protocol::{Finding, FindingLevel};

use super::finding;
use crate::codes;
use crate::describe::DISK;
use crate::smart::Reading;

/// What the drive itself says: its overall verdict, attributes past their threshold, and its
/// last self-test.
pub(super) fn findings(reading: &Reading) -> Vec<Finding> {
    [
        drive_says_failing(reading),
        attributes_failing_now(reading),
        prefail_attributes_failed_in_past(reading),
        self_test_failed(reading),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn drive_says_failing(reading: &Reading) -> Option<Finding> {
    (reading.passed == Some(false) || reading.exit_status.disk_failing()).then(|| {
        finding(
            FindingLevel::Failing,
            codes::SMART_FAILED,
            format!("{DISK} reports that it is failing: its own SMART health check did not pass."),
        )
    })
}

fn attributes_failing_now(reading: &Reading) -> Option<Finding> {
    let failing = !reading.failing_now.is_empty() || reading.exit_status.prefail_at_threshold();
    failing.then(|| {
        finding(
            FindingLevel::Failing,
            codes::ATTRIBUTE_FAILING,
            format!(
                "{DISK} has SMART attributes at their failure threshold{}.",
                listed(&reading.failing_now)
            ),
        )
    })
}

fn prefail_attributes_failed_in_past(reading: &Reading) -> Option<Finding> {
    (!reading.prefail_failed_in_past.is_empty()).then(|| {
        finding(
            FindingLevel::Watch,
            codes::ATTRIBUTE_FAILED_IN_PAST,
            format!(
                "{DISK} has had SMART attributes at their failure threshold in the past{}.",
                listed(&reading.prefail_failed_in_past)
            ),
        )
    })
}

fn self_test_failed(reading: &Reading) -> Option<Finding> {
    reading.last_self_test_failed.then(|| {
        finding(
            FindingLevel::Failing,
            codes::SELF_TEST_FAILED,
            format!("{DISK} failed its last self-test."),
        )
    })
}

/// ": Reallocated Sector Ct, Spin Up Time" from smartctl's attribute names.
fn listed(names: &[String]) -> String {
    if names.is_empty() {
        return String::new();
    }
    let readable: Vec<String> = names.iter().map(|name| name.replace('_', " ")).collect();
    format!(": {}", readable.join(", "))
}

#[cfg(test)]
mod tests {
    use super::super::testing::{assessed, ata_hdd, finding_codes};
    use super::*;
    use crate::smart::{ExitStatus, Metrics};

    const DISK_FAILING_BIT: u8 = 1 << 3;
    const PREFAIL_AT_THRESHOLD_BIT: u8 = 1 << 4;

    fn healthy() -> Reading {
        ata_hdd(Metrics::default())
    }

    #[test]
    fn a_failed_overall_verdict_is_failing() {
        let reading = Reading {
            passed: Some(false),
            ..healthy()
        };
        let assessment = assessed(&reading, &[]);
        assert_eq!(finding_codes(&assessment), [codes::SMART_FAILED]);
        assert_eq!(assessment.findings[0].level, FindingLevel::Failing);
    }

    #[test]
    fn the_disk_failing_exit_bit_is_failing_too() {
        let reading = Reading {
            exit_status: ExitStatus(DISK_FAILING_BIT),
            ..healthy()
        };
        assert_eq!(
            finding_codes(&assessed(&reading, &[])),
            [codes::SMART_FAILED]
        );
    }

    #[test]
    fn an_attribute_failing_now_is_failing_and_named() {
        let reading = Reading {
            failing_now: vec!["Reallocated_Sector_Ct".to_owned()],
            ..healthy()
        };
        let assessment = assessed(&reading, &[]);
        assert_eq!(assessment.findings[0].level, FindingLevel::Failing);
        assert_eq!(
            assessment.findings[0].message,
            "The disk has SMART attributes at their failure threshold: Reallocated Sector Ct."
        );
    }

    #[test]
    fn the_prefail_exit_bit_counts_as_an_attribute_failing_now() {
        let reading = Reading {
            exit_status: ExitStatus(PREFAIL_AT_THRESHOLD_BIT),
            ..healthy()
        };
        assert_eq!(
            finding_codes(&assessed(&reading, &[])),
            [codes::ATTRIBUTE_FAILING]
        );
    }

    #[test]
    fn a_prefail_attribute_that_failed_in_the_past_is_watched() {
        let reading = Reading {
            prefail_failed_in_past: vec!["Spin_Up_Time".to_owned()],
            ..healthy()
        };
        let assessment = assessed(&reading, &[]);
        assert_eq!(
            finding_codes(&assessment),
            [codes::ATTRIBUTE_FAILED_IN_PAST]
        );
        assert_eq!(assessment.findings[0].level, FindingLevel::Watch);
    }

    #[test]
    fn a_failed_self_test_is_failing() {
        let reading = Reading {
            last_self_test_failed: true,
            ..healthy()
        };
        let assessment = assessed(&reading, &[]);
        assert_eq!(finding_codes(&assessment), [codes::SELF_TEST_FAILED]);
        assert_eq!(assessment.findings[0].level, FindingLevel::Failing);
    }
}
