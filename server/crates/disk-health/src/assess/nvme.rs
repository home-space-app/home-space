use protocol::{Finding, FindingLevel};

use super::counter::{CounterRule, Levels, Noun};
use super::trend::Trend;
use super::{finding, wear};
use crate::codes;
use crate::describe::DISK;
use crate::smart::Reading;

const MEDIA_ERRORS_FAST_GROWTH: u64 = 10;
const REPLACE_PERCENT_USED: u8 = 100;
/// Spare capacity at or below this many times the drive's threshold is watched.
const SPARE_WATCH_FACTOR: u16 = 2;

struct WarningBit {
    bit: u8,
    level: FindingLevel,
    code: &'static str,
    says: &'static str,
}

const WARNING_BITS: [WarningBit; 5] = [
    WarningBit {
        bit: 0,
        level: FindingLevel::Failing,
        code: codes::SPARE_BELOW_THRESHOLD,
        says: "warns that its spare capacity is below its threshold",
    },
    WarningBit {
        bit: 1,
        level: FindingLevel::Watch,
        code: codes::TEMPERATURE_WARNING,
        says: "warns that its temperature is outside its safe range",
    },
    WarningBit {
        bit: 2,
        level: FindingLevel::Failing,
        code: codes::RELIABILITY_DEGRADED,
        says: "warns that its reliability is degraded by media or internal errors",
    },
    WarningBit {
        bit: 3,
        level: FindingLevel::Failing,
        code: codes::READ_ONLY,
        says: "has switched itself to read-only",
    },
    WarningBit {
        bit: 4,
        level: FindingLevel::Watch,
        code: codes::BACKUP_FAILED,
        says: "warns that its volatile memory backup failed",
    },
];

const COUNTER_RULES: [CounterRule; 2] = [
    CounterRule {
        code: codes::MEDIA_ERRORS,
        noun: Noun::new("media error", "media errors"),
        count: |metrics| metrics.media_errors,
        levels: Levels {
            above_zero: Some(FindingLevel::Watch),
            grew: Some(FindingLevel::Replace),
            fast_growth: Some((MEDIA_ERRORS_FAST_GROWTH, FindingLevel::Failing)),
            ..Levels::NONE
        },
        advice: None,
    },
    CounterRule {
        code: codes::UNSAFE_SHUTDOWNS,
        noun: Noun::new("unsafe shutdown", "unsafe shutdowns"),
        count: |metrics| metrics.unsafe_shutdowns,
        levels: Levels {
            grew: Some(FindingLevel::Info),
            ..Levels::NONE
        },
        advice: Some("Usually a power loss or a USB disconnect."),
    },
];

/// The rules for NVMe disks. smartctl's overall verdict is left out: for NVMe it only restates
/// the critical warning bits, which have levels of their own here.
pub(super) fn findings(reading: &Reading, trend: &Trend) -> Vec<Finding> {
    let counters = COUNTER_RULES
        .iter()
        .filter_map(|rule| rule.assess(&reading.metrics, trend));
    critical_warnings(reading.critical_warning.unwrap_or_default())
        .chain(available_spare(reading))
        .chain(wear::finding_for(
            reading.metrics.percentage_used,
            REPLACE_PERCENT_USED,
        ))
        .chain(counters)
        .collect()
}

fn critical_warnings(bits: u8) -> impl Iterator<Item = Finding> {
    WARNING_BITS
        .iter()
        .filter(move |warning| bits & (1 << warning.bit) != 0)
        .map(|warning| {
            finding(
                warning.level,
                warning.code,
                format!("{DISK} {}.", warning.says),
            )
        })
}

fn available_spare(reading: &Reading) -> Option<Finding> {
    let spare = reading.metrics.available_spare?;
    let threshold = reading
        .available_spare_threshold
        .filter(|threshold| *threshold > 0)?;
    let (level, closeness) = if spare <= threshold {
        (FindingLevel::Replace, "at or below")
    } else if u16::from(spare) <= SPARE_WATCH_FACTOR * u16::from(threshold) {
        (FindingLevel::Watch, "close to")
    } else {
        return None;
    };
    Some(finding(
        level,
        codes::AVAILABLE_SPARE,
        format!(
            "{DISK} has {spare}% spare capacity left, {closeness} its threshold of {threshold}%."
        ),
    ))
}

#[cfg(test)]
mod tests {
    use protocol::{DiskHealth, DiskKind};

    use super::super::testing::{assessed, finding_codes, reading, sample};
    use super::*;
    use crate::smart::Metrics;

    fn nvme(metrics: Metrics) -> Reading {
        Reading {
            passed: None,
            critical_warning: Some(0),
            available_spare_threshold: Some(10),
            ..reading(DiskKind::Nvme, metrics)
        }
    }

    fn warning(bits: u8) -> Reading {
        Reading {
            passed: Some(false),
            critical_warning: Some(bits),
            ..nvme(Metrics::default())
        }
    }

    fn spare(percent: u8) -> Metrics {
        Metrics {
            available_spare: Some(percent),
            ..Metrics::default()
        }
    }

    fn media_errors(count: u64) -> Metrics {
        Metrics {
            media_errors: Some(count),
            ..Metrics::default()
        }
    }

    #[test]
    fn a_spare_warning_is_failing() {
        let assessment = assessed(&warning(1), &[]);
        assert_eq!(finding_codes(&assessment), [codes::SPARE_BELOW_THRESHOLD]);
        assert_eq!(assessment.health, DiskHealth::Failing);
    }

    #[test]
    fn degraded_reliability_and_read_only_are_failing() {
        let assessment = assessed(&warning(0b1100), &[]);
        assert_eq!(
            finding_codes(&assessment),
            [codes::RELIABILITY_DEGRADED, codes::READ_ONLY]
        );
    }

    #[test]
    fn a_temperature_warning_is_only_watched_despite_the_failed_verdict() {
        let assessment = assessed(&warning(0b10), &[]);
        assert_eq!(finding_codes(&assessment), [codes::TEMPERATURE_WARNING]);
        assert_eq!(assessment.health, DiskHealth::Watch);
    }

    #[test]
    fn a_failed_memory_backup_is_watched() {
        assert_eq!(assessed(&warning(0b1_0000), &[]).health, DiskHealth::Watch);
    }

    #[test]
    fn spare_close_to_the_threshold_is_watched() {
        let assessment = assessed(&nvme(spare(20)), &[]);
        assert_eq!(assessment.health, DiskHealth::Watch);
        assert_eq!(
            assessment.findings[0].message,
            "The disk has 20% spare capacity left, close to its threshold of 10%."
        );
    }

    #[test]
    fn spare_at_the_threshold_means_replace() {
        assert_eq!(assessed(&nvme(spare(10)), &[]).health, DiskHealth::Replace);
    }

    #[test]
    fn plenty_of_spare_finds_nothing() {
        assert!(assessed(&nvme(spare(100)), &[]).findings.is_empty());
    }

    #[test]
    fn full_rated_wear_means_replace() {
        let worn = Metrics {
            percentage_used: Some(100),
            ..Metrics::default()
        };
        assert_eq!(assessed(&nvme(worn), &[]).health, DiskHealth::Replace);
    }

    #[test]
    fn media_errors_are_watched_then_replace_when_they_grow() {
        assert_eq!(
            assessed(&nvme(media_errors(1)), &[]).health,
            DiskHealth::Watch
        );
        let history = [sample(20, media_errors(1))];
        assert_eq!(
            assessed(&nvme(media_errors(3)), &history).health,
            DiskHealth::Replace
        );
    }

    #[test]
    fn ten_more_media_errors_in_a_week_mean_failing() {
        let history = [sample(5, media_errors(2))];
        assert_eq!(
            assessed(&nvme(media_errors(12)), &history).health,
            DiskHealth::Failing
        );
    }

    #[test]
    fn growing_unsafe_shutdowns_are_told_but_do_not_change_health() {
        let shutdowns = |count| Metrics {
            unsafe_shutdowns: Some(count),
            ..Metrics::default()
        };
        let assessment = assessed(&nvme(shutdowns(12)), &[sample(1, shutdowns(10))]);
        assert_eq!(finding_codes(&assessment), [codes::UNSAFE_SHUTDOWNS]);
        assert_eq!(assessment.findings[0].level, FindingLevel::Info);
        assert_eq!(assessment.health, DiskHealth::Ok);
    }

    #[test]
    fn many_error_log_entries_are_history_only() {
        let logged = Metrics {
            error_log_entries: Some(500),
            ..Metrics::default()
        };
        let history = [sample(1, Metrics::default())];
        assert!(assessed(&nvme(logged), &history).findings.is_empty());
    }
}
