use std::time::Duration;

use protocol::{AlertKind, AlertLevel, ChannelResult};

const WEBHOOK_TIMEOUT: Duration = Duration::from_secs(10);
const WEBHOOK_CHANNEL: &str = "webhook";
const NTFY_TITLE: &str = "Title";
const NTFY_PRIORITY: &str = "Priority";
const NTFY_TAGS: &str = "Tags";
const TEST_TITLE: &str = "Home Space: test notification";
const TEST_MESSAGE: &str =
    "This is a test from your Home Space server. Its alerts about disks will arrive like this.";

/// How the webhook's body is shaped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebhookFormat {
    /// A JSON object, for Gotify, Home Assistant and scripts.
    Json,
    /// ntfy's headers and plain-text body, for push to a phone through the ntfy app.
    Ntfy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebhookConfig {
    pub url: String,
    pub format: WebhookFormat,
}

/// Why the administrators are told; mirrors `disk_health::Notice` plus a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    Raised,
    Escalated,
    Worse,
    Reminder,
    Recovered,
    Test,
}

impl Reason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Raised => "raised",
            Self::Escalated => "escalated",
            Self::Worse => "worse",
            Self::Reminder => "reminder",
            Self::Recovered => "recovered",
            Self::Test => "test",
        }
    }
}

impl From<disk_health::Notice> for Reason {
    fn from(notice: disk_health::Notice) -> Self {
        match notice {
            disk_health::Notice::Raised => Self::Raised,
            disk_health::Notice::Escalated => Self::Escalated,
            disk_health::Notice::Worse => Self::Worse,
            disk_health::Notice::Reminder => Self::Reminder,
            disk_health::Notice::Recovered => Self::Recovered,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notification {
    pub title: String,
    pub message: String,
    pub kind: Option<AlertKind>,
    pub level: AlertLevel,
    pub reason: Reason,
}

impl Notification {
    pub(crate) fn about(kind: AlertKind, level: AlertLevel, reason: Reason, message: &str) -> Self {
        Self {
            title: title(level, reason).to_owned(),
            message: if reason == Reason::Recovered {
                format!("Resolved: {message}")
            } else {
                message.to_owned()
            },
            kind: Some(kind),
            level,
            reason,
        }
    }

    fn test() -> Self {
        Self {
            title: TEST_TITLE.to_owned(),
            message: TEST_MESSAGE.to_owned(),
            kind: None,
            level: AlertLevel::Watch,
            reason: Reason::Test,
        }
    }
}

fn title(level: AlertLevel, reason: Reason) -> &'static str {
    match (reason, level) {
        (Reason::Recovered, _) => "Home Space: resolved",
        (Reason::Test, _) => TEST_TITLE,
        (_, AlertLevel::Failing) => "Home Space: a disk is failing",
        (_, AlertLevel::Replace) => "Home Space: action needed",
        (_, AlertLevel::Watch) => "Home Space: worth a look",
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum NotifyError {
    #[error("sending the webhook failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("the webhook answered {0}")]
    Status(reqwest::StatusCode),
}

#[derive(Clone, Debug)]
pub(crate) struct Notifier {
    client: reqwest::Client,
    webhook: Option<WebhookConfig>,
}

impl Notifier {
    pub(crate) fn new(webhook: Option<WebhookConfig>) -> Self {
        Self {
            client: reqwest::Client::new(),
            webhook,
        }
    }

    /// Sends through every out-of-band channel; a failure is logged, never returned, so a
    /// broken webhook does not stop the checks.
    pub(crate) async fn send(&self, notification: &Notification) {
        if let Some(Err(err)) = self.send_webhook(notification).await {
            tracing::warn!(error = %err, "the alert webhook failed");
        }
    }

    pub(crate) async fn send_test(&self) -> Vec<ChannelResult> {
        self.send_webhook(&Notification::test())
            .await
            .map(|outcome| ChannelResult {
                channel: WEBHOOK_CHANNEL.to_owned(),
                error: outcome.err().map(|err| err.to_string()),
            })
            .into_iter()
            .collect()
    }

    async fn send_webhook(&self, notification: &Notification) -> Option<Result<(), NotifyError>> {
        let webhook = self.webhook.as_ref()?;
        let request = match webhook.format {
            WebhookFormat::Json => self.json_request(&webhook.url, notification),
            WebhookFormat::Ntfy => self.ntfy_request(&webhook.url, notification),
        };
        Some(deliver(request).await)
    }

    fn json_request(&self, url: &str, notification: &Notification) -> reqwest::RequestBuilder {
        self.client.post(url).json(&serde_json::json!({
            "title": notification.title,
            "message": notification.message,
            "kind": notification.kind,
            "level": notification.level,
            "reason": notification.reason.as_str(),
        }))
    }

    fn ntfy_request(&self, url: &str, notification: &Notification) -> reqwest::RequestBuilder {
        self.client
            .post(url)
            .header(NTFY_TITLE, &notification.title)
            .header(NTFY_PRIORITY, ntfy_priority(notification))
            .header(NTFY_TAGS, ntfy_tag(notification))
            .body(notification.message.clone())
    }
}

async fn deliver(request: reqwest::RequestBuilder) -> Result<(), NotifyError> {
    let response = request.timeout(WEBHOOK_TIMEOUT).send().await?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(NotifyError::Status(response.status()))
    }
}

fn ntfy_priority(notification: &Notification) -> &'static str {
    match (notification.reason, notification.level) {
        (Reason::Recovered | Reason::Test, _) | (_, AlertLevel::Watch) => "default",
        (_, AlertLevel::Replace) => "high",
        (_, AlertLevel::Failing) => "urgent",
    }
}

fn ntfy_tag(notification: &Notification) -> &'static str {
    match (notification.reason, notification.level) {
        (Reason::Recovered, _) => "white_check_mark",
        (Reason::Test, _) => "bell",
        (_, AlertLevel::Watch) => "eyes",
        (_, AlertLevel::Replace) => "warning",
        (_, AlertLevel::Failing) => "rotating_light",
    }
}

#[cfg(test)]
mod tests {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_partial_json, body_string, header, method},
    };

    use super::*;

    fn failing() -> Notification {
        Notification::about(
            AlertKind::DiskHealth,
            AlertLevel::Failing,
            Reason::Raised,
            "The data disk says it is failing. Back up now and replace it.",
        )
    }

    async fn notifier(server: &MockServer, format: WebhookFormat) -> Notifier {
        Notifier::new(Some(WebhookConfig {
            url: server.uri(),
            format,
        }))
    }

    #[tokio::test]
    async fn ntfy_gets_a_title_priority_tag_and_the_message() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(header(NTFY_TITLE, "Home Space: a disk is failing"))
            .and(header(NTFY_PRIORITY, "urgent"))
            .and(header(NTFY_TAGS, "rotating_light"))
            .and(body_string(failing().message))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let sent = notifier(&server, WebhookFormat::Ntfy)
            .await
            .send_webhook(&failing())
            .await;
        assert!(matches!(sent, Some(Ok(()))));
    }

    #[tokio::test]
    async fn json_carries_the_kind_level_and_reason() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(serde_json::json!({
                "kind": "disk_health",
                "level": "failing",
                "reason": "raised",
            })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let sent = notifier(&server, WebhookFormat::Json)
            .await
            .send_webhook(&failing())
            .await;
        assert!(matches!(sent, Some(Ok(()))));
    }

    #[tokio::test]
    async fn a_refusing_webhook_is_reported_by_the_test() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        let results = notifier(&server, WebhookFormat::Json)
            .await
            .send_test()
            .await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].channel, WEBHOOK_CHANNEL);
        assert!(
            results[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("403"))
        );
    }

    #[tokio::test]
    async fn without_a_webhook_the_test_reaches_no_channel() {
        assert!(Notifier::new(None).send_test().await.is_empty());
    }

    #[test]
    fn a_recovery_says_resolved() {
        let notification = Notification::about(
            AlertKind::DiskMissing,
            AlertLevel::Replace,
            Reason::Recovered,
            "The data disk is missing.",
        );
        assert_eq!(notification.title, "Home Space: resolved");
        assert_eq!(notification.message, "Resolved: The data disk is missing.");
    }
}
