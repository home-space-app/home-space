//! The app's icon in the system tray, which keeps it reachable while its window is closed: a
//! click opens the window, the menu tells how the sync is doing, pauses it and quits the app.
//!
//! Linux only for now, as a StatusNotifierItem over the session bus (KDE, and GNOME with the
//! AppIndicator extension). Without a tray to show it, closing the window quits the app, as on the
//! other systems.

use iced::Subscription;

/// Whether this system can have the tray icon at all.
pub const SUPPORTED: bool = cfg!(target_os = "linux");

/// What the tray icon tells the app.
#[derive(Debug, Clone)]
pub enum Event {
    /// The icon is up; its look is set through this handle.
    Ready(Handle),
    /// Whether a tray shows the icon. It goes away with the desktop's tray and comes back with it.
    Shown(bool),
    /// Opens the window, or brings it to the front.
    Open,
    /// A click on the icon: opens the window, or closes an open one back to the tray.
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

pub use imp::Handle;

#[cfg(target_os = "linux")]
mod imp {
    use std::fmt;

    use iced::{
        Subscription,
        futures::{SinkExt, Stream, StreamExt, channel::mpsc},
    };
    use ksni::{MenuItem, ToolTip, TrayMethods, menu::StandardItem};

    use super::{Badge, Event, Look, SyncControl};
    use crate::{APP_ID, APP_TITLE};

    const OPEN: &str = "Open Home Space";
    const PAUSE: &str = "Pause syncing";
    const RESUME: &str = "Resume syncing";
    const QUIT: &str = "Quit Home Space";
    /// The sizes trays draw the icon at; each picks the nearest.
    const ICONS: [&[u8]; 4] = [
        include_bytes!("../packaging/icons/hicolor/22x22/apps/home-space.png"),
        include_bytes!("../packaging/icons/hicolor/32x32/apps/home-space.png"),
        include_bytes!("../packaging/icons/hicolor/48x48/apps/home-space.png"),
        include_bytes!("../packaging/icons/hicolor/64x64/apps/home-space.png"),
    ];
    /// The dot's share of the icon's width, and of the gap cut around it.
    const DOT: f32 = 0.25;
    const GAP: f32 = 0.08;
    const PAUSED: [u8; 3] = [0xF5, 0xA5, 0x24];
    const PROBLEM: [u8; 3] = [0xE5, 0x48, 0x4D];

    /// Sets the look of the running icon.
    #[derive(Clone)]
    pub struct Handle(ksni::Handle<Item>);

    impl fmt::Debug for Handle {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("tray::Handle")
        }
    }

    impl Handle {
        /// Shows `look`.
        pub async fn show(self, look: Look) {
            let _ = self.0.update(|item| item.look = look).await;
        }
    }

    pub fn subscription() -> Subscription<Event> {
        Subscription::run(running)
    }

    fn running() -> impl Stream<Item = Event> {
        iced::stream::channel(8, async move |mut output: mpsc::Sender<Event>| {
            let (events, mut received) = mpsc::unbounded();
            let item = Item {
                look: Look::default(),
                events,
                icons: Icons::new(),
            };
            // A tray that is not up yet, at login, comes later through `watcher_online`. Inside
            // Flatpak the app may not own the item's well-known name.
            let started = item
                .disable_dbus_name(crate::in_flatpak())
                .assume_sni_available(true)
                .spawn()
                .await;
            let first = match started {
                Ok(handle) => Event::Ready(Handle(handle)),
                Err(_) => Event::Shown(false),
            };
            if output.send(first).await.is_err() {
                return;
            }
            while let Some(event) = received.next().await {
                if output.send(event).await.is_err() {
                    return;
                }
            }
        })
    }

    pub struct Item {
        look: Look,
        events: mpsc::UnboundedSender<Event>,
        icons: Icons,
    }

    impl Item {
        fn tell(&self, event: Event) {
            let _ = self.events.unbounded_send(event);
        }
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            APP_ID.to_owned()
        }

        fn title(&self) -> String {
            APP_TITLE.to_owned()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            match self.look.badge {
                Badge::None => self.icons.plain.clone(),
                Badge::Paused => self.icons.paused.clone(),
                Badge::Problem => self.icons.problem.clone(),
            }
        }

        fn tool_tip(&self) -> ToolTip {
            ToolTip {
                title: APP_TITLE.to_owned(),
                description: self.look.status.clone(),
                ..ToolTip::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            self.tell(Event::Toggle);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let mut menu = vec![
                StandardItem {
                    label: OPEN.to_owned(),
                    activate: Box::new(|item: &mut Self| item.tell(Event::Open)),
                    ..StandardItem::default()
                }
                .into(),
                MenuItem::Separator,
            ];
            if !self.look.status.is_empty() {
                menu.push(
                    StandardItem {
                        label: escape(&self.look.status),
                        enabled: false,
                        ..StandardItem::default()
                    }
                    .into(),
                );
            }
            let pause = match self.look.sync {
                SyncControl::None => None,
                SyncControl::Running => Some((PAUSE, true)),
                SyncControl::Paused => Some((RESUME, false)),
            };
            if let Some((label, pause)) = pause {
                menu.push(
                    StandardItem {
                        label: label.to_owned(),
                        activate: Box::new(move |item: &mut Self| {
                            item.tell(Event::PauseSync(pause));
                        }),
                        ..StandardItem::default()
                    }
                    .into(),
                );
            }
            if menu.len() > 2 {
                menu.push(MenuItem::Separator);
            }
            menu.push(
                StandardItem {
                    label: QUIT.to_owned(),
                    activate: Box::new(|item: &mut Self| item.tell(Event::Quit)),
                    ..StandardItem::default()
                }
                .into(),
            );
            menu
        }

        fn watcher_online(&self) {
            self.tell(Event::Shown(true));
        }

        fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
            self.tell(Event::Shown(false));
            // Keeps waiting for the tray to come back.
            true
        }
    }

    /// A menu label shows `text` as it is: an underscore there marks an access key.
    fn escape(text: &str) -> String {
        text.replace('_', "__")
    }

    /// The icon at each size, plain and with each dot.
    struct Icons {
        plain: Vec<ksni::Icon>,
        paused: Vec<ksni::Icon>,
        problem: Vec<ksni::Icon>,
    }

    impl Icons {
        fn new() -> Self {
            let decoded: Vec<_> = ICONS
                .iter()
                .filter_map(|png| crate::decode_png(png))
                .collect();
            let with = |dot: Option<[u8; 3]>| {
                decoded
                    .iter()
                    .map(|(rgba, width, height)| {
                        let mut rgba = rgba.clone();
                        if let Some(color) = dot {
                            draw_dot(&mut rgba, *width, *height, color);
                        }
                        argb(&rgba, *width, *height)
                    })
                    .collect()
            };
            Self {
                plain: with(None),
                paused: with(Some(PAUSED)),
                problem: with(Some(PROBLEM)),
            }
        }
    }

    /// Paints a dot of `color` in the bottom right corner of the RGBA image, cutting a gap into
    /// the icon around it.
    fn draw_dot(rgba: &mut [u8], width: u32, height: u32, color: [u8; 3]) {
        let size = width.min(height) as f32;
        let radius = size * DOT;
        let gap = radius + size * GAP;
        let (cx, cy) = (width as f32 - radius, height as f32 - radius);
        for (index, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (index as u32 % width) as f32 + 0.5;
            let y = (index as u32 / width) as f32 + 0.5;
            let distance = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
            let cut = coverage(gap, distance);
            let dot = coverage(radius, distance);
            if cut == 0.0 {
                continue;
            }
            let kept = f32::from(pixel[3]) * (1.0 - cut);
            let alpha = dot * 255.0 + kept * (1.0 - dot);
            for channel in 0..3 {
                let under = f32::from(pixel[channel]) * kept * (1.0 - dot);
                let over = f32::from(color[channel]) * 255.0 * dot;
                pixel[channel] = if alpha > 0.0 {
                    ((under + over) / alpha).round() as u8
                } else {
                    0
                };
            }
            pixel[3] = alpha.round() as u8;
        }
    }

    /// How much of a pixel `distance` from a circle's centre the circle covers, smoothed over a
    /// pixel.
    fn coverage(radius: f32, distance: f32) -> f32 {
        (radius - distance + 0.5).clamp(0.0, 1.0)
    }

    /// The RGBA image as the tray takes it: ARGB32 in network byte order.
    fn argb(rgba: &[u8], width: u32, height: u32) -> ksni::Icon {
        let data = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[3], pixel[0], pixel[1], pixel[2]])
            .collect();
        ksni::Icon {
            width: i32::try_from(width).unwrap_or(i32::MAX),
            height: i32::try_from(height).unwrap_or(i32::MAX),
            data,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn every_size_decodes() {
            let icons = Icons::new();
            assert_eq!(icons.plain.len(), ICONS.len());
            assert!(
                icons
                    .plain
                    .iter()
                    .all(|icon| icon.data.len() == (icon.width * icon.height * 4) as usize)
            );
        }

        #[test]
        fn the_dot_covers_the_corner_and_leaves_the_rest() {
            let (width, height) = (32, 32);
            let mut rgba = [10, 20, 30, 255].repeat((width * height) as usize);
            draw_dot(&mut rgba, width, height, PROBLEM);
            let at = |x: u32, y: u32| {
                let start = ((y * width + x) * 4) as usize;
                rgba[start..start + 4].to_vec()
            };
            assert_eq!(at(0, 0), vec![10, 20, 30, 255]);
            assert_eq!(
                at(width - 6, height - 6),
                vec![PROBLEM[0], PROBLEM[1], PROBLEM[2], 255]
            );
        }

        #[test]
        fn argb_puts_alpha_first() {
            let icon = argb(&[1, 2, 3, 4], 1, 1);
            assert_eq!(icon.data, vec![4, 1, 2, 3]);
        }

        #[test]
        fn underscores_show_in_menu_labels() {
            assert_eq!(
                escape("my_file.txt could not be synced"),
                "my__file.txt could not be synced"
            );
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use iced::Subscription;

    use super::{Event, Look};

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
}
