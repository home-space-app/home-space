use std::time::{Duration, Instant};

use iced::{
    Element, Length, Size, Subscription, Task, Theme, theme::Mode, widget::container, window,
};

use crate::{
    WINDOW,
    app_link::{self, AppLink, Handoff},
    background_prefs::BackgroundPrefs,
    browser, color_scheme, login,
    notification::{self, Notice},
    protected, theme, tray,
};

/// How long a start at login waits for the desktop's tray before it opens the window instead.
const TRAY_WAIT_AT_START: Duration = Duration::from_secs(15);
/// How long the window stays closed once the tray went away, which a shell restart brings back.
const TRAY_WAIT: Duration = Duration::from_secs(5);
/// How long the app waits, in the background, to resume a session that could not be resumed.
const RESUME_RETRY: Duration = Duration::from_secs(30);
const SIGNED_OUT: &str = "Not signed in";
const RESUMING: &str = "Cannot reach the server; trying again";
const STILL_RUNNING: &str = "Home Space is still running";
#[cfg(not(target_os = "macos"))]
const STILL_RUNNING_BODY: &str =
    "It keeps your files in sync. Open it again from its icon in the tray, or quit from there.";
#[cfg(target_os = "macos")]
const STILL_RUNNING_BODY: &str =
    "It keeps your files in sync. Open it again from its icon in the menu bar, or quit from there.";

pub struct App {
    screen: Screen,
    /// The system's colour scheme, once it is known.
    mode: Mode,
    /// How the tray icon is drawn, for the user's choice and the colour scheme.
    tray_style: tray::Style,
    /// A `home-space://` link to open once the user is signed in.
    link: Option<AppLink>,
    /// The window, while it is open. With the tray, the app runs on without one.
    window: Option<window::Id>,
    /// The window's last size, which it opens at again.
    size: Size,
    tray: Tray,
    /// Until when a tray that is not there yet may still come, before the window opens instead.
    tray_grace: Instant,
    /// Set once the app is quitting, when no window opens anymore.
    quitting: bool,
}

/// The tray icon as far as the app knows it.
#[derive(Default)]
struct Tray {
    handle: Option<tray::Handle>,
    /// Whether a tray shows the icon now.
    shown: bool,
    /// What the icon shows; `None` until it is told.
    look: Option<tray::Look>,
}

enum Screen {
    Login(login::State),
    Browser(Box<browser::State>),
}

#[derive(Debug, Clone)]
pub enum Message {
    Login(login::Message),
    Browser(browser::Message),
    Mode(Mode),
    /// The window is asked to close: it goes to the tray, or the app quits.
    CloseRequested(window::Id),
    Resized(window::Id, Size),
    /// What a later start handed over.
    Handoff(Handoff),
    Tray(tray::Event),
    /// Opens the window, unless a tray shows the icon by now.
    CheckTray,
}

impl App {
    /// The app, opening `link` once signed in. In the `background` it opens no window, as long as
    /// a tray shows its icon.
    pub fn new(link: Option<AppLink>, background: bool) -> (Self, Task<Message>) {
        let (state, task) = login::State::restoring();
        let hidden = background && tray::SUPPORTED;
        let mut app = Self {
            screen: Screen::Login(state),
            mode: Mode::None,
            tray_style: tray_style(Mode::None),
            link,
            window: None,
            size: WINDOW,
            tray: Tray::default(),
            tray_grace: Instant::now()
                + if hidden {
                    TRAY_WAIT_AT_START
                } else {
                    Duration::ZERO
                },
            quitting: false,
        };
        let window = if hidden {
            tray::window_shown(false);
            later(TRAY_WAIT_AT_START, Message::CheckTray)
        } else {
            app.show_window()
        };
        let mode = color_scheme::current().map(Message::Mode);
        (app, Task::batch([task.map(Message::Login), mode, window]))
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        Task::batch([task, self.follow_up()])
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match (&mut self.screen, message) {
            (_, Message::Mode(mode)) => {
                self.mode = mode;
                self.tray_style = tray_style(mode);
                Task::none()
            }
            (_, Message::CloseRequested(id)) => {
                if self.window != Some(id) {
                    return Task::none();
                }
                if !self.keeps_running() {
                    return self.quit();
                }
                self.close_to_tray(id)
            }
            (_, Message::Resized(id, size)) => {
                if self.window == Some(id) {
                    self.size = size;
                }
                Task::none()
            }
            (_, Message::Handoff(Handoff::Show)) => self.show_window(),
            (_, Message::Handoff(Handoff::Ping)) => Task::none(),
            (_, Message::Tray(event)) => self.tray_event(event),
            (_, Message::CheckTray) => {
                if !self.tray.shown && self.window.is_none() && Instant::now() >= self.tray_grace {
                    self.show_window()
                } else {
                    Task::none()
                }
            }
            (Screen::Browser(state), Message::Handoff(Handoff::Link(link))) => {
                let task = match state.update(browser::Message::OpenLink(link)) {
                    browser::Update::Task(task) => task.map(Message::Browser),
                    browser::Update::SignedOut { .. } => Task::none(),
                };
                Task::batch([task, self.show_window()])
            }
            (Screen::Login(_), Message::Handoff(Handoff::Link(link))) => {
                self.link = Some(link);
                self.show_window()
            }
            (Screen::Login(state), Message::Login(message)) => {
                let was_restoring = state.is_restoring();
                match state.update(message) {
                    login::Update::Task(task) => {
                        // In the background the app tries again by itself, such as at login before
                        // the network is up; the user can open the window from the tray meanwhile.
                        let retry = if was_restoring
                            && !state.is_restoring()
                            && state.resume_failed()
                            && self.window.is_none()
                        {
                            later(RESUME_RETRY, Message::Login(login::Message::RetryResume))
                        } else {
                            Task::none()
                        };
                        Task::batch([task.map(Message::Login), retry])
                    }
                    login::Update::SignedIn { client, me } => {
                        let (mut state, task) = browser::State::open(*client, me);
                        let link = match self.link.take() {
                            Some(link) => match state.update(browser::Message::OpenLink(link)) {
                                browser::Update::Task(task) => task,
                                browser::Update::SignedOut { .. } => Task::none(),
                            },
                            None => Task::none(),
                        };
                        self.screen = Screen::Browser(Box::new(state));
                        Task::batch([task, link]).map(Message::Browser)
                    }
                }
            }
            (Screen::Browser(state), Message::Browser(message)) => {
                let restyle = message.changes_tray_icon();
                let task = match state.update(message) {
                    browser::Update::Task(task) => task.map(Message::Browser),
                    browser::Update::SignedOut { server } => {
                        let (state, task) = login::State::signed_out(server);
                        self.screen = Screen::Login(state);
                        task.map(Message::Login)
                    }
                };
                if restyle {
                    self.tray_style = tray_style(self.mode);
                }
                task
            }
            _ => Task::none(),
        }
    }

    fn tray_event(&mut self, event: tray::Event) -> Task<Message> {
        match event {
            tray::Event::Ready(handle) => {
                self.tray = Tray {
                    handle: Some(handle),
                    shown: true,
                    look: None,
                };
                Task::none()
            }
            tray::Event::Shown(shown) => {
                self.tray.shown = shown;
                if shown || self.window.is_some() {
                    Task::none()
                } else {
                    later(TRAY_WAIT, Message::CheckTray)
                }
            }
            tray::Event::Open => self.show_window(),
            tray::Event::Toggle => match self.window {
                Some(id) if self.keeps_running() => self.close_to_tray(id),
                _ => self.show_window(),
            },
            tray::Event::PauseSync(pause) => match &mut self.screen {
                Screen::Browser(state) => match state.update(browser::Message::PauseSync(pause)) {
                    browser::Update::Task(task) => task.map(Message::Browser),
                    browser::Update::SignedOut { .. } => Task::none(),
                },
                Screen::Login(_) => Task::none(),
            },
            tray::Event::Quit => self.quit(),
        }
    }

    /// What follows any message: the window opens for what needs the user, the tray icon shows
    /// the state of the sync, and what happened while the window is closed is notified.
    fn follow_up(&mut self) -> Task<Message> {
        // Signing in is done in the window, which a start in the background has to open.
        let window = match &self.screen {
            Screen::Login(state)
                if self.window.is_none() && !state.is_restoring() && !state.resume_failed() =>
            {
                self.show_window()
            }
            _ => Task::none(),
        };
        let mut notices = match &mut self.screen {
            Screen::Browser(state) => state.take_notices(),
            Screen::Login(_) => Vec::new(),
        };
        let look = self.look();
        let previous = self.tray.look.replace(look.clone());
        if look.badge == tray::Badge::Problem
            && previous
                .as_ref()
                .is_some_and(|previous| previous.badge != tray::Badge::Problem)
        {
            notices.push(Notice::new("Sync problem", look.status.clone()));
        }
        let icon = match &self.tray.handle {
            Some(handle) if previous.as_ref() != Some(&look) => {
                Task::future(handle.clone().show(look)).discard()
            }
            _ => Task::none(),
        };
        let notify = if self.window.is_none() && !notices.is_empty() {
            notify(notices)
        } else {
            Task::none()
        };
        Task::batch([window, icon, notify])
    }

    /// What the tray icon shows now.
    fn look(&self) -> tray::Look {
        let look = match &self.screen {
            Screen::Login(state) => tray::Look {
                status: if state.resume_failed() {
                    RESUMING
                } else {
                    SIGNED_OUT
                }
                .to_owned(),
                ..tray::Look::default()
            },
            Screen::Browser(state) => state.tray_look(),
        };
        tray::Look {
            style: self.tray_style,
            ..look
        }
    }

    /// Whether closing the window leaves the app running: a tray shows its icon, someone is
    /// signed in, and the user did not turn it off.
    fn keeps_running(&self) -> bool {
        self.tray.shown && matches!(self.screen, Screen::Browser(_)) && BackgroundPrefs::load().tray
    }

    /// Closes the window, leaving the app running in the tray.
    fn close_to_tray(&mut self, id: window::Id) -> Task<Message> {
        self.window = None;
        if let Screen::Browser(state) = &mut self.screen {
            state.window_closed();
        }
        tray::window_shown(false);
        Task::batch([window::close(id), tell_about_tray()])
    }

    /// Opens the window, or brings it to the front.
    fn show_window(&mut self) -> Task<Message> {
        if self.quitting {
            return Task::none();
        }
        tray::window_shown(true);
        if let Some(id) = self.window {
            return Task::batch([window::minimize(id, false), window::gain_focus(id)]);
        }
        let (id, opened) = window::open(crate::window_settings(self.size));
        self.window = Some(id);
        opened.discard()
    }

    /// Ends the app once the keys of unlocked folders and their decrypted copies are gone.
    fn quit(&mut self) -> Task<Message> {
        self.quitting = true;
        // The keys of unlocked folders go with the screen; the copies with the sweep.
        self.screen = Screen::Login(login::State::default());
        protected::files::sweep();
        iced::exit()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let screen = match &self.screen {
            Screen::Login(_) => login::subscription().map(Message::Login),
            Screen::Browser(state) => state.subscription().map(Message::Browser),
        };
        Subscription::batch([
            color_scheme::changes().map(Message::Mode),
            window::close_requests().map(Message::CloseRequested),
            window::resize_events().map(|(id, size)| Message::Resized(id, size)),
            app_link::listen().map(Message::Handoff),
            tray::subscription().map(Message::Tray),
            screen,
        ])
    }

    pub fn view(&self, _window: window::Id) -> Element<'_, Message> {
        let screen = match &self.screen {
            Screen::Login(state) => state.view().map(Message::Login),
            Screen::Browser(state) => state.view().map(Message::Browser),
        };
        container(screen)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::window)
            .into()
    }

    /// The theme for the system's colour scheme; until that is known iced picks one for it.
    pub fn theme(&self, _window: window::Id) -> Option<Theme> {
        match self.mode {
            Mode::None => None,
            Mode::Light => Some(theme::app(false)),
            Mode::Dark => Some(theme::app(true)),
        }
    }
}

/// How the tray icon is drawn, as the user chose, in the colour scheme `mode`.
fn tray_style(mode: Mode) -> tray::Style {
    tray::Style::new(BackgroundPrefs::load().monochrome_tray(), mode)
}

/// `message` after `delay`.
fn later(delay: Duration, message: Message) -> Task<Message> {
    // Made inside the task, where the runtime is.
    Task::perform(async move { tokio::time::sleep(delay).await }, move |()| {
        message.clone()
    })
}

/// Shows `notices`, unless the user turned notifications off.
fn notify(notices: Vec<Notice>) -> Task<Message> {
    if !BackgroundPrefs::load().notifications {
        return Task::none();
    }
    Task::batch(
        notices
            .into_iter()
            .map(|notice| Task::future(notification::show(notice)).discard()),
    )
}

/// Tells the user, the first time the window closes to the tray, that the app is still running.
fn tell_about_tray() -> Task<Message> {
    let mut prefs = BackgroundPrefs::load();
    if prefs.told_about_tray {
        return Task::none();
    }
    prefs.told_about_tray = true;
    if prefs.save().is_err() {
        // Said once per run, rather than on every close.
        return Task::none();
    }
    notify(vec![Notice::new(STILL_RUNNING, STILL_RUNNING_BODY).brief()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_in_the_background_opens_no_window_and_a_plain_one_does() {
        let (app, _) = App::new(None, true);
        assert_eq!(app.window.is_none(), tray::SUPPORTED);
        let (app, _) = App::new(None, false);
        assert!(app.window.is_some());
    }

    #[test]
    fn the_window_opens_once_no_tray_came_in_time() {
        let (mut app, _) = App::new(None, true);
        let _ = app.update(Message::Tray(tray::Event::Shown(false)));
        // Still in the wait at start: the tray may come yet.
        let _ = app.update(Message::CheckTray);
        assert_eq!(app.window.is_none(), tray::SUPPORTED);

        app.tray_grace = Instant::now();
        let _ = app.update(Message::CheckTray);
        assert!(app.window.is_some());
    }

    #[test]
    fn a_tray_in_time_keeps_the_window_closed() {
        let (mut app, _) = App::new(None, true);
        app.tray_grace = Instant::now();
        let _ = app.update(Message::Tray(tray::Event::Shown(true)));
        let _ = app.update(Message::CheckTray);
        assert_eq!(app.window.is_none(), tray::SUPPORTED);
    }

    #[test]
    fn a_later_start_shows_the_window_and_a_ping_does_not() {
        let (mut app, _) = App::new(None, true);
        let _ = app.update(Message::Handoff(Handoff::Ping));
        assert_eq!(app.window.is_none(), tray::SUPPORTED);
        let _ = app.update(Message::Handoff(Handoff::Show));
        assert!(app.window.is_some());
    }

    #[test]
    fn the_tray_opens_the_window() {
        let (mut app, _) = App::new(None, true);
        let _ = app.update(Message::Tray(tray::Event::Open));
        assert!(app.window.is_some());
    }

    #[test]
    fn a_click_on_the_icon_opens_the_window_and_leaves_one_that_cannot_go_to_the_tray() {
        let (mut app, _) = App::new(None, true);
        let _ = app.update(Message::Tray(tray::Event::Toggle));
        let id = app.window.expect("window");
        // Signed out: closing would quit, so the click only brings the window to the front.
        app.tray.shown = true;
        let _ = app.update(Message::Tray(tray::Event::Toggle));
        assert_eq!(app.window, Some(id));
        assert!(!app.quitting);
    }

    #[test]
    fn closing_while_signed_out_quits_even_with_a_tray() {
        let (mut app, _) = App::new(None, false);
        app.tray.shown = true;
        let id = app.window.expect("window");
        let _ = app.update(Message::CloseRequested(id));
        assert!(app.quitting);
    }

    #[test]
    fn no_window_opens_once_quitting() {
        let (mut app, _) = App::new(None, true);
        let _ = app.update(Message::Tray(tray::Event::Quit));
        let _ = app.update(Message::Tray(tray::Event::Open));
        assert!(app.window.is_none());
    }

    #[test]
    fn the_tray_tells_no_one_is_signed_in() {
        let (app, _) = App::new(None, true);
        assert_eq!(app.look().sync, tray::SyncControl::None);
    }
}
