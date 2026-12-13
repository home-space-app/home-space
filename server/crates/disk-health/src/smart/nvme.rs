use serde_json::Value;

use super::{Metrics, Reading, json};

const HEALTH_LOG: &str = "/nvme_smart_health_information_log";
/// NVMe counts data in units of 1000 sectors of 512 bytes.
const DATA_UNIT_BYTES: u64 = 512_000;

/// Adds the NVMe SMART / Health Information log.
pub(super) fn read(smartctl: &Value, reading: Reading) -> Reading {
    let reading = Reading {
        capacity_bytes: json::unsigned(smartctl, "/nvme_total_capacity").or(reading.capacity_bytes),
        ..reading
    };
    match smartctl.pointer(HEALTH_LOG) {
        Some(log) => with_health_log(log, reading),
        None => reading,
    }
}

fn with_health_log(log: &Value, reading: Reading) -> Reading {
    let metrics = Metrics {
        power_on_hours: reading
            .metrics
            .power_on_hours
            .or_else(|| json::unsigned(log, "/power_on_hours")),
        temperature_c: reading
            .metrics
            .temperature_c
            .or_else(|| json::celsius(log, "/temperature")),
        media_errors: json::unsigned(log, "/media_errors"),
        error_log_entries: json::unsigned(log, "/num_err_log_entries"),
        unsafe_shutdowns: json::unsigned(log, "/unsafe_shutdowns"),
        percentage_used: json::byte(log, "/percentage_used"),
        available_spare: json::byte(log, "/available_spare"),
        bytes_written: json::unsigned(log, "/data_units_written")
            .and_then(|units| units.checked_mul(DATA_UNIT_BYTES)),
        ..reading.metrics
    };
    Reading {
        critical_warning: json::byte(log, "/critical_warning"),
        available_spare_threshold: json::byte(log, "/available_spare_threshold"),
        metrics,
        ..reading
    }
}
