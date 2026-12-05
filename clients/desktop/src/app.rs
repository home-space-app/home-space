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

const TRAY_WAIT_AT_START: Duration = Duration::from_secs(15);
const TRAY_WAIT: Duration = Duration::from_secs(5);
const RESUME_RETRY: Duration = Duration::from_secs(30);
const SIGNED_OUT: &str = "Not signed in";
const RESUMING: &str = "Could not resume the session; trying again";
const STILL_RUNNING: &str = "Home Space is still running";
#[cfg(not(target_os = "macos"))]
const STILL_RUNNING_BODY: &str =
    "It keeps your files in sync. Open it again from its icon in the tray, or quit from there.";
#[cfg(target_os = "macos")]
const STILL_RUNNING_BODY: &str =
    "It keeps your files in sync. Open it again from its icon in the menu bar, or quit from there.";

pub struct App {
    screen: Screen,
    mode: Mode,
    tray_style: tray::Style,
    link: Option<AppLink>,
    window: Option<window::Id>,
    focused: bool,
    size: Size,
    tray: Tray,
    tray_grace: Instant,
    quitting: bool,
}

#[derive(Default)]
struct Tray {
    handle: Option<tray::Handle>,
    shown: bool,
    look: Option<tray::Look>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sight {
    Closed,
    InFront,
    Unfocused(window::Id),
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
    CloseRequested(window::Id),
    Resized(window::Id, Size),
    Focused(window::Id, bool),
    Handoff(Handoff),
    Tray(tray::Event),
    CheckTray,
}

impl App {
    pub fn new(link: Option<AppLink>, background: bool) -> (Self, Task<Message>) {
        let (state, task) = login::State::restoring();
        let hidden = background && tray::SUPPORTED;
        let mut app = Self {
            screen: Screen::Login(state),
            mode: Mode::None,
            tray_style: tray_style(Mode::None),
            link,
            window: None,
            focused: false,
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
            (_, Message::Focused(id, focused)) => {
                if self.window == Some(id) {
                    self.focused = focused;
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

    fn follow_up(&mut self) -> Task<Message> {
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
        let notify = if notices.is_empty() {
            Task::none()
        } else {
            self.notify_unseen(notices)
        };
        Task::batch([window, icon, notify])
    }

    fn notify_unseen(&self, mut notices: Vec<Notice>) -> Task<Message> {
        match self.sight() {
            Sight::Closed => notify(notices),
            Sight::InFront => Task::none(),
            Sight::Unfocused(id) => window::is_minimized(id).then(move |minimized| {
                if out_of_sight(minimized) {
                    notify(std::mem::take(&mut notices))
                } else {
                    Task::none()
                }
            }),
        }
    }

    fn sight(&self) -> Sight {
        match self.window {
            None => Sight::Closed,
            Some(_) if self.focused => Sight::InFront,
            Some(id) => Sight::Unfocused(id),
        }
    }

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

    fn keeps_running(&self) -> bool {
        self.tray.shown && matches!(self.screen, Screen::Browser(_)) && BackgroundPrefs::load().tray
    }

    fn close_to_tray(&mut self, id: window::Id) -> Task<Message> {
        self.window = None;
        self.focused = false;
        if let Screen::Browser(state) = &mut self.screen {
            state.window_closed();
        }
        tray::window_shown(false);
        Task::batch([window::close(id), tell_about_tray()])
    }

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

    fn quit(&mut self) -> Task<Message> {
        self.quitting = true;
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
            window::events().filter_map(|(id, event)| match event {
                window::Event::Focused => Some(Message::Focused(id, true)),
                window::Event::Unfocused => Some(Message::Focused(id, false)),
                _ => None,
            }),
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

    pub fn theme(&self, _window: window::Id) -> Option<Theme> {
        match self.mode {
            Mode::None => None,
            Mode::Light => Some(theme::app(false)),
            Mode::Dark => Some(theme::app(true)),
        }
    }
}

fn tray_style(mode: Mode) -> tray::Style {
    tray::Style::new(BackgroundPrefs::load().monochrome_tray(), mode)
}

fn later(delay: Duration, message: Message) -> Task<Message> {
    Task::perform(async move { tokio::time::sleep(delay).await }, move |()| {
        message.clone()
    })
}

fn out_of_sight(minimized: Option<bool>) -> bool {
    minimized.unwrap_or(true)
}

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

fn tell_about_tray() -> Task<Message> {
    let mut prefs = BackgroundPrefs::load();
    if prefs.told_about_tray {
        return Task::none();
    }
    prefs.told_about_tray = true;
    if prefs.save().is_err() {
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
    fn a_closed_window_is_out_of_sight_and_an_open_one_is_unfocused_until_focused() {
        let (mut app, _) = App::new(None, false);
        let id = app.window.expect("window");
        assert_eq!(app.sight(), Sight::Unfocused(id));

        let _ = app.update(Message::Focused(id, true));
        assert_eq!(app.sight(), Sight::InFront);

        let _ = app.update(Message::Focused(id, false));
        assert_eq!(app.sight(), Sight::Unfocused(id));

        app.window = None;
        assert_eq!(app.sight(), Sight::Closed);
    }

    #[test]
    fn the_focus_of_another_window_is_ignored() {
        let (mut app, _) = App::new(None, false);
        let _ = app.update(Message::Focused(window::Id::unique(), true));
        assert!(!app.focused);
    }

    #[test]
    fn an_unfocused_window_is_out_of_sight_when_minimized_or_when_the_system_cannot_tell() {
        assert!(out_of_sight(Some(true)));
        assert!(out_of_sight(None));
        assert!(!out_of_sight(Some(false)));
    }

    #[test]
    fn the_tray_tells_no_one_is_signed_in() {
        let (app, _) = App::new(None, true);
        assert_eq!(app.look().sync, tray::SyncControl::None);
    }
}
