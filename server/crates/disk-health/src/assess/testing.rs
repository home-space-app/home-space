//! Readings and samples for the rule tests.

use time::{Duration, OffsetDateTime};

use protocol::DiskKind;

use super::{Assessment, Sample, assess};
use crate::smart::{ExitStatus, Metrics, Reading};

pub(super) const NOW: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

pub(super) fn reading(kind: DiskKind, metrics: Metrics) -> Reading {
    Reading {
        kind,
        model: None,
        serial: None,
        firmware: None,
        capacity_bytes: None,
        passed: Some(true),
        exit_status: ExitStatus::default(),
        failing_now: Vec::new(),
        prefail_failed_in_past: Vec::new(),
        last_self_test_failed: false,
        critical_warning: None,
        available_spare_threshold: None,
        temperature_limit_c: None,
        metrics,
    }
}

pub(super) fn ata_hdd(metrics: Metrics) -> Reading {
    reading(DiskKind::AtaHdd, metrics)
}

pub(super) fn sample(days_ago: i64, metrics: Metrics) -> Sample {
    Sample {
        taken_at: NOW - Duration::days(days_ago),
        metrics,
    }
}

pub(super) fn assessed(reading: &Reading, history: &[Sample]) -> Assessment {
    assess(reading, history, NOW)
}

pub(super) fn finding_codes(assessment: &Assessment) -> Vec<&str> {
    assessment
        .findings
        .iter()
        .map(|finding| finding.code.as_str())
        .collect()
}
