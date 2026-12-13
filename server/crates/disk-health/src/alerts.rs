use time::{Duration, OffsetDateTime};

use protocol::AlertLevel;

/// How often an unacknowledged alert is sent again while it stays at its level.
pub const REPLACE_REMINDER: Duration = Duration::days(7);
pub const FAILING_REMINDER: Duration = Duration::days(1);

/// An alert that is open now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenAlert {
    pub level: AlertLevel,
    pub last_notified: Option<OffsetDateTime>,
    pub acknowledged: bool,
}

/// What the latest check says about the alert's subject.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observed {
    pub level: AlertLevel,
    /// A counter behind the alert grew since the previous check (reallocated sectors 8 → 24).
    pub got_worse: bool,
}

/// Why the administrators are told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Raised,
    Escalated,
    Worse,
    Reminder,
    Recovered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Store the alert as open at the observed level.
    Open {
        clear_acknowledgement: bool,
    },
    Resolve,
    Keep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub change: Change,
    pub notice: Option<Notice>,
}

/// Decides what happens to one alert after a check: getting worse is told at once, staying bad
/// is told again at [`reminder_interval`] until acknowledged, and an alert that was told is told
/// once more when it resolves.
pub fn decide(
    open: Option<&OpenAlert>,
    observed: Option<Observed>,
    now: OffsetDateTime,
) -> Decision {
    match (open, observed) {
        (None, None) => Decision {
            change: Change::Keep,
            notice: None,
        },
        (None, Some(_)) => Decision {
            change: Change::Open {
                clear_acknowledgement: false,
            },
            notice: Some(Notice::Raised),
        },
        (Some(open), None) => Decision {
            change: Change::Resolve,
            notice: open.last_notified.map(|_| Notice::Recovered),
        },
        (Some(open), Some(observed)) if observed.level > open.level => Decision {
            change: Change::Open {
                clear_acknowledgement: true,
            },
            notice: Some(Notice::Escalated),
        },
        (Some(open), Some(observed)) => Decision {
            change: Change::Open {
                clear_acknowledgement: false,
            },
            notice: if observed.got_worse {
                Some(Notice::Worse)
            } else {
                reminder_due(open, observed.level, now).then_some(Notice::Reminder)
            },
        },
    }
}

/// How often an alert at `level` is repeated; Watch alerts are told once.
pub fn reminder_interval(level: AlertLevel) -> Option<Duration> {
    match level {
        AlertLevel::Watch => None,
        AlertLevel::Replace => Some(REPLACE_REMINDER),
        AlertLevel::Failing => Some(FAILING_REMINDER),
    }
}

fn reminder_due(open: &OpenAlert, level: AlertLevel, now: OffsetDateTime) -> bool {
    !open.acknowledged
        && reminder_interval(level).is_some_and(|every| {
            open.last_notified
                .is_none_or(|notified| now - notified >= every)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

    fn open(level: AlertLevel, notified_ago: Option<Duration>, acknowledged: bool) -> OpenAlert {
        OpenAlert {
            level,
            last_notified: notified_ago.map(|ago| NOW - ago),
            acknowledged,
        }
    }

    fn seen(level: AlertLevel) -> Observed {
        Observed {
            level,
            got_worse: false,
        }
    }

    #[test]
    fn a_new_problem_is_raised_and_told() {
        let decision = decide(None, Some(seen(AlertLevel::Watch)), NOW);
        assert_eq!(decision.notice, Some(Notice::Raised));
        assert!(matches!(decision.change, Change::Open { .. }));
    }

    #[test]
    fn nothing_open_and_nothing_seen_changes_nothing() {
        assert_eq!(
            decide(None, None, NOW),
            Decision {
                change: Change::Keep,
                notice: None
            }
        );
    }

    #[test]
    fn a_higher_level_is_told_and_clears_the_acknowledgement() {
        let alert = open(AlertLevel::Watch, Some(Duration::hours(1)), true);
        let decision = decide(Some(&alert), Some(seen(AlertLevel::Replace)), NOW);
        assert_eq!(decision.notice, Some(Notice::Escalated));
        assert_eq!(
            decision.change,
            Change::Open {
                clear_acknowledgement: true
            }
        );
    }

    #[test]
    fn a_growing_counter_is_told_even_when_acknowledged() {
        let alert = open(AlertLevel::Replace, Some(Duration::hours(1)), true);
        let observed = Observed {
            level: AlertLevel::Replace,
            got_worse: true,
        };
        assert_eq!(
            decide(Some(&alert), Some(observed), NOW).notice,
            Some(Notice::Worse)
        );
    }

    #[test]
    fn a_replace_alert_is_repeated_after_a_week() {
        let alert = open(AlertLevel::Replace, Some(REPLACE_REMINDER), false);
        assert_eq!(
            decide(Some(&alert), Some(seen(AlertLevel::Replace)), NOW).notice,
            Some(Notice::Reminder)
        );
    }

    #[test]
    fn a_replace_alert_is_not_repeated_within_the_week() {
        let alert = open(AlertLevel::Replace, Some(Duration::days(6)), false);
        assert_eq!(
            decide(Some(&alert), Some(seen(AlertLevel::Replace)), NOW).notice,
            None
        );
    }

    #[test]
    fn a_failing_alert_is_repeated_daily() {
        let alert = open(AlertLevel::Failing, Some(FAILING_REMINDER), false);
        assert_eq!(
            decide(Some(&alert), Some(seen(AlertLevel::Failing)), NOW).notice,
            Some(Notice::Reminder)
        );
    }

    #[test]
    fn an_acknowledged_alert_is_not_repeated() {
        let alert = open(AlertLevel::Failing, Some(Duration::days(30)), true);
        assert_eq!(
            decide(Some(&alert), Some(seen(AlertLevel::Failing)), NOW).notice,
            None
        );
    }

    #[test]
    fn a_watch_alert_is_never_repeated() {
        let alert = open(AlertLevel::Watch, Some(Duration::days(365)), false);
        assert_eq!(
            decide(Some(&alert), Some(seen(AlertLevel::Watch)), NOW).notice,
            None
        );
    }

    #[test]
    fn a_lower_level_is_stored_quietly() {
        let alert = open(AlertLevel::Failing, Some(Duration::hours(1)), false);
        let decision = decide(Some(&alert), Some(seen(AlertLevel::Replace)), NOW);
        assert_eq!(decision.notice, None);
        assert!(matches!(decision.change, Change::Open { .. }));
    }

    #[test]
    fn a_told_alert_that_clears_is_told_as_recovered() {
        let alert = open(AlertLevel::Replace, Some(Duration::days(2)), false);
        assert_eq!(
            decide(Some(&alert), None, NOW),
            Decision {
                change: Change::Resolve,
                notice: Some(Notice::Recovered)
            }
        );
    }

    #[test]
    fn an_untold_alert_resolves_quietly() {
        let alert = open(AlertLevel::Watch, None, false);
        assert_eq!(decide(Some(&alert), None, NOW).notice, None);
    }
}
