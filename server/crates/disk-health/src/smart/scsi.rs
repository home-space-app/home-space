use serde_json::Value;

use super::{Metrics, Reading, json};

const ERROR_COUNTER_DIRECTIONS: [&str; 3] = ["read", "write", "verify"];

/// Adds what SCSI/SAS disks report: the grown defect list (their reallocated sectors) and the
/// uncorrected errors of the error counter log.
pub(super) fn read(smartctl: &Value, reading: Reading) -> Reading {
    Reading {
        temperature_limit_c: reading
            .temperature_limit_c
            .or_else(|| json::celsius(smartctl, "/temperature/drive_trip")),
        metrics: Metrics {
            reallocated: json::unsigned(smartctl, "/scsi_grown_defect_list"),
            reported_uncorrect: uncorrected_errors(smartctl),
            ..reading.metrics
        },
        ..reading
    }
}

fn uncorrected_errors(smartctl: &Value) -> Option<u64> {
    ERROR_COUNTER_DIRECTIONS
        .iter()
        .filter_map(|direction| {
            json::unsigned(
                smartctl,
                &format!("/scsi_error_counter_log/{direction}/total_uncorrected_errors"),
            )
        })
        .reduce(u64::saturating_add)
}
