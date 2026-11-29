//! The app's icon in the system tray, which keeps it reachable while its window is closed: a
//! click opens the window, the menu tells how the sync is doing, pauses it and quits the app.
//!
//! On Linux it is a StatusNotifierItem over the session bus (KDE, and GNOME with the AppIndicator
//! extension); without a tray to show it, closing the window quits the app. On macOS it is an item
//! in the menu bar, whose click opens the menu, and the app leaves the Dock while it runs there
//! alone. Elsewhere closing the window quits the app.
//!
//! The icon is the app's, in its colours, or the house alone, as the user chooses. On Linux the
//! house is drawn in a shade that stands out on the panel; the menu bar of macOS draws it in its
//! own colour.

use iced::{Subscription, theme::Mode};

/// Whether this system can have the tray icon at all.
pub const SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos"));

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
    /// click opens the menu instead.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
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
    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub style: Style,
}

/// How the icon is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Style {
    /// The app's icon, in its colours.
    #[default]
    Colour,
    /// The house alone, in one shade that stands out on the panel, as most tray icons are. The
    /// menu bar of macOS picks the shade itself.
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

/// What the desktop's panel, which shows the tray, is like.
mod panel {
    use iced::theme::Mode;

    use super::Shade;

    /// The desktops whose trays have monochrome icons, as `XDG_CURRENT_DESKTOP` names them.
    const MONOCHROME: [&str; 2] = ["KDE", "GNOME"];

    pub fn monochrome_desktop() -> bool {
        current_desktops()
            .iter()
            .any(|desktop| MONOCHROME.contains(&desktop.as_str()))
    }

    /// The shade that stands out on the panel. GNOME's top bar is dark in either colour scheme;
    /// a Plasma style can be light or dark whatever the scheme is; other panels follow it.
    pub fn shade(mode: Mode) -> Shade {
        let desktops = current_desktops();
        let has = |name: &str| desktops.iter().any(|desktop| desktop == name);
        let plasma = if has("KDE") { plasma_style() } else { None };
        shade_of(has("GNOME"), plasma.as_deref(), mode)
    }

    fn shade_of(gnome: bool, plasma_style: Option<&str>, mode: Mode) -> Shade {
        match (gnome, plasma_style, mode) {
            (true, _, _) | (false, Some("breeze-dark"), _) => Shade::Light,
            (false, Some("breeze-light"), _) | (false, _, Mode::Light) => Shade::Dark,
            (false, _, Mode::Dark | Mode::None) => Shade::Light,
        }
    }

    /// The desktops the session runs, from `XDG_CURRENT_DESKTOP` such as `ubuntu:GNOME`.
    fn current_desktops() -> Vec<String> {
        std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .split(':')
            .map(str::to_owned)
            .collect()
    }

    /// The Plasma style the panel has, from `~/.config/plasmarc`, when it is not the default.
    fn plasma_style() -> Option<String> {
        let home = std::env::var_os("HOME")?;
        let text =
            std::fs::read_to_string(std::path::Path::new(&home).join(".config/plasmarc")).ok()?;
        theme_name(&text).map(str::to_owned)
    }

    /// The `name` in the `[Theme]` group of a `plasmarc`.
    fn theme_name(plasmarc: &str) -> Option<&str> {
        let mut in_theme = false;
        for line in plasmarc.lines().map(str::trim) {
            if line.starts_with('[') {
                in_theme = line == "[Theme]";
            } else if in_theme && let Some(name) = line.strip_prefix("name=") {
                return Some(name.trim());
            }
        }
        None
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn gnomes_top_bar_is_dark_in_either_scheme() {
            assert_eq!(shade_of(true, None, Mode::Light), Shade::Light);
            assert_eq!(shade_of(true, None, Mode::Dark), Shade::Light);
        }

        #[test]
        fn other_panels_follow_the_scheme() {
            assert_eq!(shade_of(false, None, Mode::Light), Shade::Dark);
            assert_eq!(shade_of(false, None, Mode::Dark), Shade::Light);
            assert_eq!(shade_of(false, Some("default"), Mode::Light), Shade::Dark);
        }

        #[test]
        fn a_plasma_style_of_its_own_shade_wins_over_the_scheme() {
            assert_eq!(
                shade_of(false, Some("breeze-dark"), Mode::Light),
                Shade::Light
            );
            assert_eq!(
                shade_of(false, Some("breeze-light"), Mode::Dark),
                Shade::Dark
            );
        }

        #[test]
        fn the_plasma_style_is_read_from_its_group() {
            let plasmarc = "[Wallpapers]\nname=other\n\n[Theme]\nname=breeze-dark\n";
            assert_eq!(theme_name(plasmarc), Some("breeze-dark"));
            assert_eq!(theme_name("[Wallpapers]\nname=other\n"), None);
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
const OPEN: &str = "Open Home Space";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const PAUSE: &str = "Pause syncing";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const RESUME: &str = "Resume syncing";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const QUIT: &str = "Quit Home Space";

/// The dot on the icon: a badge drawn into its pixels.
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod dot {
    use super::Badge;

    /// The dot's share of the icon's width, and of the gap cut around it.
    const DOT: f32 = 0.25;
    const GAP: f32 = 0.08;
    const PAUSED: [u8; 3] = [0xF5, 0xA5, 0x24];
    const PROBLEM: [u8; 3] = [0xE5, 0x48, 0x4D];

    /// Paints the dot of `badge`, if it has one, into the RGBA image.
    pub fn draw(rgba: &mut [u8], width: u32, height: u32, badge: Badge) {
        let color = match badge {
            Badge::None => return,
            Badge::Paused => PAUSED,
            Badge::Problem => PROBLEM,
        };
        draw_dot(rgba, width, height, color);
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

    #[cfg(test)]
    mod tests {
        use super::*;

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
        fn no_badge_leaves_the_icon() {
            let mut rgba = [10, 20, 30, 255].repeat(16 * 16);
            let before = rgba.clone();
            draw(&mut rgba, 16, 16, Badge::None);
            assert_eq!(rgba, before);
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::fmt;

    use iced::{
        Subscription,
        futures::{SinkExt, Stream, StreamExt, channel::mpsc},
    };
    use ksni::{MenuItem, ToolTip, TrayMethods, menu::StandardItem};

    use resvg::{tiny_skia, usvg};

    use super::{Badge, Event, Look, OPEN, PAUSE, QUIT, RESUME, Shade, Style, SyncControl, dot};
    use crate::{APP_ID, APP_TITLE};

    /// The house alone, drawn in one shade for the monochrome icon.
    const HOUSE: &str = include_str!("../packaging/home-space-menubar.svg");
    /// The shades of the monochrome icon: the text colours of Breeze Dark and Breeze.
    const LIGHT: [u8; 3] = [0xFC, 0xFC, 0xFC];
    const DARK: [u8; 3] = [0x23, 0x26, 0x29];

    /// The sizes trays draw the icon at; each picks the nearest.
    const SIZES: [u32; 4] = [22, 32, 48, 64];
    const ICONS: [&[u8]; 4] = [
        include_bytes!("../packaging/icons/hicolor/22x22/apps/home-space.png"),
        include_bytes!("../packaging/icons/hicolor/32x32/apps/home-space.png"),
        include_bytes!("../packaging/icons/hicolor/48x48/apps/home-space.png"),
        include_bytes!("../packaging/icons/hicolor/64x64/apps/home-space.png"),
    ];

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
            let _ = self
                .0
                .update(|item| {
                    if item.look.style != look.style {
                        item.icons = Icons::new(look.style);
                    }
                    item.look = look;
                })
                .await;
        }
    }

    pub fn subscription() -> Subscription<Event> {
        Subscription::run(running)
    }

    pub fn window_shown(_shown: bool) {}

    fn running() -> impl Stream<Item = Event> {
        iced::stream::channel(8, async move |mut output: mpsc::Sender<Event>| {
            let (events, mut received) = mpsc::unbounded();
            let item = Item {
                look: Look::default(),
                events,
                icons: Icons::new(Style::default()),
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
        fn new(style: Style) -> Self {
            let decoded: Vec<_> = match style {
                Style::Colour => ICONS
                    .iter()
                    .filter_map(|png| crate::decode_png(png))
                    .collect(),
                Style::Monochrome(shade) => monochrome(shade),
            };
            let with = |badge: Badge| {
                decoded
                    .iter()
                    .map(|(rgba, width, height)| {
                        let mut rgba = rgba.clone();
                        dot::draw(&mut rgba, *width, *height, badge);
                        argb(&rgba, *width, *height)
                    })
                    .collect()
            };
            Self {
                plain: with(Badge::None),
                paused: with(Badge::Paused),
                problem: with(Badge::Problem),
            }
        }
    }

    /// The house at each size, in `shade`, as RGBA images. Trays draw the pixels as they are,
    /// so the shade is picked for the panel here; the dots keep their colours.
    fn monochrome(shade: Shade) -> Vec<(Vec<u8>, u32, u32)> {
        let colour = match shade {
            Shade::Light => LIGHT,
            Shade::Dark => DARK,
        };
        let Ok(tree) = usvg::Tree::from_str(HOUSE, &usvg::Options::default()) else {
            return Vec::new();
        };
        SIZES
            .iter()
            .filter_map(|&size| {
                let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
                let scale = tiny_skia::Transform::from_scale(
                    size as f32 / tree.size().width(),
                    size as f32 / tree.size().height(),
                );
                resvg::render(&tree, scale, &mut pixmap.as_mut());
                // Only the coverage counts, which the alpha keeps.
                let rgba = pixmap
                    .pixels()
                    .iter()
                    .flat_map(|pixel| [colour[0], colour[1], colour[2], pixel.alpha()])
                    .collect();
                Some((rgba, size, size))
            })
            .collect()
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
            for style in [Style::Colour, Style::Monochrome(Shade::Light)] {
                let icons = Icons::new(style);
                assert_eq!(icons.plain.len(), ICONS.len());
                assert!(
                    icons
                        .plain
                        .iter()
                        .all(|icon| icon.data.len() == (icon.width * icon.height * 4) as usize)
                );
            }
        }

        #[test]
        fn the_monochrome_house_is_one_shade_with_its_door_cut_out() {
            let (rgba, width, _) = monochrome(Shade::Dark).pop().expect("rendered");
            let alpha = |x: u32, y: u32| rgba[((y * width + x) * 4 + 3) as usize];
            assert!(
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| pixel[..3] == DARK)
            );
            // In the viewBox of 52: the wall left of the door, the door, and the sky.
            let at = |unit: u32| width * unit / 52;
            assert_eq!(alpha(at(15), at(44)), 255);
            assert_eq!(alpha(at(26), at(44)), 0);
            assert_eq!(alpha(1, 1), 0);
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

#[cfg(target_os = "macos")]
mod imp {
    use std::{cell::RefCell, fmt};

    use dispatch2::DispatchQueue;
    use iced::{
        Subscription,
        futures::{SinkExt, Stream, StreamExt, channel::mpsc},
    };
    use objc2::{
        AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, NSObject, NSObjectProtocol, Sel},
        sel,
    };
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBitmapImageRep, NSColor, NSFont,
        NSFontAttributeName, NSForegroundColorAttributeName, NSImage, NSMenu, NSMenuItem,
        NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
    };
    use objc2_foundation::{
        NSAttributedString, NSAttributedStringKey, NSData, NSDictionary, NSMutableAttributedString,
        NSSize, NSString, ns_string,
    };

    use super::{Badge, Event, Look, OPEN, PAUSE, QUIT, RESUME, Style, SyncControl, dot};
    use crate::APP_TITLE;

    /// The icon's size in the menu bar, in points.
    const POINTS: f64 = 18.0;
    /// The house alone, which the menu bar draws in its own colour, at one and at two pixels a
    /// point; it draws the one for its screen. From `packaging/home-space-menubar.svg`.
    const ICONS: [&[u8]; 2] = [
        include_bytes!("../packaging/icons/menubar/home-space.png"),
        include_bytes!("../packaging/icons/menubar/home-space@2x.png"),
    ];
    /// The app's icon in its colours, for the same size, at one and at two pixels a point.
    const COLOUR_ICONS: [&[u8]; 2] = [
        include_bytes!("../packaging/icons/hicolor/24x24/apps/home-space.png"),
        include_bytes!("../packaging/icons/hicolor/48x48/apps/home-space.png"),
    ];
    /// The app's icon at the head of the menu, in points.
    const HEADER_POINTS: f64 = 32.0;
    const HEADER_ICONS: [&[u8]; 2] = [
        include_bytes!("../packaging/icons/hicolor/32x32/apps/home-space.png"),
        include_bytes!("../packaging/icons/hicolor/64x64/apps/home-space.png"),
    ];
    const TITLE_SIZE: f64 = 14.0;
    const STATUS_SIZE: f64 = 12.0;
    /// The light before the status at the head of the menu.
    const LIGHT: &str = "\u{25CF}";
    /// The Apple Event a start from the Finder, Spotlight or the Dock sends the app already
    /// running, which may have no window and no Dock icon: `kCoreEventClass`,
    /// `kAEReopenApplication`.
    const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
    const REOPEN_APPLICATION: u32 = u32::from_be_bytes(*b"rapp");

    thread_local! {
        /// The icon in the menu bar, on the main thread, where AppKit has it.
        static ICON: RefCell<Option<StatusIcon>> = const { RefCell::new(None) };
    }

    /// Sets the look of the running icon.
    #[derive(Clone)]
    pub struct Handle(());

    impl fmt::Debug for Handle {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("tray::Handle")
        }
    }

    impl Handle {
        /// Shows `look`.
        pub async fn show(self, look: Look) {
            on_main(move |mtm| {
                ICON.with_borrow(|icon| {
                    if let Some(icon) = icon {
                        icon.show(&look, mtm);
                    }
                });
            });
        }
    }

    pub fn subscription() -> Subscription<Event> {
        Subscription::run(running)
    }

    pub fn window_shown(shown: bool) {
        on_main(move |mtm| {
            let app = NSApplication::sharedApplication(mtm);
            if shown {
                app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
                // `activate` is only there from macOS 14.
                #[allow(deprecated)]
                app.activateIgnoringOtherApps(true);
            } else {
                app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            }
        });
    }

    fn running() -> impl Stream<Item = Event> {
        iced::stream::channel(8, async move |mut output: mpsc::Sender<Event>| {
            let (events, mut received) = mpsc::unbounded();
            // A second icon, from a restarted subscription, takes the place of the first.
            on_main(move |mtm| ICON.set(Some(StatusIcon::new(events, mtm))));
            // The menu bar is always there; the icon follows in the main thread's queue, before
            // any look that is shown.
            if output.send(Event::Ready(Handle(()))).await.is_err() {
                return;
            }
            while let Some(event) = received.next().await {
                if output.send(event).await.is_err() {
                    return;
                }
            }
        })
    }

    /// Runs `work` on the main thread, which AppKit takes its calls on, once it gets to it.
    fn on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
        DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                work(mtm);
            }
        });
    }

    define_class!(
        /// Takes the menu's choices and the reopen event to the app.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "HomeSpaceStatusTarget"]
        #[ivars = mpsc::UnboundedSender<Event>]
        struct Target;

        impl Target {
            #[unsafe(method(open:))]
            fn open(&self, _sender: Option<&AnyObject>) {
                self.tell(Event::Open);
            }

            #[unsafe(method(pause:))]
            fn pause(&self, _sender: Option<&AnyObject>) {
                self.tell(Event::PauseSync(true));
            }

            #[unsafe(method(resume:))]
            fn resume(&self, _sender: Option<&AnyObject>) {
                self.tell(Event::PauseSync(false));
            }

            #[unsafe(method(quit:))]
            fn quit(&self, _sender: Option<&AnyObject>) {
                self.tell(Event::Quit);
            }

            #[unsafe(method(reopen:withReply:))]
            fn reopen(&self, _event: Option<&AnyObject>, _reply: Option<&AnyObject>) {
                self.tell(Event::Open);
            }
        }

        unsafe impl NSObjectProtocol for Target {}
    );

    impl Target {
        fn new(events: mpsc::UnboundedSender<Event>, mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(events);
            unsafe { msg_send![super(this), init] }
        }

        fn tell(&self, event: Event) {
            let _ = self.ivars().unbounded_send(event);
        }
    }

    /// The item in the menu bar, with its menu.
    struct StatusIcon {
        item: Retained<NSStatusItem>,
        target: Retained<Target>,
        /// The head of the menu: the app and how the sync is doing. A click opens the window.
        header: Retained<NSMenuItem>,
        pause: Retained<NSMenuItem>,
        resume: Retained<NSMenuItem>,
        /// The separator above Quit, which is there only with something above it.
        separator: Retained<NSMenuItem>,
        images: Images,
    }

    impl StatusIcon {
        fn new(events: mpsc::UnboundedSender<Event>, mtm: MainThreadMarker) -> Self {
            let target = Target::new(events, mtm);
            let menu = NSMenu::new(mtm);
            menu.setAutoenablesItems(false);
            let item = |title: &str, action: Option<Sel>| {
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &NSString::from_str(title),
                        action,
                        ns_string!(""),
                    )
                };
                if action.is_some() {
                    let target: &AnyObject = &target;
                    unsafe { item.setTarget(Some(target)) };
                } else {
                    item.setEnabled(false);
                }
                menu.addItem(&item);
                item
            };
            let header = item(APP_TITLE, Some(sel!(open:)));
            header.setImage(Some(&image(&HEADER_ICONS, HEADER_POINTS, Badge::None)));
            header.setToolTip(Some(ns_string!(OPEN)));
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            let pause = item(PAUSE, Some(sel!(pause:)));
            let resume = item(RESUME, Some(sel!(resume:)));
            let separator = NSMenuItem::separatorItem(mtm);
            menu.addItem(&separator);
            item(QUIT, Some(sel!(quit:)));

            let item =
                NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
            item.setMenu(Some(&menu));
            let icon = Self {
                item,
                target,
                header,
                pause,
                resume,
                separator,
                images: Images::new(),
            };
            icon.show(&Look::default(), mtm);
            icon.handle_reopen();
            icon
        }

        fn show(&self, look: &Look, mtm: MainThreadMarker) {
            if let Some(button) = self.item.button(mtm) {
                button.setImage(Some(self.images.get(look.style, look.badge)));
                let tip = if look.status.is_empty() {
                    APP_TITLE.to_owned()
                } else {
                    format!("{APP_TITLE}\n{}", look.status)
                };
                button.setToolTip(Some(&NSString::from_str(&tip)));
            }
            self.header.setAttributedTitle(Some(&header_title(look)));
            self.pause.setHidden(look.sync != SyncControl::Running);
            self.resume.setHidden(look.sync != SyncControl::Paused);
            self.separator.setHidden(look.sync == SyncControl::None);
        }

        /// Opens the window when the app is started again while it runs. AppKit would hand
        /// that to the app's delegate, winit's, which does nothing with it.
        fn handle_reopen(&self) {
            let target: &AnyObject = &self.target;
            unsafe {
                let manager: Retained<AnyObject> =
                    msg_send![objc2::class!(NSAppleEventManager), sharedAppleEventManager];
                let _: () = msg_send![
                    &manager,
                    setEventHandler: target,
                    andSelector: sel!(reopen:withReply:),
                    forEventClass: CORE_EVENT_CLASS,
                    andEventID: REOPEN_APPLICATION,
                ];
            }
        }
    }

    impl Drop for StatusIcon {
        fn drop(&mut self) {
            NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
            unsafe {
                let manager: Retained<AnyObject> =
                    msg_send![objc2::class!(NSAppleEventManager), sharedAppleEventManager];
                let _: () = msg_send![
                    &manager,
                    removeEventHandlerForEventClass: CORE_EVENT_CLASS,
                    andEventID: REOPEN_APPLICATION,
                ];
            }
        }
    }

    /// The colour of the light before the status.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Light {
        /// Nothing syncs, or no one is signed in.
        Idle,
        Running,
        Paused,
        Problem,
    }

    impl Light {
        fn of(look: &Look) -> Self {
            match (look.badge, look.sync) {
                (Badge::Problem, _) => Self::Problem,
                (Badge::Paused, _) | (_, SyncControl::Paused) => Self::Paused,
                (_, SyncControl::Running) => Self::Running,
                (_, SyncControl::None) => Self::Idle,
            }
        }

        fn color(self) -> Retained<NSColor> {
            match self {
                Self::Idle => NSColor::tertiaryLabelColor(),
                Self::Running => NSColor::systemGreenColor(),
                Self::Paused => NSColor::systemOrangeColor(),
                Self::Problem => NSColor::systemRedColor(),
            }
        }
    }

    /// The head of the menu: the app's name over a light and the status, like other apps in
    /// the menu bar show theirs.
    fn header_title(look: &Look) -> Retained<NSAttributedString> {
        let title = NSMutableAttributedString::new();
        let add = |text: &str, font: &NSFont, color: &NSColor| {
            let (font, color): (&AnyObject, &AnyObject) = (font, color);
            let keys: [&NSAttributedStringKey; 2] =
                unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
            let attributes = NSDictionary::from_slices(&keys, &[font, color]);
            let part = unsafe {
                NSAttributedString::new_with_attributes(&NSString::from_str(text), &attributes)
            };
            title.appendAttributedString(&part);
        };
        add(
            APP_TITLE,
            &NSFont::boldSystemFontOfSize(TITLE_SIZE),
            &NSColor::labelColor(),
        );
        if !look.status.is_empty() {
            let font = NSFont::systemFontOfSize(STATUS_SIZE);
            add("\n", &font, &NSColor::labelColor());
            add(LIGHT, &font, &Light::of(look).color());
            add(
                &format!(" {}", look.status),
                &font,
                &NSColor::secondaryLabelColor(),
            );
        }
        Retained::into_super(title)
    }

    /// The icon in each style.
    struct Images {
        monochrome: Badged,
        colour: Badged,
    }

    /// The icon in one style, plain and with each dot.
    struct Badged {
        plain: Retained<NSImage>,
        paused: Retained<NSImage>,
        problem: Retained<NSImage>,
    }

    impl Images {
        fn new() -> Self {
            Self {
                // The menu bar draws only its shape, light or dark as the bar is; the dot is a
                // hole and a disc in it, whose meaning the menu tells.
                monochrome: Badged::new(&ICONS, true),
                colour: Badged::new(&COLOUR_ICONS, false),
            }
        }

        fn get(&self, style: Style, badge: Badge) -> &NSImage {
            let badged = match style {
                Style::Monochrome(_) => &self.monochrome,
                Style::Colour => &self.colour,
            };
            match badge {
                Badge::None => &badged.plain,
                Badge::Paused => &badged.paused,
                Badge::Problem => &badged.problem,
            }
        }
    }

    impl Badged {
        /// The icon of `pngs` with each dot; a `template` the menu bar draws in its colour.
        fn new(pngs: &[&[u8]], template: bool) -> Self {
            let image = |badge| {
                let image = image(pngs, POINTS, badge);
                image.setTemplate(template);
                image
            };
            Self {
                plain: image(Badge::None),
                paused: image(Badge::Paused),
                problem: image(Badge::Problem),
            }
        }
    }

    /// The image of `pngs`, one for each pixel density, `points` wide, with the dot of `badge`.
    fn image(pngs: &[&[u8]], points: f64, badge: Badge) -> Retained<NSImage> {
        let size = NSSize::new(points, points);
        let image = NSImage::initWithSize(NSImage::alloc(), size);
        for png in pngs {
            let Some((mut rgba, width, height)) = crate::decode_png(png) else {
                continue;
            };
            dot::draw(&mut rgba, width, height, badge);
            let Some(png) = encode_png(&rgba, width, height) else {
                continue;
            };
            if let Some(rep) = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&png)) {
                rep.setSize(size);
                image.addRepresentation(&rep);
            }
        }
        image
    }

    /// The RGBA image as a PNG, which AppKit reads its images from.
    fn encode_png(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
        writer.finish().ok()?;
        Some(png)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn every_size_decodes_and_encodes_again() {
            for png in ICONS.into_iter().chain(COLOUR_ICONS).chain(HEADER_ICONS) {
                let (rgba, width, height) = crate::decode_png(png).expect("decoded");
                let encoded = encode_png(&rgba, width, height).expect("encoded");
                assert_eq!(crate::decode_png(&encoded), Some((rgba, width, height)));
            }
        }

        #[test]
        fn the_menu_bar_icon_is_twice_as_sharp_on_retina() {
            let size = |png| crate::decode_png(png).map(|(_, width, height)| (width, height));
            assert_eq!(size(ICONS[0]), Some((18, 18)));
            assert_eq!(size(ICONS[1]), Some((36, 36)));
        }

        #[test]
        fn the_light_tells_how_the_sync_is_doing() {
            let look = |badge, sync| Look {
                badge,
                sync,
                ..Look::default()
            };
            assert_eq!(
                Light::of(&look(Badge::None, SyncControl::None)),
                Light::Idle
            );
            assert_eq!(
                Light::of(&look(Badge::None, SyncControl::Running)),
                Light::Running
            );
            assert_eq!(
                Light::of(&look(Badge::Paused, SyncControl::Paused)),
                Light::Paused
            );
            assert_eq!(
                Light::of(&look(Badge::Problem, SyncControl::Running)),
                Light::Problem
            );
        }

        #[test]
        fn the_reopen_event_is_the_finders() {
            assert_eq!(CORE_EVENT_CLASS, 0x6165_7674);
            assert_eq!(REOPEN_APPLICATION, 0x7261_7070);
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod imp {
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
}
