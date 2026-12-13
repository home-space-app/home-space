use time::OffsetDateTime;

use db::{AlertWrite, StoredAlert};
use disk_health::{Change, Observed, OpenAlert, decide};
use protocol::{AlertKind, AlertLevel, Event};

use crate::notify::{Notification, Reason};
use crate::{Monitor, MonitorError};

/// What the latest check says about one alert's subject.
pub(crate) struct Check<'a> {
    pub kind: AlertKind,
    pub subject: &'a str,
    pub observed: Option<Observed>,
    pub message: &'a str,
    /// Watch alerts about a disk the server does not use stay in the apps: no webhook.
    pub watch_stays_in_apps: bool,
}

impl Monitor {
    /// Opens, updates or resolves the alert the check calls for, and tells the administrators
    /// when `disk_health::decide` says so.
    pub(crate) async fn update_alert(
        &self,
        check: &Check<'_>,
        now: OffsetDateTime,
    ) -> Result<(), MonitorError> {
        let open = self.db.open_alert(check.kind, check.subject).await?;
        let decision = decide(open.as_ref().map(open_alert).as_ref(), check.observed, now);
        match (decision.change, check.observed) {
            (
                Change::Open {
                    clear_acknowledgement,
                },
                Some(observed),
            ) => {
                self.db
                    .save_alert(&AlertWrite {
                        kind: check.kind,
                        subject: check.subject,
                        level: observed.level,
                        message: check.message,
                        at: now,
                        notified: decision.notice.is_some(),
                        clear_acknowledgement,
                    })
                    .await?;
            }
            (Change::Resolve, _) => {
                self.db
                    .resolve_alert(check.kind, check.subject, now)
                    .await?;
            }
            (Change::Open { .. } | Change::Keep, _) => {}
        }
        if let Some(notice) = decision.notice {
            self.tell_about(check, open.as_ref(), notice.into()).await;
        }
        if decision.notice.is_some() || decision.change == Change::Resolve {
            self.publish_alerts_changed().await?;
        }
        Ok(())
    }

    async fn tell_about(&self, check: &Check<'_>, open: Option<&StoredAlert>, reason: Reason) {
        let told = match (check.observed, open) {
            (Some(observed), _) => Some((observed.level, check.message)),
            (None, Some(open)) => Some((open.level, open.message.as_str())),
            (None, None) => None,
        };
        let Some((level, message)) = told else {
            return;
        };
        let notification = Notification::about(check.kind, level, reason, message);
        log_notification(&notification, check.subject);
        if !(check.watch_stays_in_apps && level == AlertLevel::Watch) {
            self.notifier.send(&notification).await;
        }
    }

    /// Tells the operator's administrators' apps to reload the alerts.
    pub(crate) async fn publish_alerts_changed(&self) -> Result<(), MonitorError> {
        for admin in self.db.operator_admins().await? {
            self.hub.publish(admin, Event::ServerAlertsChanged);
        }
        Ok(())
    }
}

fn open_alert(stored: &StoredAlert) -> OpenAlert {
    OpenAlert {
        level: stored.level,
        last_notified: stored.last_notified,
        acknowledged: stored.acknowledged_at.is_some(),
    }
}

fn log_notification(notification: &Notification, subject: &str) {
    let kind = notification.kind;
    let reason = notification.reason;
    let message = notification.message.as_str();
    if notification.level == AlertLevel::Failing && reason != Reason::Recovered {
        tracing::error!(?kind, subject, ?reason, "{message}");
    } else {
        tracing::warn!(?kind, subject, ?reason, "{message}");
    }
}
