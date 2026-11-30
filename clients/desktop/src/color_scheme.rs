use iced::{Subscription, Task, theme::Mode};

pub fn current() -> Task<Mode> {
    imp::current()
}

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
