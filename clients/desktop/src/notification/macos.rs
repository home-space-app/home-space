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

fn center() -> Option<Retained<UNUserNotificationCenter>> {
    NSBundle::mainBundle().bundleIdentifier()?;
    let center = UNUserNotificationCenter::currentNotificationCenter();
    static DELEGATE: Once = Once::new();
    DELEGATE.call_once(|| {
        let delegate = Delegate::new();
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        std::mem::forget(delegate);
    });
    Some(center)
}

fn authorize() -> Option<oneshot::Receiver<bool>> {
    let center = center()?;
    let (answer, answered) = oneshot::channel();
    let answer = Mutex::new(Some(answer));
    let handler = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
        if let Some(answer) = answer.lock().ok().and_then(|mut answer| answer.take()) {
            let _ = answer.send(granted.as_bool());
        }
    });
    center
        .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &handler);
    Some(answered)
}

fn deliver(notice: &Notice) -> Option<String> {
    let center = center()?;
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(notice.summary()));
    content.setBody(&NSString::from_str(notice.body()));
    let id = uuid::Uuid::new_v4().to_string();
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&id),
        &content,
        None,
    );
    center.addNotificationRequest_withCompletionHandler(&request, None);
    Some(id)
}

fn withdraw(id: &str) {
    if let Some(center) = center() {
        let ids = NSArray::from_retained_slice(&[NSString::from_str(id)]);
        center.removeDeliveredNotificationsWithIdentifiers(&ids);
    }
}

define_class!(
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
            handler
                .call((UNNotificationPresentationOptions::Banner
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
