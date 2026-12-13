use protocol::{Finding, FindingLevel};

use super::finding;
use crate::codes;
use crate::describe::DISK;

/// Percentage of the rated endurance used from which a solid-state disk is watched.
pub(super) const WATCH_PERCENT_USED: u8 = 80;

/// Wear of an SSD or NVMe disk, replaced from `replace_at` percent of its rated endurance.
pub(super) fn finding_for(percentage_used: Option<u8>, replace_at: u8) -> Option<Finding> {
    let used = percentage_used?;
    let level = if used >= replace_at {
        FindingLevel::Replace
    } else if used >= WATCH_PERCENT_USED {
        FindingLevel::Watch
    } else {
        return None;
    };
    Some(finding(
        level,
        codes::WEAR,
        format!("{DISK} has used {used}% of its rated write endurance."),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLACE_AT: u8 = 95;

    #[test]
    fn little_wear_finds_nothing() {
        assert_eq!(finding_for(Some(WATCH_PERCENT_USED - 1), REPLACE_AT), None);
    }

    #[test]
    fn wear_from_eighty_percent_is_watched() {
        let found = finding_for(Some(WATCH_PERCENT_USED), REPLACE_AT).expect("a finding");
        assert_eq!(found.level, FindingLevel::Watch);
        assert_eq!(
            found.message,
            "The disk has used 80% of its rated write endurance."
        );
    }

    #[test]
    fn wear_at_the_replace_mark_is_replace() {
        let found = finding_for(Some(REPLACE_AT), REPLACE_AT).expect("a finding");
        assert_eq!(found.level, FindingLevel::Replace);
    }

    #[test]
    fn unknown_wear_finds_nothing() {
        assert_eq!(finding_for(None, REPLACE_AT), None);
    }
}
