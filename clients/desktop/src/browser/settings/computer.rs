//! The settings' This computer tab: what the app does here in the background. Closing the window
//! can leave it running in the tray, whose icon can be coloured or monochrome, it can start at
//! login, and it can notify while the window is closed. The choices are kept on this computer (`background_prefs`), never on the server.

use iced::{
    Alignment, Element, Length, Task,
    widget::{Column, column, row, text},
};

use super::{card, para};
use crate::{
    autostart,
    background_prefs::{BackgroundPrefs, TrayIcon},
    browser::parts::{self, switch},
    icons::Icon,
    theme, tray,
};

const ROW_GAP: f32 = 16.0;
const LINE_GAP: f32 = 2.0;
const IN_THE_BACKGROUND: &str = "In the background";
#[cfg(not(target_os = "macos"))]
const TRAY: &str = "Keep running in the tray";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const TRAY_NOTE: &str = "Closing the window leaves Home Space syncing in the background. Open it \
                         again, pause the sync or quit from its icon in the tray. Needs a desktop \
                         with a tray, such as KDE, or GNOME with the AppIndicator extension.";
#[cfg(target_os = "windows")]
const TRAY_NOTE: &str = "Closing the window leaves Home Space syncing in the background. Open it \
                         again, pause the sync or quit from its icon in the tray, at the end of \
                         the taskbar.";
#[cfg(target_os = "macos")]
const TRAY: &str = "Keep running in the menu bar";
#[cfg(target_os = "macos")]
const TRAY_NOTE: &str = "Closing the window leaves Home Space syncing in the background, out of \
                         the Dock. Open it again, pause the sync or quit from its icon in the \
                         menu bar.";
#[cfg(not(target_os = "macos"))]
const MONOCHROME: &str = "Monochrome tray icon";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const MONOCHROME_NOTE: &str = "A plain house, light or dark to suit the panel, like most icons in \
                               the tray. Off, the tray shows the app's coloured icon.";
#[cfg(target_os = "windows")]
const MONOCHROME_NOTE: &str = "A plain house, white or black to suit the taskbar. Off, the tray \
                               shows the app's coloured icon.";
#[cfg(target_os = "macos")]
const MONOCHROME: &str = "Monochrome menu bar icon";
#[cfg(target_os = "macos")]
const MONOCHROME_NOTE: &str = "A plain house in the colour of the menu bar, like most icons \
                               there. Off, the menu bar shows the app's coloured icon.";
const START_AT_LOGIN: &str = "Start at login";
#[cfg(not(target_os = "macos"))]
const START_AT_LOGIN_NOTE: &str = "Home Space starts in the tray when you log in to this computer.";
#[cfg(target_os = "macos")]
const START_AT_LOGIN_NOTE: &str =
    "Home Space starts in the menu bar when you log in to this computer.";
const NOTIFICATIONS: &str = "Notifications";
const NOTIFICATIONS_NOTE: &str =
    "While the window is closed, tell me about files sent to this computer and sync problems.";
const NOTHING_HERE: &str = "There is nothing to set for this computer on this system yet.";

#[derive(Debug, Clone)]
pub enum Message {
    SetTray(bool),
    SetMonochrome(bool),
    SetStartAtLogin(bool),
    /// What the system answered starting at login, or not.
    StartAtLoginSet(bool, Result<(), String>),
    SetNotifications(bool),
}

/// The tab, with the choices as saved.
pub struct State {
    prefs: BackgroundPrefs,
    /// Set while the system is asked to start the app at login, or not to.
    asking: bool,
    error: Option<String>,
}

impl State {
    pub fn new() -> Self {
        Self {
            prefs: BackgroundPrefs::load(),
            asking: false,
            error: None,
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SetTray(on) => self.change(|prefs| prefs.tray = on),
            Message::SetNotifications(on) => self.change(|prefs| prefs.notifications = on),
            Message::SetMonochrome(on) => self.change(|prefs| {
                prefs.tray_icon = Some(if on {
                    TrayIcon::Monochrome
                } else {
                    TrayIcon::Colour
                });
            }),
            Message::SetStartAtLogin(on) => {
                self.asking = true;
                self.error = None;
                return Task::perform(autostart::set(on), move |result| {
                    Message::StartAtLoginSet(on, result)
                });
            }
            Message::StartAtLoginSet(on, result) => {
                self.asking = false;
                match result {
                    Ok(()) => self.change(|prefs| prefs.start_at_login = on),
                    Err(error) => self.error = Some(error),
                }
            }
        }
        Task::none()
    }

    /// Saves one choice over what is saved now, which the app changes too.
    fn change(&mut self, choose: impl FnOnce(&mut BackgroundPrefs)) {
        let mut prefs = BackgroundPrefs::load();
        choose(&mut prefs);
        self.error = prefs.save().err();
        self.prefs = prefs;
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut body = Column::new().spacing(ROW_GAP);
        if let Some(error) = &self.error {
            body = body.push(parts::alert_error(Icon::Error, error.as_str(), None));
        }
        if tray::SUPPORTED {
            body = body.push(choice(
                TRAY,
                TRAY_NOTE,
                self.prefs.tray,
                Some(Message::SetTray(!self.prefs.tray)),
            ));
        }
        if tray::SUPPORTED {
            let on = self.prefs.monochrome_tray();
            body = body.push(choice(
                MONOCHROME,
                MONOCHROME_NOTE,
                on,
                Some(Message::SetMonochrome(!on)),
            ));
        }
        if autostart::SUPPORTED {
            let on = self.prefs.start_at_login;
            body = body.push(choice(
                START_AT_LOGIN,
                START_AT_LOGIN_NOTE,
                on,
                (!self.asking).then_some(Message::SetStartAtLogin(!on)),
            ));
        }
        if tray::SUPPORTED {
            body = body.push(choice(
                NOTIFICATIONS,
                NOTIFICATIONS_NOTE,
                self.prefs.notifications,
                Some(Message::SetNotifications(!self.prefs.notifications)),
            ));
        }
        if !tray::SUPPORTED && !autostart::SUPPORTED {
            body = body.push(para(NOTHING_HERE));
        }
        card(IN_THE_BACKGROUND, body)
    }
}

/// A choice with what it does under it, and its switch; `None` holds the switch while the
/// last flip is being made.
fn choice<'a>(
    title: &'a str,
    note: &'a str,
    on: bool,
    flip: Option<Message>,
) -> Element<'a, Message> {
    let lines = column![text(title).font(theme::MEDIUM), para(note)]
        .spacing(LINE_GAP)
        .width(Length::Fill);
    row![lines, switch(on, flip)]
        .spacing(ROW_GAP)
        .align_y(Alignment::Center)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_shows_where_the_system_has_it() {
        let state = State {
            prefs: BackgroundPrefs::default(),
            asking: false,
            error: None,
        };
        let mut ui = iced_test::simulator(state.view());
        assert_eq!(ui.find(TRAY).is_ok(), tray::SUPPORTED);
        assert_eq!(ui.find(MONOCHROME).is_ok(), tray::SUPPORTED);
        assert_eq!(ui.find(START_AT_LOGIN).is_ok(), autostart::SUPPORTED);
        assert_eq!(ui.find(NOTIFICATIONS).is_ok(), tray::SUPPORTED);
    }

    #[test]
    fn a_refused_start_at_login_is_told_and_not_kept() {
        let mut state = State::new();
        let before = state.prefs.start_at_login;
        let _ = state.update(Message::StartAtLoginSet(
            !before,
            Err("not allowed".to_owned()),
        ));
        assert_eq!(state.prefs.start_at_login, before);
        assert_eq!(state.error.as_deref(), Some("not allowed"));
    }
}
