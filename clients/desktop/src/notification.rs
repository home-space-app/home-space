//! Desktop notifications, which tell about what happens while the window is closed. On Linux
//! through `org.freedesktop.Notifications` on the session bus; on macOS through the notification
//! centre, which asks the user the first time and only knows a bundled app (`Home Space.app`, not
//! `cargo run`); on Windows as balloons from the tray icon, which Windows shows as notifications.
//! Elsewhere they are dropped.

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

#[cfg(target_os = "macos")]
mod imp {
    use std::{
        sync::{Mutex, Once},
        time::Duration,
    };

    use block2::RcBlock;
    use iced::futures::channel::oneshot;
    use objc2::{
        AllocAnyThread, define_class, msg_send,
        rc::Retained,
        runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject},
    };
    use objc2_foundation::{NSArray, NSBundle, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
        UNNotificationPresentationOptions, UNNotificationRequest, UNUserNotificationCenter,
        UNUserNotificationCenterDelegate,
    };

    use super::Notice;

    /// How long a brief notice stays, after which it is taken back from the notification centre.
    const BRIEF: Duration = Duration::from_secs(5);

    pub async fn show(notice: &Notice) {
        let Some(answer) = authorize() else {
            return;
        };
        if !answer.await.unwrap_or(false) {
            return;
        }
        let Some(id) = deliver(notice) else {
            return;
        };
        if notice.brief {
            tokio::time::sleep(BRIEF).await;
            withdraw(&id);
        }
    }

    /// The notification centre; `None` without a bundle, where asking for it raises.
    fn center() -> Option<Retained<UNUserNotificationCenter>> {
        NSBundle::mainBundle().bundleIdentifier()?;
        let center = UNUserNotificationCenter::currentNotificationCenter();
        static DELEGATE: Once = Once::new();
        DELEGATE.call_once(|| {
            let delegate = Delegate::new();
            center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            // The centre does not keep its delegate, which has to live as long as the app.
            std::mem::forget(delegate);
        });
        Some(center)
    }

    /// Asks the user, the first time, whether the app may notify; the answer comes later.
    fn authorize() -> Option<oneshot::Receiver<bool>> {
        let center = center()?;
        let (answer, answered) = oneshot::channel();
        let answer = Mutex::new(Some(answer));
        let handler = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
            if let Some(answer) = answer.lock().ok().and_then(|mut answer| answer.take()) {
                let _ = answer.send(granted.as_bool());
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert,
            &handler,
        );
        Some(answered)
    }

    /// Shows `notice`; the id it is shown under.
    fn deliver(notice: &Notice) -> Option<String> {
        let center = center()?;
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&notice.summary));
        content.setBody(&NSString::from_str(&notice.body));
        let id = uuid::Uuid::new_v4().to_string();
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&id),
            &content,
            None,
        );
        center.addNotificationRequest_withCompletionHandler(&request, None);
        Some(id)
    }

    /// Takes the notice shown under `id` away.
    fn withdraw(id: &str) {
        if let Some(center) = center() {
            let ids = NSArray::from_retained_slice(&[NSString::from_str(id)]);
            center.removeDeliveredNotificationsWithIdentifiers(&ids);
        }
    }

    define_class!(
        /// Has notices shown while the app is in front too: the window has just closed when
        /// the first one tells that the app goes on in the menu bar.
        #[unsafe(super(NSObject))]
        #[name = "HomeSpaceNotificationDelegate"]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                handler.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List,));
            }
        }
    );

    impl Delegate {
        fn new() -> Retained<Self> {
            let this = Self::alloc().set_ivars(());
            unsafe { msg_send![super(this), init] }
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    pub async fn show(notice: &super::Notice) {
        crate::tray::notify(notice);
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod imp {
    pub async fn show(_notice: &super::Notice) {}
}
