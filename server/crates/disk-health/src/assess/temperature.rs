use protocol::{DiskKind, Finding, FindingLevel};

use super::finding;
use crate::codes;
use crate::describe::DISK;
use crate::smart::{Metrics, Reading};

const HARD_DISK_LIMIT_C: i32 = 55;
const SOLID_STATE_LIMIT_C: i32 = 70;

struct Limit {
    celsius: i32,
    whose: &'static str,
}

/// Hotter than the drive's own limit, or than the usual limit for its kind, at this check and
/// the one before: a single hot reading is often a burst of work.
pub(super) fn too_hot(reading: &Reading, previous: Option<&Metrics>) -> Option<Finding> {
    let limit = limit(reading)?;
    let now = reading.metrics.temperature_c?;
    let before = previous?.temperature_c?;
    (now > limit.celsius && before > limit.celsius).then(|| {
        finding(
            FindingLevel::Watch,
            codes::TEMPERATURE,
            format!(
                "{DISK} is at {now} °C, above {} of {} °C, for two checks in a row.",
                limit.whose, limit.celsius
            ),
        )
    })
}

fn limit(reading: &Reading) -> Option<Limit> {
    if let Some(celsius) = reading.temperature_limit_c {
        return Some(Limit {
            celsius,
            whose: "its own limit",
        });
    }
    match reading.kind {
        DiskKind::AtaHdd | DiskKind::Scsi => Some(Limit {
            celsius: HARD_DISK_LIMIT_C,
            whose: "the usual limit for a hard disk",
        }),
        DiskKind::AtaSsd | DiskKind::Nvme => Some(Limit {
            celsius: SOLID_STATE_LIMIT_C,
            whose: "the usual limit for an SSD",
        }),
        DiskKind::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{ata_hdd, reading};
    use super::*;

    fn at(celsius: i32) -> Metrics {
        Metrics {
            temperature_c: Some(celsius),
            ..Metrics::default()
        }
    }

    #[test]
    fn a_hard_disk_hot_twice_in_a_row_is_watched() {
        let found = too_hot(&ata_hdd(at(58)), Some(&at(57))).expect("a finding");
        assert_eq!(found.level, FindingLevel::Watch);
        assert_eq!(
            found.message,
            "The disk is at 58 °C, above the usual limit for a hard disk of 55 °C, for two checks in a row."
        );
    }

    #[test]
    fn a_single_hot_check_is_not_a_finding() {
        assert_eq!(too_hot(&ata_hdd(at(58)), Some(&at(40))), None);
        assert_eq!(too_hot(&ata_hdd(at(58)), None), None);
    }

    #[test]
    fn an_ssd_may_run_hotter_than_a_hard_disk() {
        let ssd = reading(DiskKind::Nvme, at(65));
        assert_eq!(too_hot(&ssd, Some(&at(65))), None);
    }

    #[test]
    fn the_drives_own_limit_wins_over_the_usual_one() {
        let hot = Reading {
            temperature_limit_c: Some(50),
            ..ata_hdd(at(52))
        };
        let found = too_hot(&hot, Some(&at(51))).expect("a finding");
        assert!(found.message.contains("above its own limit of 50 °C"));
    }
}
