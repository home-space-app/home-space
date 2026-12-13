use protocol::{DiskHealth, DiskKind, FindingLevel};

use crate::assess::testing::{assessed, ata_hdd, finding_codes, reading, sample};
use crate::assess::{Assessment, Sample};
use crate::codes;
use crate::smart::Metrics;

fn reallocated(count: u64) -> Metrics {
    Metrics {
        reallocated: Some(count),
        ..Metrics::default()
    }
}

fn pending(count: u64) -> Metrics {
    Metrics {
        pending: Some(count),
        ..Metrics::default()
    }
}

fn assessed_hdd(metrics: Metrics, history: &[Sample]) -> Assessment {
    assessed(&ata_hdd(metrics), history)
}

fn only_level(assessment: &Assessment) -> FindingLevel {
    assert_eq!(assessment.findings.len(), 1, "{assessment:?}");
    assessment.findings[0].level
}

#[test]
fn a_few_reallocated_sectors_are_watched() {
    let assessment = assessed_hdd(reallocated(8), &[]);
    assert_eq!(only_level(&assessment), FindingLevel::Watch);
    assert_eq!(
        assessment.findings[0].message,
        "The disk has 8 reallocated sectors."
    );
}

#[test]
fn a_hundred_reallocated_sectors_mean_replace() {
    assert_eq!(
        only_level(&assessed_hdd(reallocated(100), &[])),
        FindingLevel::Replace
    );
}

#[test]
fn reallocated_sectors_that_grew_this_month_mean_replace() {
    let assessment = assessed_hdd(reallocated(24), &[sample(7, reallocated(8))]);
    assert_eq!(only_level(&assessment), FindingLevel::Replace);
    assert_eq!(
        assessment.findings[0].message,
        "The disk has 24 reallocated sectors, up from 8 a week ago."
    );
}

#[test]
fn reallocated_sectors_that_grew_before_the_month_are_only_watched() {
    let history = [sample(45, reallocated(8)), sample(20, reallocated(24))];
    assert_eq!(
        only_level(&assessed_hdd(reallocated(24), &history)),
        FindingLevel::Watch
    );
}

#[test]
fn fifty_more_reallocated_sectors_in_a_week_mean_failing() {
    let assessment = assessed_hdd(reallocated(60), &[sample(6, reallocated(10))]);
    assert_eq!(only_level(&assessment), FindingLevel::Failing);
    assert_eq!(assessment.health, DiskHealth::Failing);
}

#[test]
fn pending_sectors_are_watched() {
    assert_eq!(
        only_level(&assessed_hdd(pending(2), &[])),
        FindingLevel::Watch
    );
}

#[test]
fn pending_sectors_still_there_after_a_week_mean_replace() {
    let history = [sample(8, pending(2)), sample(2, pending(2))];
    let assessment = assessed_hdd(pending(2), &history);
    assert_eq!(only_level(&assessment), FindingLevel::Replace);
    assert_eq!(
        assessment.findings[0].message,
        "The disk has 2 pending sectors, still there after a week."
    );
}

#[test]
fn growing_pending_sectors_mean_replace() {
    assert_eq!(
        only_level(&assessed_hdd(pending(5), &[sample(1, pending(2))])),
        FindingLevel::Replace
    );
}

#[test]
fn a_hundred_pending_sectors_mean_failing() {
    assert_eq!(
        only_level(&assessed_hdd(pending(100), &[])),
        FindingLevel::Failing
    );
}

#[test]
fn offline_uncorrectable_sectors_mean_replace_and_failing_when_they_grow() {
    let uncorrectable = |count| Metrics {
        offline_uncorrectable: Some(count),
        ..Metrics::default()
    };
    assert_eq!(
        only_level(&assessed_hdd(uncorrectable(1), &[])),
        FindingLevel::Replace
    );
    assert_eq!(
        only_level(&assessed_hdd(
            uncorrectable(3),
            &[sample(2, uncorrectable(1))]
        )),
        FindingLevel::Failing
    );
}

#[test]
fn reported_uncorrectable_errors_are_watched_and_replace_when_they_grow() {
    let reported = |count| Metrics {
        reported_uncorrect: Some(count),
        ..Metrics::default()
    };
    assert_eq!(
        only_level(&assessed_hdd(reported(1), &[])),
        FindingLevel::Watch
    );
    assert_eq!(
        only_level(&assessed_hdd(reported(4), &[sample(3, reported(1))])),
        FindingLevel::Replace
    );
}

#[test]
fn spin_retries_are_watched() {
    let retries = Metrics {
        spin_retry: Some(1),
        ..Metrics::default()
    };
    let assessment = assessed_hdd(retries, &[]);
    assert_eq!(finding_codes(&assessment), [codes::SPIN_RETRY]);
    assert_eq!(
        assessment.findings[0].message,
        "The disk has 1 spin-up retry."
    );
}

#[test]
fn ssd_program_and_erase_failures_are_watched() {
    let failures = Metrics {
        program_erase_failures: Some(3),
        ..Metrics::default()
    };
    let assessment = assessed(&reading(DiskKind::AtaSsd, failures), &[]);
    assert_eq!(finding_codes(&assessment), [codes::PROGRAM_ERASE_FAILURES]);
    assert_eq!(assessment.health, DiskHealth::Watch);
}

#[test]
fn a_growing_error_log_is_watched() {
    let errors = |count| Metrics {
        error_log_entries: Some(count),
        ..Metrics::default()
    };
    assert!(assessed_hdd(errors(3), &[]).findings.is_empty());
    assert_eq!(
        only_level(&assessed_hdd(errors(5), &[sample(1, errors(3))])),
        FindingLevel::Watch
    );
}

#[test]
fn growing_crc_errors_are_a_connection_problem_not_a_disk_problem() {
    let crc = |count| Metrics {
        crc_errors: Some(count),
        ..Metrics::default()
    };
    let assessment = assessed_hdd(crc(37), &[sample(7, crc(2))]);
    assert_eq!(finding_codes(&assessment), [codes::CONNECTION]);
    assert_eq!(assessment.findings[0].level, FindingLevel::Watch);
    assert_eq!(assessment.health, DiskHealth::Ok);
    assert!(assessment.findings[0].message.contains("Check the cable"));
}

#[test]
fn old_crc_errors_that_do_not_grow_find_nothing() {
    let crc = Metrics {
        crc_errors: Some(37),
        ..Metrics::default()
    };
    assert!(
        assessed_hdd(crc.clone(), &[sample(7, crc)])
            .findings
            .is_empty()
    );
}

#[test]
fn a_worn_ssd_is_watched_then_replaced() {
    let used = |percent| Metrics {
        percentage_used: Some(percent),
        ..Metrics::default()
    };
    let ssd = |percent| assessed(&reading(DiskKind::AtaSsd, used(percent)), &[]);
    assert_eq!(only_level(&ssd(85)), FindingLevel::Watch);
    assert_eq!(only_level(&ssd(95)), FindingLevel::Replace);
}
