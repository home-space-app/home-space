use serde_json::Value;

use protocol::{DiskKind, DiskSample};
use time::OffsetDateTime;

mod ata;
mod json;
mod nvme;
mod scsi;

const ATA_PROTOCOL: &str = "ATA";
const NVME_PROTOCOL: &str = "NVMe";
const SCSI_PROTOCOL: &str = "SCSI";
/// smartctl's `rotation_rate` for a disk that does not spin.
const SOLID_STATE_RPM: u64 = 0;
const SOLID_STATE_TEXT: &str = "Solid State";
/// smartctl's message when `-n standby` skipped a sleeping disk: "Device is in STANDBY mode".
const SKIPPED_ASLEEP_MESSAGE: &str = "device is in";
const SLEEP_STATES: [&str; 3] = ["standby", "sleep", "idle"];
const WWN_NAA_LIMIT: u64 = 1 << 4;
const WWN_OUI_LIMIT: u64 = 1 << 24;
const WWN_ID_LIMIT: u64 = 1 << 36;

type Counter = fn(&Metrics) -> Option<u64>;

const DAMAGE_COUNTERS: [Counter; 6] = [
    |metrics| metrics.reallocated,
    |metrics| metrics.pending,
    |metrics| metrics.offline_uncorrectable,
    |metrics| metrics.reported_uncorrect,
    |metrics| metrics.program_erase_failures,
    |metrics| metrics.media_errors,
];

/// smartctl's exit status: a bit mask of what it found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExitStatus(pub u8);

impl ExitStatus {
    /// Bit 3: the drive's own check says "DISK FAILING".
    pub fn disk_failing(self) -> bool {
        self.0 & (1 << 3) != 0
    }

    /// Bit 4: prefail attributes at or below their threshold now.
    pub fn prefail_at_threshold(self) -> bool {
        self.0 & (1 << 4) != 0
    }

    /// Bit 5: attributes were at or below their threshold in the past.
    pub fn past_threshold(self) -> bool {
        self.0 & (1 << 5) != 0
    }
}

/// The counters of one check that are kept as history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    pub power_on_hours: Option<u64>,
    pub temperature_c: Option<i32>,
    pub reallocated: Option<u64>,
    pub pending: Option<u64>,
    pub offline_uncorrectable: Option<u64>,
    pub reported_uncorrect: Option<u64>,
    pub crc_errors: Option<u64>,
    pub spin_retry: Option<u64>,
    /// ATA attributes 181 and 182 added up (SSD program and erase failures).
    pub program_erase_failures: Option<u64>,
    pub media_errors: Option<u64>,
    pub error_log_entries: Option<u64>,
    pub unsafe_shutdowns: Option<u64>,
    pub percentage_used: Option<u8>,
    pub available_spare: Option<u8>,
    pub bytes_written: Option<u64>,
}

impl Metrics {
    /// Whether a counter that means damage grew since `earlier`: reallocated, pending and
    /// uncorrectable sectors, reported uncorrectable errors, program/erase failures, NVMe media
    /// errors. CRC errors are left out: they mean the connection (see [`Self::crc_grew_since`]).
    pub fn damage_grew_since(&self, earlier: &Self) -> bool {
        DAMAGE_COUNTERS
            .iter()
            .any(|counter| grew(counter(self), counter(earlier)))
    }

    pub fn crc_grew_since(&self, earlier: &Self) -> bool {
        grew(self.crc_errors, earlier.crc_errors)
    }

    pub fn to_sample(&self, taken_at: OffsetDateTime) -> DiskSample {
        DiskSample {
            taken_at,
            power_on_hours: self.power_on_hours,
            temperature_c: self.temperature_c,
            reallocated: self.reallocated,
            pending: self.pending,
            offline_uncorrectable: self.offline_uncorrectable,
            reported_uncorrect: self.reported_uncorrect,
            crc_errors: self.crc_errors,
            spin_retry: self.spin_retry,
            program_erase_failures: self.program_erase_failures,
            media_errors: self.media_errors,
            error_log_entries: self.error_log_entries,
            unsafe_shutdowns: self.unsafe_shutdowns,
            percentage_used: self.percentage_used,
            available_spare: self.available_spare,
            bytes_written: self.bytes_written,
        }
    }
}

impl From<&DiskSample> for Metrics {
    fn from(sample: &DiskSample) -> Self {
        Self {
            power_on_hours: sample.power_on_hours,
            temperature_c: sample.temperature_c,
            reallocated: sample.reallocated,
            pending: sample.pending,
            offline_uncorrectable: sample.offline_uncorrectable,
            reported_uncorrect: sample.reported_uncorrect,
            crc_errors: sample.crc_errors,
            spin_retry: sample.spin_retry,
            program_erase_failures: sample.program_erase_failures,
            media_errors: sample.media_errors,
            error_log_entries: sample.error_log_entries,
            unsafe_shutdowns: sample.unsafe_shutdowns,
            percentage_used: sample.percentage_used,
            available_spare: sample.available_spare,
            bytes_written: sample.bytes_written,
        }
    }
}

/// What one `smartctl --json -x` run says about a disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub kind: DiskKind,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub firmware: Option<String>,
    pub capacity_bytes: Option<u64>,
    /// The drive's own verdict (`smart_status.passed`).
    pub passed: Option<bool>,
    pub exit_status: ExitStatus,
    /// ATA attributes at or below their threshold now (`when_failed: "now"`), by name.
    pub failing_now: Vec<String>,
    /// Prefail ATA attributes that were at or below their threshold in the past, by name.
    pub prefail_failed_in_past: Vec<String>,
    pub last_self_test_failed: bool,
    /// NVMe `critical_warning` bits.
    pub critical_warning: Option<u8>,
    pub available_spare_threshold: Option<u8>,
    /// The drive's own temperature limit, when it reports one.
    pub temperature_limit_c: Option<i32>,
    pub metrics: Metrics,
}

/// Reads smartctl's JSON (`--json -x`) and its exit status.
pub fn parse_reading(smartctl: &Value, exit_status: Option<i32>) -> Reading {
    let reading = common_reading(smartctl, exit_status);
    match reading.kind {
        DiskKind::AtaHdd | DiskKind::AtaSsd => ata::read(smartctl, reading),
        DiskKind::Nvme => nvme::read(smartctl, reading),
        DiskKind::Scsi => scsi::read(smartctl, reading),
        DiskKind::Unknown => reading,
    }
}

/// Whether smartctl skipped the disk because it was asleep (`-n standby`).
pub fn is_standby(smartctl: &Value) -> bool {
    messages(smartctl).any(|message| {
        let message = message.to_lowercase();
        message.contains(SKIPPED_ASLEEP_MESSAGE)
            && SLEEP_STATES.iter().any(|state| message.contains(state))
    })
}

/// `7.3` from smartctl's own version in its JSON.
pub fn smartctl_version(smartctl: &Value) -> Option<String> {
    let parts: Vec<String> = smartctl
        .pointer("/smartctl/version")?
        .as_array()?
        .iter()
        .map(|part| part.as_u64().map(|number| number.to_string()))
        .collect::<Option<_>>()?;
    (!parts.is_empty()).then(|| parts.join("."))
}

/// A disk's lasting name, which survives a new device path: `wwn:` and its 16 hex digits, else
/// `serial:` with model and serial, else `device:` and the path as a last resort.
pub fn identity(smartctl: &Value, device: &str) -> String {
    world_wide_name(smartctl)
        .or_else(|| model_and_serial(smartctl))
        .unwrap_or_else(|| format!("device:{device}"))
}

fn grew(now: Option<u64>, earlier: Option<u64>) -> bool {
    matches!((now, earlier), (Some(now), Some(earlier)) if now > earlier)
}

fn common_reading(smartctl: &Value, exit_status: Option<i32>) -> Reading {
    Reading {
        kind: disk_kind(smartctl),
        model: model_name(smartctl),
        serial: json::text(smartctl, "/serial_number"),
        firmware: json::text(smartctl, "/firmware_version"),
        capacity_bytes: json::unsigned(smartctl, "/user_capacity/bytes"),
        passed: json::flag(smartctl, "/smart_status/passed"),
        exit_status: exit_status_of(smartctl, exit_status),
        failing_now: Vec::new(),
        prefail_failed_in_past: Vec::new(),
        last_self_test_failed: false,
        critical_warning: None,
        available_spare_threshold: None,
        temperature_limit_c: json::celsius(smartctl, "/temperature/op_limit_max"),
        metrics: Metrics {
            power_on_hours: json::unsigned(smartctl, "/power_on_time/hours"),
            temperature_c: json::celsius(smartctl, "/temperature/current"),
            ..Metrics::default()
        },
    }
}

fn exit_status_of(smartctl: &Value, given: Option<i32>) -> ExitStatus {
    let code = given.map(i64::from).or_else(|| {
        smartctl
            .pointer("/smartctl/exit_status")
            .and_then(Value::as_i64)
    });
    ExitStatus(
        code.and_then(|code| u8::try_from(code).ok())
            .unwrap_or_default(),
    )
}

fn disk_kind(smartctl: &Value) -> DiskKind {
    match smartctl.pointer("/device/protocol").and_then(Value::as_str) {
        Some(ATA_PROTOCOL) if is_solid_state(smartctl) => DiskKind::AtaSsd,
        Some(ATA_PROTOCOL) => DiskKind::AtaHdd,
        Some(NVME_PROTOCOL) => DiskKind::Nvme,
        Some(SCSI_PROTOCOL) => DiskKind::Scsi,
        _ => DiskKind::Unknown,
    }
}

fn is_solid_state(smartctl: &Value) -> bool {
    match smartctl.get("rotation_rate") {
        Some(Value::Number(rpm)) => rpm.as_u64() == Some(SOLID_STATE_RPM),
        Some(Value::String(text)) => text.contains(SOLID_STATE_TEXT),
        _ => false,
    }
}

/// SCSI disks name their vendor and product separately, and older smartctl versions only so.
fn model_name(smartctl: &Value) -> Option<String> {
    json::text(smartctl, "/model_name")
        .or_else(|| json::text(smartctl, "/scsi_model_name"))
        .or_else(|| {
            let vendor = json::text(smartctl, "/scsi_vendor")?;
            let product = json::text(smartctl, "/scsi_product")?;
            Some(format!("{vendor} {product}"))
        })
}

fn messages(smartctl: &Value) -> impl Iterator<Item = &str> {
    smartctl
        .pointer("/smartctl/messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|message| message.get("string").and_then(Value::as_str))
}

fn world_wide_name(smartctl: &Value) -> Option<String> {
    let naa = json::unsigned(smartctl, "/wwn/naa")?;
    let oui = json::unsigned(smartctl, "/wwn/oui")?;
    let id = json::unsigned(smartctl, "/wwn/id")?;
    (naa < WWN_NAA_LIMIT && oui < WWN_OUI_LIMIT && id < WWN_ID_LIMIT)
        .then(|| format!("wwn:{naa:x}{oui:06x}{id:09x}"))
}

fn model_and_serial(smartctl: &Value) -> Option<String> {
    let model = model_name(smartctl)?;
    let serial = json::text(smartctl, "/serial_number")?;
    Some(format!("serial:{model}:{serial}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn with_counters(reallocated: u64, crc: u64) -> Metrics {
        Metrics {
            reallocated: Some(reallocated),
            crc_errors: Some(crc),
            ..Metrics::default()
        }
    }

    fn ata_attribute(id: u64, raw_value: u64, raw_string: &str) -> Value {
        json!({
            "device": { "protocol": "ATA" },
            "rotation_rate": 7200,
            "ata_smart_attributes": { "table": [{
                "id": id, "name": "Attribute", "value": 100, "worst": 100, "thresh": 0,
                "when_failed": "", "flags": { "prefailure": false },
                "raw": { "value": raw_value, "string": raw_string }
            }]}
        })
    }

    #[test]
    fn damage_grew_when_a_damage_counter_is_larger_than_before() {
        assert!(with_counters(9, 0).damage_grew_since(&with_counters(8, 0)));
        assert!(!with_counters(8, 0).damage_grew_since(&with_counters(8, 0)));
    }

    #[test]
    fn crc_errors_are_not_damage() {
        assert!(!with_counters(8, 5).damage_grew_since(&with_counters(8, 1)));
        assert!(with_counters(8, 5).crc_grew_since(&with_counters(8, 1)));
    }

    #[test]
    fn a_counter_missing_on_either_side_did_not_grow() {
        assert!(!with_counters(9, 5).damage_grew_since(&Metrics::default()));
        assert!(!Metrics::default().crc_grew_since(&with_counters(0, 0)));
    }

    #[test]
    fn a_packed_raw_value_counts_only_its_low_bits() {
        let packed = (7 << 32) | 24;
        let reading = parse_reading(&ata_attribute(5, packed, "0x0007_0018"), None);
        assert_eq!(reading.metrics.reallocated, Some(24));
    }

    #[test]
    fn a_decoded_raw_string_gives_the_count() {
        let reading = parse_reading(&ata_attribute(199, 673_710_118, "38 (Min/Max 22/40)"), None);
        assert_eq!(reading.metrics.crc_errors, Some(38));
    }

    #[test]
    fn an_ata_disk_without_rotation_is_an_ssd() {
        let ssd = json!({ "device": { "protocol": "ATA" }, "rotation_rate": 0 });
        assert_eq!(parse_reading(&ssd, None).kind, DiskKind::AtaSsd);
    }

    #[test]
    fn vendor_wear_counts_life_left_down_from_a_hundred() {
        let ssd = json!({
            "device": { "protocol": "ATA" }, "rotation_rate": 0,
            "ata_smart_attributes": { "table": [{
                "id": 177, "name": "Wear_Leveling_Count", "value": 13, "when_failed": "",
                "raw": { "value": 1590, "string": "1590" }
            }]}
        });
        assert_eq!(parse_reading(&ssd, None).metrics.percentage_used, Some(87));
    }

    #[test]
    fn empty_json_reads_as_an_unknown_disk_without_data() {
        let reading = parse_reading(&json!({}), None);
        assert_eq!(reading.kind, DiskKind::Unknown);
        assert_eq!(reading.passed, None);
        assert_eq!(reading.metrics, Metrics::default());
    }

    #[test]
    fn the_given_exit_status_wins_over_the_recorded_one() {
        let recorded = json!({ "smartctl": { "exit_status": 0 } });
        assert!(parse_reading(&recorded, Some(8)).exit_status.disk_failing());
        let failing = json!({ "smartctl": { "exit_status": 8 } });
        assert!(parse_reading(&failing, None).exit_status.disk_failing());
    }

    #[test]
    fn sleep_states_are_recognised_whatever_their_case() {
        let asleep = json!({ "smartctl": { "messages": [{ "string": "Device is in SLEEP mode, exit(2)" }] } });
        let awake = json!({ "smartctl": { "messages": [{ "string": "Read SMART Log failed" }] } });
        assert!(is_standby(&asleep));
        assert!(!is_standby(&awake));
    }

    #[test]
    fn a_wwn_is_sixteen_hex_digits() {
        let disk = json!({ "wwn": { "naa": 5, "oui": 9528, "id": 1 } });
        assert_eq!(identity(&disk, "/dev/sda"), "wwn:5002538000000001");
    }

    #[test]
    fn a_disk_without_wwn_or_serial_is_known_by_its_path() {
        let disk = json!({ "model_name": "Generic" });
        assert_eq!(identity(&disk, "/dev/sdb"), "device:/dev/sdb");
    }
}
