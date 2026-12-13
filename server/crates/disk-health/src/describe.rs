use std::collections::BTreeSet;

use protocol::{DiskHealth, DiskRole, Finding};

use crate::assess::{Assessment, health_set_by};
use crate::codes;

/// How every finding message names its disk, so an alert can name it properly instead.
pub(crate) const DISK: &str = "The disk";
/// How a further finding in an alert names the disk.
const SAME_DISK: &str = "It";
const WATCH_ADVICE: &str = "Keep an eye on it and check that your backup is current.";
const REPLACE_ADVICE: &str = "Plan to replace it and check that your backup is current.";
const FAILING_ADVICE: &str = "Back up now and replace it.";
const UNKNOWN_ADVICE: &str = "Run homespace-ctl disks on the host to see why.";
const DECIMAL_UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
const UNIT_STEP: f64 = 1000.0;
/// Sizes below this many units keep one decimal, as vendors write 1.9 TB but 12 TB.
const ONE_DECIMAL_BELOW: f64 = 10.0;

/// What an administrator recognises: "The data disk (WD Red 4 TB)".
pub fn disk_label(roles: &[DiskRole], model: Option<&str>, capacity_bytes: Option<u64>) -> String {
    let details = [model.map(str::to_owned), capacity_bytes.map(decimal_size)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    match (role_names(roles), details.is_empty()) {
        (Some(roles), false) => format!("The {roles} disk ({details})"),
        (Some(roles), true) => format!("The {roles} disk"),
        (None, false) => format!("The disk ({details})"),
        (None, true) => "A disk".to_owned(),
    }
}

/// The alert text for an assessment: the findings that set its level, then what to do.
pub fn health_message(label: &str, assessment: &Assessment) -> String {
    let sentences: Vec<String> = level_setting_messages(assessment)
        .enumerate()
        .map(|(index, message)| {
            let subject = if index == 0 { label } else { SAME_DISK };
            naming(message, subject)
        })
        .collect();
    let opening = if sentences.is_empty() {
        format!("{label} {}.", plain_state(assessment.health))
    } else {
        sentences.join(" ")
    };
    match advice(assessment.health) {
        Some(advice) => format!("{opening} {advice}"),
        None => opening,
    }
}

/// One finding as an alert sentence that names the disk: "The data disk (WD Red 4 TB) has ...".
pub fn finding_message(label: &str, finding: &Finding) -> String {
    naming(&finding.message, label)
}

fn level_setting_messages(assessment: &Assessment) -> impl Iterator<Item = &str> {
    assessment
        .findings
        .iter()
        .filter(move |finding| match assessment.health {
            DiskHealth::Unknown => finding.code == codes::UNMONITORED,
            health => health_set_by(finding) == Some(health),
        })
        .map(|finding| finding.message.as_str())
}

fn naming(message: &str, subject: &str) -> String {
    message
        .strip_prefix(DISK)
        .map_or_else(|| message.to_owned(), |rest| format!("{subject}{rest}"))
}

fn plain_state(health: DiskHealth) -> &'static str {
    match health {
        DiskHealth::Ok => "is healthy",
        DiskHealth::Unknown => "has no health data",
        DiskHealth::Watch | DiskHealth::Replace | DiskHealth::Failing => "needs attention",
    }
}

fn advice(health: DiskHealth) -> Option<&'static str> {
    match health {
        DiskHealth::Ok => None,
        DiskHealth::Unknown => Some(UNKNOWN_ADVICE),
        DiskHealth::Watch => Some(WATCH_ADVICE),
        DiskHealth::Replace => Some(REPLACE_ADVICE),
        DiskHealth::Failing => Some(FAILING_ADVICE),
    }
}

/// "data", "data and database", "data, database and system".
fn role_names(roles: &[DiskRole]) -> Option<String> {
    let names: Vec<&str> = roles
        .iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|role| role_name(*role))
        .collect();
    let (last, rest) = names.split_last()?;
    Some(if rest.is_empty() {
        (*last).to_owned()
    } else {
        format!("{} and {last}", rest.join(", "))
    })
}

fn role_name(role: DiskRole) -> &'static str {
    match role {
        DiskRole::Data => "data",
        DiskRole::Database => "database",
        DiskRole::System => "system",
    }
}

/// Decimal units, as disk vendors count: 4 TB, 500 GB, 1.9 TB.
fn decimal_size(bytes: u64) -> String {
    let (value, unit) = DECIMAL_UNITS.iter().skip(1).fold(
        (bytes as f64, DECIMAL_UNITS[0]),
        |(value, unit), next| {
            if value >= UNIT_STEP {
                (value / UNIT_STEP, next)
            } else {
                (value, unit)
            }
        },
    );
    let number = if value < ONE_DECIMAL_BELOW {
        format!("{value:.1}").trim_end_matches(".0").to_owned()
    } else {
        format!("{value:.0}")
    };
    format!("{number} {unit}")
}

#[cfg(test)]
mod tests {
    use protocol::FindingLevel;

    use super::*;

    const FOUR_TB: u64 = 4_000_787_030_016;

    fn found(level: FindingLevel, code: &str, message: &str) -> Finding {
        Finding {
            level,
            code: code.to_owned(),
            message: message.to_owned(),
        }
    }

    #[test]
    fn a_disk_is_named_by_its_role_model_and_size() {
        assert_eq!(
            disk_label(&[DiskRole::Data], Some("WD Red"), Some(FOUR_TB)),
            "The data disk (WD Red 4 TB)"
        );
    }

    #[test]
    fn roles_are_listed_in_a_fixed_order() {
        assert_eq!(
            disk_label(&[DiskRole::Database, DiskRole::Data], None, None),
            "The data and database disk"
        );
        assert_eq!(
            disk_label(
                &[DiskRole::System, DiskRole::Data, DiskRole::Database],
                None,
                None
            ),
            "The data, database and system disk"
        );
    }

    #[test]
    fn a_disk_without_a_role_is_the_disk_or_a_disk() {
        assert_eq!(disk_label(&[], Some("WD Red"), None), "The disk (WD Red)");
        assert_eq!(disk_label(&[], None, None), "A disk");
    }

    #[test]
    fn a_disk_without_a_model_is_named_by_its_size() {
        assert_eq!(
            disk_label(&[DiskRole::Data], None, Some(FOUR_TB)),
            "The data disk (4 TB)"
        );
    }

    #[test]
    fn sizes_are_rounded_like_vendors_do() {
        assert_eq!(decimal_size(500_107_862_016), "500 GB");
        assert_eq!(decimal_size(1_920_383_410_176), "1.9 TB");
        assert_eq!(decimal_size(12_000_138_625_024), "12 TB");
        assert_eq!(decimal_size(512), "512 B");
    }

    #[test]
    fn an_alert_names_the_disk_and_says_what_to_do() {
        let assessment = Assessment {
            health: DiskHealth::Replace,
            findings: vec![found(
                FindingLevel::Replace,
                codes::REALLOCATED_SECTORS,
                "The disk has 24 reallocated sectors, up from 8 a week ago.",
            )],
        };
        assert_eq!(
            health_message("The data disk (WD Red 4 TB)", &assessment),
            "The data disk (WD Red 4 TB) has 24 reallocated sectors, up from 8 a week ago. \
             Plan to replace it and check that your backup is current."
        );
    }

    #[test]
    fn an_alert_tells_only_the_findings_that_set_its_level() {
        let assessment = Assessment {
            health: DiskHealth::Failing,
            findings: vec![
                found(
                    FindingLevel::Failing,
                    codes::SMART_FAILED,
                    "The disk reports that it is failing.",
                ),
                found(
                    FindingLevel::Failing,
                    codes::SELF_TEST_FAILED,
                    "The disk failed its last self-test.",
                ),
                found(
                    FindingLevel::Watch,
                    codes::PENDING_SECTORS,
                    "The disk has 2 pending sectors.",
                ),
            ],
        };
        assert_eq!(
            health_message("A disk", &assessment),
            "A disk reports that it is failing. It failed its last self-test. Back up now and replace it."
        );
    }

    #[test]
    fn a_watched_disk_is_kept_an_eye_on() {
        let assessment = Assessment {
            health: DiskHealth::Watch,
            findings: vec![found(
                FindingLevel::Watch,
                codes::PENDING_SECTORS,
                "The disk has 2 pending sectors.",
            )],
        };
        assert!(health_message("A disk", &assessment).ends_with(WATCH_ADVICE));
    }

    #[test]
    fn a_single_finding_names_the_disk() {
        let connection = found(
            FindingLevel::Watch,
            codes::CONNECTION,
            "The disk has 37 transfer errors (UDMA CRC), up from 2 a week ago.",
        );
        assert_eq!(
            finding_message("The data disk (WD Elements 4 TB)", &connection),
            "The data disk (WD Elements 4 TB) has 37 transfer errors (UDMA CRC), up from 2 a week ago."
        );
    }

    #[test]
    fn a_connection_problem_does_not_set_the_level() {
        let assessment = Assessment {
            health: DiskHealth::Ok,
            findings: vec![found(
                FindingLevel::Watch,
                codes::CONNECTION,
                "The disk has 3 transfer errors.",
            )],
        };
        assert_eq!(health_message("A disk", &assessment), "A disk is healthy.");
    }

    #[test]
    fn an_unmonitored_disk_says_why() {
        let assessment = crate::assess::unreadable(protocol::DiskReading::Error, None);
        assert_eq!(
            health_message("A disk", &assessment),
            "A disk could not be read, so its health is not monitored. \
             Run homespace-ctl disks on the host to see why."
        );
    }
}
