//! The system's colour scheme, light or dark, and its changes.
//!
//! On Linux it is read from the desktop's settings portal directly. iced also reports the
//! scheme, but on Wayland it takes each new window's own theme for the system's, which a new
//! window does not have yet; a window reopened from the tray would then turn light.

use iced::{Subscription, Task, theme::Mode};

/// The scheme at start; on Linux it comes with the first item of [`changes`].
pub fn current() -> Task<Mode> {
    imp::current()
}

/// The scheme whenever it changes.
pub fn changes() -> Subscription<Mode> {
    imp::changes()
}

#[cfg(target_os = "linux")]
mod imp {
    use iced::{Subscription, Task, futures::StreamExt, theme::Mode};
    use mundy::{ColorScheme, Interest, Preferences};

    pub fn current() -> Task<Mode> {
        Task::none()
    }

    pub fn changes() -> Subscription<Mode> {
        // The stream starts with the scheme at the time.
        Subscription::run(|| {
            Preferences::stream(Interest::ColorScheme)
                .map(|preferences| mode(preferences.color_scheme))
        })
    }

    fn mode(scheme: ColorScheme) -> Mode {
        match scheme {
            ColorScheme::NoPreference => Mode::None,
            ColorScheme::Light => Mode::Light,
            ColorScheme::Dark => Mode::Dark,
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use iced::{Subscription, Task, theme::Mode};

    pub fn current() -> Task<Mode> {
        iced::system::theme()
    }

    pub fn changes() -> Subscription<Mode> {
        iced::system::theme_changes()
    }
}
