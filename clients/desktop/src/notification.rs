//! Desktop notifications, which tell about what happens while the window is closed. Linux only for
//! now, through `org.freedesktop.Notifications` on the session bus; elsewhere they are dropped.

/// A notification: a headline and a line under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub summary: String,
    pub body: String,
    /// Shown only briefly and not kept in the desktop's list of notifications.
    pub brief: bool,
}

impl Notice {
    pub fn new(summary: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            summary: summary.into(),
            body: body.into(),
            brief: false,
        }
    }

    /// The notice, shown only briefly: it tells, and is of no use once read.
    pub fn brief(self) -> Self {
        Self {
            brief: true,
            ..self
        }
    }
}

/// Shows `notice`; one that cannot be shown is dropped.
pub async fn show(notice: Notice) {
    imp::show(&notice).await;
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;

    use zbus::{Connection, zvariant::Value};

    use super::Notice;
    use crate::APP_TITLE;

    const SERVICE: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";
    /// The server's default time on screen.
    const DEFAULT_TIMEOUT: i32 = -1;
    /// The time on screen of a brief notice, in milliseconds. GNOME keeps its own, but drops a
    /// transient notice from its list.
    const BRIEF_TIMEOUT: i32 = 3_000;

    pub async fn show(notice: &Notice) {
        let _ = notify(notice).await;
    }

    async fn notify(notice: &Notice) -> zbus::Result<()> {
        let connection = Connection::session().await?;
        let app_id = crate::app_id();
        // The desktop entry lets the desktop group the notifications under the app.
        let mut hints = HashMap::from([("desktop-entry", Value::from(app_id.as_str()))]);
        let timeout = if notice.brief {
            hints.insert("transient", Value::from(true));
            BRIEF_TIMEOUT
        } else {
            DEFAULT_TIMEOUT
        };
        let actions: Vec<&str> = Vec::new();
        connection
            .call_method(
                Some(SERVICE),
                PATH,
                Some(SERVICE),
                "Notify",
                &(
                    APP_TITLE,
                    0u32,
                    app_id.as_str(),
                    notice.summary.as_str(),
                    notice.body.as_str(),
                    actions,
                    hints,
                    timeout,
                ),
            )
            .await?;
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub async fn show(_notice: &super::Notice) {}
}
