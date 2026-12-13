use serde_json::Value;

use protocol::DiskKind;

use super::{Metrics, Reading, json};

const REALLOCATED_SECTOR_COUNT: u64 = 5;
const SPIN_RETRY_COUNT: u64 = 10;
const PROGRAM_FAIL_COUNT: u64 = 181;
const ERASE_FAIL_COUNT: u64 = 182;
const REPORTED_UNCORRECT: u64 = 187;
const CURRENT_PENDING_SECTOR: u64 = 197;
const OFFLINE_UNCORRECTABLE: u64 = 198;
const UDMA_CRC_ERROR_COUNT: u64 = 199;
/// Vendor wear attributes (Samsung, Kingston, Intel, Crucial) whose normalized value counts the
/// life left down from 100; used when the drive has no device statistics.
const LIFE_LEFT_ATTRIBUTES: [u64; 4] = [177, 231, 233, 202];
const FULL_LIFE_PERCENT: u64 = 100;
const PERCENTAGE_USED_STATISTIC: &str = "Percentage Used Endurance Indicator";
const SECTORS_WRITTEN_STATISTIC: &str = "Logical Sectors Written";
const DEFAULT_LOGICAL_BLOCK_SIZE: u64 = 512;
/// Some vendors pack extra numbers into the upper bytes of a counter's raw value.
const COUNTER_BITS: u64 = 0xFFFF_FFFF;
const FAILED_NOW: &str = "now";
const FAILED_IN_PAST: &str = "past";
const ERROR_LOG_COUNTS: [&str; 2] = [
    "/ata_smart_error_log/extended/count",
    "/ata_smart_error_log/summary/count",
];
const LAST_SELF_TEST_RESULTS: [&str; 2] = [
    "/ata_smart_self_test_log/extended/table/0/status/passed",
    "/ata_smart_self_test_log/standard/table/0/status/passed",
];

/// Adds what only ATA disks report: the attribute table, logs and device statistics.
pub(super) fn read(smartctl: &Value, reading: Reading) -> Reading {
    let attributes = Attributes::read(smartctl);
    let metrics = Metrics {
        reallocated: attributes.raw(REALLOCATED_SECTOR_COUNT),
        pending: attributes.raw(CURRENT_PENDING_SECTOR),
        offline_uncorrectable: attributes.raw(OFFLINE_UNCORRECTABLE),
        reported_uncorrect: attributes.raw(REPORTED_UNCORRECT),
        crc_errors: attributes.raw(UDMA_CRC_ERROR_COUNT),
        spin_retry: attributes.raw(SPIN_RETRY_COUNT),
        program_erase_failures: [PROGRAM_FAIL_COUNT, ERASE_FAIL_COUNT]
            .into_iter()
            .filter_map(|id| attributes.raw(id))
            .reduce(u64::saturating_add),
        error_log_entries: ERROR_LOG_COUNTS
            .iter()
            .find_map(|pointer| json::unsigned(smartctl, pointer)),
        percentage_used: percentage_used(smartctl, &attributes, reading.kind),
        bytes_written: bytes_written(smartctl),
        ..reading.metrics
    };
    Reading {
        failing_now: attributes.names_where(|attribute| attribute.when_failed == FAILED_NOW),
        prefail_failed_in_past: attributes.names_where(|attribute| {
            attribute.prefailure && attribute.when_failed == FAILED_IN_PAST
        }),
        last_self_test_failed: last_self_test_failed(smartctl),
        metrics,
        ..reading
    }
}

struct Attribute<'a> {
    id: u64,
    name: &'a str,
    normalized: Option<u64>,
    when_failed: &'a str,
    prefailure: bool,
    raw: Option<u64>,
}

impl<'a> Attribute<'a> {
    fn parse(entry: &'a Value) -> Option<Self> {
        Some(Self {
            id: json::unsigned(entry, "/id")?,
            name: entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            normalized: json::unsigned(entry, "/value"),
            when_failed: entry
                .get("when_failed")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            prefailure: json::flag(entry, "/flags/prefailure").unwrap_or_default(),
            raw: raw_count(entry),
        })
    }
}

/// smartctl decodes vendor raw formats into `raw.string`, so its leading number is the count;
/// a string that does not start with one falls back to the low bits of `raw.value`.
fn raw_count(entry: &Value) -> Option<u64> {
    entry
        .pointer("/raw/string")
        .and_then(Value::as_str)
        .and_then(leading_number)
        .or_else(|| json::unsigned(entry, "/raw/value").map(|raw| raw & COUNTER_BITS))
}

fn leading_number(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.parse().ok()
}

struct Attributes<'a>(Vec<Attribute<'a>>);

impl<'a> Attributes<'a> {
    fn read(smartctl: &'a Value) -> Self {
        Self(
            smartctl
                .pointer("/ata_smart_attributes/table")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Attribute::parse)
                .collect(),
        )
    }

    fn by_id(&self, id: u64) -> Option<&Attribute<'a>> {
        self.0.iter().find(|attribute| attribute.id == id)
    }

    fn raw(&self, id: u64) -> Option<u64> {
        self.by_id(id)?.raw
    }

    fn names_where(&self, matches: impl Fn(&Attribute) -> bool) -> Vec<String> {
        self.0
            .iter()
            .filter(|attribute| matches(attribute))
            .map(|attribute| attribute.name.to_owned())
            .collect()
    }
}

fn percentage_used(smartctl: &Value, attributes: &Attributes, kind: DiskKind) -> Option<u8> {
    device_statistic(smartctl, PERCENTAGE_USED_STATISTIC)
        .or_else(|| (kind == DiskKind::AtaSsd).then(|| vendor_wear(attributes))?)
        .map(|percent| u8::try_from(percent).unwrap_or(u8::MAX))
}

fn vendor_wear(attributes: &Attributes) -> Option<u64> {
    LIFE_LEFT_ATTRIBUTES
        .iter()
        .find_map(|id| attributes.by_id(*id)?.normalized)
        .map(|life_left| FULL_LIFE_PERCENT.saturating_sub(life_left))
}

fn bytes_written(smartctl: &Value) -> Option<u64> {
    let sectors = device_statistic(smartctl, SECTORS_WRITTEN_STATISTIC)?;
    let sector_size =
        json::unsigned(smartctl, "/logical_block_size").unwrap_or(DEFAULT_LOGICAL_BLOCK_SIZE);
    sectors.checked_mul(sector_size)
}

fn device_statistic(smartctl: &Value, name: &str) -> Option<u64> {
    smartctl
        .pointer("/ata_device_statistics/pages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|page| page.get("table").and_then(Value::as_array))
        .flatten()
        .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
        .and_then(|entry| json::unsigned(entry, "/value"))
}

fn last_self_test_failed(smartctl: &Value) -> bool {
    LAST_SELF_TEST_RESULTS
        .iter()
        .find_map(|pointer| json::flag(smartctl, pointer))
        == Some(false)
}
