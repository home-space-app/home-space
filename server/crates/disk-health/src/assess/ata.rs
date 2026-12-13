use protocol::{Finding, FindingLevel};

use super::counter::{CounterRule, Levels, Noun};
use super::trend::Trend;
use super::{verdict, wear};
use crate::codes;
use crate::smart::Reading;

const MANY_REALLOCATED_SECTORS: u64 = 100;
const REALLOCATED_FAST_GROWTH: u64 = 50;
const MANY_PENDING_SECTORS: u64 = 100;
/// Percentage of the rated endurance used from which an ATA SSD should be replaced.
const SSD_REPLACE_PERCENT_USED: u8 = 95;

/// Reallocated sectors (ATA 5) and their SCSI counterpart, grown defects.
pub(super) const REALLOCATED_LEVELS: Levels = Levels {
    above_zero: Some(FindingLevel::Watch),
    at_least: Some((MANY_REALLOCATED_SECTORS, FindingLevel::Replace)),
    grew: Some(FindingLevel::Replace),
    fast_growth: Some((REALLOCATED_FAST_GROWTH, FindingLevel::Failing)),
    ..Levels::NONE
};

/// Uncorrectable errors the drive reported (ATA 187) and SCSI uncorrected errors.
pub(super) const UNCORRECTABLE_LEVELS: Levels = Levels {
    above_zero: Some(FindingLevel::Watch),
    grew: Some(FindingLevel::Replace),
    ..Levels::NONE
};

const EARLY_SIGN_LEVELS: Levels = Levels {
    above_zero: Some(FindingLevel::Watch),
    grew: Some(FindingLevel::Replace),
    ..Levels::NONE
};

const COUNTER_RULES: [CounterRule; 8] = [
    CounterRule {
        code: codes::REALLOCATED_SECTORS,
        noun: Noun::new("reallocated sector", "reallocated sectors"),
        count: |metrics| metrics.reallocated,
        levels: REALLOCATED_LEVELS,
        advice: None,
    },
    CounterRule {
        code: codes::PENDING_SECTORS,
        noun: Noun::new("pending sector", "pending sectors"),
        count: |metrics| metrics.pending,
        levels: Levels {
            above_zero: Some(FindingLevel::Watch),
            lingering: Some(FindingLevel::Replace),
            grew: Some(FindingLevel::Replace),
            at_least: Some((MANY_PENDING_SECTORS, FindingLevel::Failing)),
            ..Levels::NONE
        },
        advice: None,
    },
    CounterRule {
        code: codes::OFFLINE_UNCORRECTABLE,
        noun: Noun::new(
            "offline uncorrectable sector",
            "offline uncorrectable sectors",
        ),
        count: |metrics| metrics.offline_uncorrectable,
        levels: Levels {
            above_zero: Some(FindingLevel::Replace),
            grew: Some(FindingLevel::Failing),
            ..Levels::NONE
        },
        advice: None,
    },
    CounterRule {
        code: codes::REPORTED_UNCORRECT,
        noun: Noun::new("uncorrectable error", "uncorrectable errors"),
        count: |metrics| metrics.reported_uncorrect,
        levels: UNCORRECTABLE_LEVELS,
        advice: None,
    },
    CounterRule {
        code: codes::SPIN_RETRY,
        noun: Noun::new("spin-up retry", "spin-up retries"),
        count: |metrics| metrics.spin_retry,
        levels: EARLY_SIGN_LEVELS,
        advice: None,
    },
    CounterRule {
        code: codes::PROGRAM_ERASE_FAILURES,
        noun: Noun::new("program or erase failure", "program or erase failures"),
        count: |metrics| metrics.program_erase_failures,
        levels: EARLY_SIGN_LEVELS,
        advice: None,
    },
    CounterRule {
        code: codes::ERROR_LOG,
        noun: Noun::new("error in its error log", "errors in its error log"),
        count: |metrics| metrics.error_log_entries,
        levels: Levels {
            grew: Some(FindingLevel::Watch),
            ..Levels::NONE
        },
        advice: None,
    },
    CounterRule {
        code: codes::CONNECTION,
        noun: Noun::new("transfer error (UDMA CRC)", "transfer errors (UDMA CRC)"),
        count: |metrics| metrics.crc_errors,
        levels: Levels {
            grew: Some(FindingLevel::Watch),
            ..Levels::NONE
        },
        advice: Some("Check the cable or try another enclosure; the disk itself is not at fault."),
    },
];

/// The rules for SATA disks, also behind a USB bridge.
pub(super) fn findings(reading: &Reading, trend: &Trend) -> Vec<Finding> {
    let counters = COUNTER_RULES
        .iter()
        .filter_map(|rule| rule.assess(&reading.metrics, trend));
    verdict::findings(reading)
        .into_iter()
        .chain(counters)
        .chain(wear::finding_for(
            reading.metrics.percentage_used,
            SSD_REPLACE_PERCENT_USED,
        ))
        .collect()
}

#[cfg(test)]
mod tests;
