use time::{Duration, OffsetDateTime};

use super::Sample;
use crate::smart::Metrics;

/// "Grew" and "grows" in the rules: compared with the oldest check of the last 30 days.
pub(super) const GROWTH_WINDOW: Duration = Duration::days(30);
/// "Grew by … in 7 days".
pub(super) const FAST_GROWTH_WINDOW: Duration = Duration::days(7);
/// "Still above zero after 7 days".
pub(super) const LINGERING_PERIOD: Duration = Duration::days(7);
const DAYS_PER_WEEK: i64 = 7;
const DAYS_PER_MONTH: i64 = 30;

pub(super) type Counter = fn(&Metrics) -> Option<u64>;

/// A counter's value at an earlier check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Earlier {
    pub value: u64,
    pub taken_at: OffsetDateTime,
}

/// The disk's earlier checks, oldest first, seen from `now`.
pub(super) struct Trend<'a> {
    history: &'a [Sample],
    now: OffsetDateTime,
}

impl<'a> Trend<'a> {
    pub(super) fn new(history: &'a [Sample], now: OffsetDateTime) -> Self {
        Self { history, now }
    }

    pub(super) fn previous(&self) -> Option<&'a Metrics> {
        self.history.last().map(|sample| &sample.metrics)
    }

    /// The oldest value of `counter` within `window` before now, which growth is measured from.
    pub(super) fn baseline(&self, counter: Counter, window: Duration) -> Option<Earlier> {
        let since = self.now - window;
        self.history
            .iter()
            .filter(|sample| sample.taken_at >= since)
            .find_map(|sample| {
                counter(&sample.metrics).map(|value| Earlier {
                    value,
                    taken_at: sample.taken_at,
                })
            })
    }

    /// Whether `counter` was above zero at a check at least `period` ago and at every check since.
    pub(super) fn above_zero_for(&self, counter: Counter, period: Duration) -> bool {
        let start = self.now - period;
        let split = self
            .history
            .partition_point(|sample| sample.taken_at <= start);
        let (before, since) = self.history.split_at(split);
        let above_zero = |sample: &Sample| counter(&sample.metrics).is_some_and(|value| value > 0);
        before.last().is_some_and(above_zero) && since.iter().all(above_zero)
    }

    /// "a week ago", "yesterday": how long ago `taken_at` was, in words.
    pub(super) fn ago(&self, taken_at: OffsetDateTime) -> String {
        let elapsed = self.now - taken_at;
        match elapsed.whole_days() {
            ..=0 => "earlier today".to_owned(),
            1 => "yesterday".to_owned(),
            _ => format!("{} ago", span_in_words(elapsed)),
        }
    }
}

/// "a week", "3 days": a span rounded down to the unit an administrator thinks in.
pub(super) fn span_in_words(span: Duration) -> String {
    let days = span.whole_days();
    if days < 1 {
        "less than a day".to_owned()
    } else if days == 1 {
        "a day".to_owned()
    } else if days < DAYS_PER_WEEK {
        format!("{days} days")
    } else if days < 2 * DAYS_PER_WEEK {
        "a week".to_owned()
    } else if days < DAYS_PER_MONTH {
        format!("{} weeks", days / DAYS_PER_WEEK)
    } else if days < 2 * DAYS_PER_MONTH {
        "a month".to_owned()
    } else {
        format!("{} months", days / DAYS_PER_MONTH)
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{NOW, sample};
    use super::*;

    fn pending(value: u64) -> Metrics {
        Metrics {
            pending: Some(value),
            ..Metrics::default()
        }
    }

    const PENDING: Counter = |metrics| metrics.pending;

    #[test]
    fn the_baseline_is_the_oldest_check_inside_the_window() {
        let history = [
            sample(40, pending(1)),
            sample(20, pending(2)),
            sample(5, pending(3)),
        ];
        let baseline = Trend::new(&history, NOW).baseline(PENDING, GROWTH_WINDOW);
        assert_eq!(baseline.map(|earlier| earlier.value), Some(2));
    }

    #[test]
    fn there_is_no_baseline_without_checks_in_the_window() {
        let history = [sample(40, pending(1))];
        assert_eq!(
            Trend::new(&history, NOW).baseline(PENDING, GROWTH_WINDOW),
            None
        );
    }

    #[test]
    fn a_counter_above_zero_since_before_the_period_lingers() {
        let history = [sample(8, pending(2)), sample(3, pending(2))];
        assert!(Trend::new(&history, NOW).above_zero_for(PENDING, LINGERING_PERIOD));
    }

    #[test]
    fn a_counter_that_was_zero_in_between_does_not_linger() {
        let history = [sample(8, pending(2)), sample(3, pending(0))];
        assert!(!Trend::new(&history, NOW).above_zero_for(PENDING, LINGERING_PERIOD));
    }

    #[test]
    fn a_counter_seen_only_recently_does_not_linger() {
        let history = [sample(3, pending(2))];
        assert!(!Trend::new(&history, NOW).above_zero_for(PENDING, LINGERING_PERIOD));
    }

    #[test]
    fn spans_are_told_in_words() {
        let trend = Trend::new(&[], NOW);
        assert_eq!(trend.ago(NOW - Duration::hours(3)), "earlier today");
        assert_eq!(trend.ago(NOW - Duration::days(1)), "yesterday");
        assert_eq!(trend.ago(NOW - Duration::days(3)), "3 days ago");
        assert_eq!(trend.ago(NOW - Duration::days(7)), "a week ago");
        assert_eq!(trend.ago(NOW - Duration::days(29)), "4 weeks ago");
        assert_eq!(trend.ago(NOW - Duration::days(45)), "a month ago");
        assert_eq!(trend.ago(NOW - Duration::days(95)), "3 months ago");
    }
}
