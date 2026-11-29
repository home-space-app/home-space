//! The app's icon in the system tray, which keeps it reachable while its window is closed: a
//! click opens the window, the menu tells how the sync is doing, pauses it and quits the app.
//!
//! On Linux it is a StatusNotifierItem over the session bus (KDE, and GNOME with the AppIndicator
//! extension); without a tray to show it, closing the window quits the app. On macOS it is an item
//! in the menu bar, whose click opens the menu, and the app leaves the Dock while it runs there
//! alone. On Windows it is an icon in the taskbar's notification area, whose click opens the
//! window and whose right click opens the menu; its balloons are the app's notifications.
//! Elsewhere closing the window quits the app.
//!
//! The icon is the app's, in its colours, or the house alone, as the user chooses. On Linux the
//! house is drawn in a shade that stands out on the panel; the menu bar of macOS draws it in its
//! own colour; on Windows it is white or black, as the taskbar is dark or light.

use iced::{Subscription, theme::Mode};

/// Whether this system can have the tray icon at all.
pub const SUPPORTED: bool = cfg!(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
));

/// What the tray icon tells the app.
#[derive(Debug, Clone)]
pub enum Event {
    /// The icon is up; its look is set through this handle.
    Ready(Handle),
    /// Whether a tray shows the icon. It goes away with the desktop's tray and comes back with it.
    /// The menu bar of macOS is always there.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Shown(bool),
    /// Opens the window, or brings it to the front.
    Open,
    /// A click on the icon: opens the window, or closes an open one back to the tray. On macOS a
    /// click opens the menu instead; on Windows it only opens the window, as a click on the
    /// taskbar's other icons does, and a double click does not close it again.
    #[cfg_attr(any(target_os = "macos", target_os = "windows"), allow(dead_code))]
    Toggle,
    /// Pauses the sync, or resumes it with `false`.
    PauseSync(bool),
    Quit,
}

/// How the icon looks and what its menu says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    /// One line on the sync, in the tooltip and the menu.
    pub status: String,
    pub badge: Badge,
    pub sync: SyncControl,
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos", target_os = "windows")),
        allow(dead_code)
    )]
    pub style: Style,
}

/// How the icon is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Style {
    /// The app's icon, in its colours.
    #[default]
    Colour,
    /// The house alone, in one shade that stands out on the panel, as most tray icons are. The
    /// menu bar of macOS picks the shade itself, and on Windows the icon takes the taskbar's.
    Monochrome(Shade),
}

/// The shade of the monochrome icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shade {
    /// Light, for a dark panel.
    Light,
    /// Dark, for a light panel.
    Dark,
}

impl Style {
    /// The style for the user's choice of a `monochrome` icon, on a panel of the desktop in the
    /// colour scheme `mode`.
    pub fn new(monochrome: bool, mode: Mode) -> Self {
        if monochrome {
            Self::Monochrome(panel::shade(mode))
        } else {
            Self::Colour
        }
    }
}

/// Whether the icon is monochrome until the user chooses: in the menu bar of macOS, and on the
/// desktops whose trays have monochrome icons, KDE and GNOME.
pub fn monochrome_by_default() -> bool {
    cfg!(target_os = "macos") || panel::monochrome_desktop()
}

/// The dot on the icon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Badge {
    #[default]
    None,
    Paused,
    Problem,
}

/// What the menu offers about the sync.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SyncControl {
    /// Nothing: no one is signed in, or nothing syncs.
    #[default]
    None,
    Running,
    Paused,
}

/// The tray icon, while the app runs.
pub fn subscription() -> Subscription<Event> {
    imp::subscription()
}

/// Tells the system whether the app has its window open. On macOS the app is in the Dock and the
/// app switcher only while it has one, and comes to the front when it opens.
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
