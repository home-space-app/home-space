use time::{Duration, OffsetDateTime};

use db::CollectorRecord;
use disk_health::Observed;
use protocol::{AlertKind, AlertLevel, CollectorState};

use crate::alerting::Check;
use crate::{Monitor, MonitorError};

/// Two missed six-hourly runs and an hour to spare.
pub(crate) const STALE_AFTER: Duration = Duration::hours(13);
/// The subject of the alert about the collector itself.
pub(crate) const COLLECTOR_SUBJECT: &str = "collector";

impl Monitor {
    /// Raises an alert when the host's collector has stopped reporting, and resolves it once a
    /// report arrives.
    pub async fn check(&self, now: OffsetDateTime) -> Result<(), MonitorError> {
        let collector = self.db.disk_collector().await?;
        let state = self.collector_state(collector.as_ref(), now).await;
        let message = stale_message(collector.as_ref(), now);
        let stale = state == CollectorState::Stale || self.never_reported(&state, now);
        let check = Check {
            kind: AlertKind::HealthStale,
            subject: COLLECTOR_SUBJECT,
            observed: stale.then_some(Observed {
                level: AlertLevel::Replace,
                got_worse: false,
            }),
            message: &message,
            watch_stays_in_apps: false,
        };
        self.update_alert(&check, now).await
    }

    pub(crate) async fn collector_state(
        &self,
        collector: Option<&CollectorRecord>,
        now: OffsetDateTime,
    ) -> CollectorState {
        match collector {
            Some(collector) if now - collector.collected_at > STALE_AFTER => CollectorState::Stale,
            Some(_) => CollectorState::Current,
            None if self.drop_dir_exists().await => CollectorState::Waiting,
            None => CollectorState::NotSetUp,
        }
    }

    /// Set up on the host, yet no report since the server started long enough ago.
    fn never_reported(&self, state: &CollectorState, now: OffsetDateTime) -> bool {
        *state == CollectorState::Waiting && now - self.started_at > STALE_AFTER
    }

    async fn drop_dir_exists(&self) -> bool {
        tokio::fs::metadata(&self.drop_dir)
            .await
            .is_ok_and(|metadata| metadata.is_dir())
    }
}

fn stale_message(collector: Option<&CollectorRecord>, now: OffsetDateTime) -> String {
    match collector {
        Some(collector) => format!(
            "No disk health report has arrived for {} hours, so the disks are not being checked. \
             Check the homespace-disks.timer unit on {}.",
            (now - collector.collected_at).whole_hours(),
            collector.host
        ),
        None => "No disk health report has arrived since the server started, so the disks are \
                 not being checked. Run homespace-ctl disks setup on the host."
            .to_owned(),
    }
}
