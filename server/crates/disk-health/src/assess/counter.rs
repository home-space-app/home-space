use protocol::{Finding, FindingLevel};

use super::finding;
use super::trend::{
    Counter, Earlier, FAST_GROWTH_WINDOW, GROWTH_WINDOW, LINGERING_PERIOD, Trend, span_in_words,
};
use crate::describe::DISK;
use crate::smart::Metrics;

/// What a counter is called: "1 reallocated sector", "24 reallocated sectors".
#[derive(Clone, Copy, Debug)]
pub(super) struct Noun {
    one: &'static str,
    many: &'static str,
}

impl Noun {
    pub(super) const fn new(one: &'static str, many: &'static str) -> Self {
        Self { one, many }
    }

    fn amount(self, count: u64) -> String {
        let noun = if count == 1 { self.one } else { self.many };
        format!("{count} {noun}")
    }
}

/// The level each sign of a counter raises; `None` where the rule ignores that sign.
#[derive(Clone, Copy, Debug)]
pub(super) struct Levels {
    pub above_zero: Option<FindingLevel>,
    /// The count reached the given number.
    pub at_least: Option<(u64, FindingLevel)>,
    /// The count grew within [`GROWTH_WINDOW`].
    pub grew: Option<FindingLevel>,
    /// The count stayed above zero for [`LINGERING_PERIOD`].
    pub lingering: Option<FindingLevel>,
    /// The count grew by at least the given number within [`FAST_GROWTH_WINDOW`].
    pub fast_growth: Option<(u64, FindingLevel)>,
}

impl Levels {
    pub(super) const NONE: Self = Self {
        above_zero: None,
        at_least: None,
        grew: None,
        lingering: None,
        fast_growth: None,
    };
}

/// A rule over one counter: its levels, its words, and advice appended to its finding.
pub(super) struct CounterRule {
    pub code: &'static str,
    pub noun: Noun,
    pub count: Counter,
    pub levels: Levels,
    pub advice: Option<&'static str>,
}

enum Cause {
    Count,
    Grew(Earlier),
    Lingering,
}

impl CounterRule {
    pub(super) fn assess(&self, metrics: &Metrics, trend: &Trend) -> Option<Finding> {
        let count = (self.count)(metrics)?;
        let (level, cause) = self.worst_cause(count, trend)?;
        Some(finding(
            level,
            self.code,
            self.message(count, &cause, trend),
        ))
    }

    /// The highest level any sign raises; on a tie the first sign listed explains it best.
    fn worst_cause(&self, count: u64, trend: &Trend) -> Option<(FindingLevel, Cause)> {
        [
            self.fast_growth(count, trend),
            self.growth(count, trend),
            self.reached(count),
            self.lingering(count, trend),
            self.above_zero(count),
        ]
        .into_iter()
        .flatten()
        .reduce(|worst, next| if next.0 > worst.0 { next } else { worst })
    }

    fn fast_growth(&self, count: u64, trend: &Trend) -> Option<(FindingLevel, Cause)> {
        let (by, level) = self.levels.fast_growth?;
        let earlier = trend.baseline(self.count, FAST_GROWTH_WINDOW)?;
        (count >= earlier.value.saturating_add(by)).then_some((level, Cause::Grew(earlier)))
    }

    fn growth(&self, count: u64, trend: &Trend) -> Option<(FindingLevel, Cause)> {
        let level = self.levels.grew?;
        let earlier = trend.baseline(self.count, GROWTH_WINDOW)?;
        (count > earlier.value).then_some((level, Cause::Grew(earlier)))
    }

    fn reached(&self, count: u64) -> Option<(FindingLevel, Cause)> {
        let (minimum, level) = self.levels.at_least?;
        (count >= minimum).then_some((level, Cause::Count))
    }

    fn lingering(&self, count: u64, trend: &Trend) -> Option<(FindingLevel, Cause)> {
        let level = self.levels.lingering?;
        (count > 0 && trend.above_zero_for(self.count, LINGERING_PERIOD))
            .then_some((level, Cause::Lingering))
    }

    fn above_zero(&self, count: u64) -> Option<(FindingLevel, Cause)> {
        let level = self.levels.above_zero?;
        (count > 0).then_some((level, Cause::Count))
    }

    fn message(&self, count: u64, cause: &Cause, trend: &Trend) -> String {
        let detail = match cause {
            Cause::Count => String::new(),
            Cause::Grew(earlier) => {
                format!(
                    ", up from {} {}",
                    earlier.value,
                    trend.ago(earlier.taken_at)
                )
            }
            Cause::Lingering => {
                format!(", still there after {}", span_in_words(LINGERING_PERIOD))
            }
        };
        let advice = self
            .advice
            .map(|advice| format!(" {advice}"))
            .unwrap_or_default();
        format!("{DISK} has {}{detail}.{advice}", self.noun.amount(count))
    }
}
