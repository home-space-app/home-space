use iced::Subscription;

use super::{Event, Look};

pub fn window_shown(_shown: bool) {}

/// No tray icon runs on this system, so there is never a handle.
#[derive(Debug, Clone)]
pub enum Handle {}

impl Handle {
    pub async fn show(self, _look: Look) {
        match self {}
    }
}

pub fn subscription() -> Subscription<Event> {
    Subscription::none()
}
