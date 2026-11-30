use iced::{Subscription, theme::Mode};

pub const SUPPORTED: bool = cfg!(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
));

#[derive(Debug, Clone)]
pub enum Event {
    Ready(Handle),
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Shown(bool),
    Open,
    #[cfg_attr(any(target_os = "macos", target_os = "windows"), allow(dead_code))]
    Toggle,
    PauseSync(bool),
    Quit,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    pub status: String,
    pub badge: Badge,
    pub sync: SyncControl,
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos", target_os = "windows")),
        allow(dead_code)
    )]
    pub style: Style,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Colour,
    Monochrome(Shade),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shade {
    Light,
    Dark,
}

impl Style {
    pub fn new(monochrome: bool, mode: Mode) -> Self {
        if monochrome {
            Self::Monochrome(panel::shade(mode))
        } else {
            Self::Colour
        }
    }
}

pub fn monochrome_by_default() -> bool {
    cfg!(target_os = "macos") || panel::monochrome_desktop()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Badge {
    #[default]
    None,
    Paused,
    Problem,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SyncControl {
    #[default]
    None,
    Running,
    Paused,
}

pub fn subscription() -> Subscription<Event> {
    imp::subscription()
}

pub fn window_shown(shown: bool) {
    imp::window_shown(shown);
}

pub use imp::Handle;
#[cfg(target_os = "windows")]
pub use imp::notify;

mod panel;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const OPEN: &str = "Open Home Space";
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const PAUSE: &str = "Pause syncing";
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const RESUME: &str = "Resume syncing";
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const QUIT: &str = "Quit Home Space";

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod dot;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod raster;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as imp;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as imp;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as imp;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod unsupported;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
use unsupported as imp;
