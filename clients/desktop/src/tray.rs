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

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const OPEN: &str = "Open Home Space";
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const PAUSE: &str = "Pause syncing";
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const RESUME: &str = "Resume syncing";
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const QUIT: &str = "Quit Home Space";

/// The dot on the icon: a badge drawn into its pixels.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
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

/// The icons drawn from their SVGs, at the size a tray asks for.
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod raster {
    use resvg::{tiny_skia, usvg};

    /// The house alone, drawn in one shade for the monochrome icon.
    const HOUSE: &str = include_str!("../packaging/home-space-menubar.svg");
    /// The app's icon, in its colours.
    #[cfg(any(test, target_os = "windows"))]
    const COLOUR: &str = include_str!("../packaging/home-space.svg");

    /// The house, `size` pixels square, in `colour`, as an RGBA image. Trays draw the pixels as
    /// they are, so the shade is picked for the panel by the caller.
    pub fn house(colour: [u8; 3], size: u32) -> Option<Vec<u8>> {
        let pixmap = render(HOUSE, size)?;
        // Only the coverage counts, which the alpha keeps.
        let rgba = pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| [colour[0], colour[1], colour[2], pixel.alpha()])
            .collect();
        Some(rgba)
    }

    /// The app's icon, `size` pixels square, as an RGBA image.
    #[cfg(any(test, target_os = "windows"))]
    pub fn colour(size: u32) -> Option<Vec<u8>> {
        let pixmap = render(COLOUR, size)?;
        let rgba = pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let pixel = pixel.demultiply();
                [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
            })
            .collect();
        Some(rgba)
    }

    fn render(svg: &str, size: u32) -> Option<tiny_skia::Pixmap> {
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).ok()?;
        let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
        let scale = tiny_skia::Transform::from_scale(
            size as f32 / tree.size().width(),
            size as f32 / tree.size().height(),
        );
        resvg::render(&tree, scale, &mut pixmap.as_mut());
        Some(pixmap)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_colour_icon_has_the_light_schemes_tile_and_round_corners() {
            let size = 64;
            let rgba = colour(size).expect("rendered");
            let at = |x: u32, y: u32| {
                let start = ((y * size + x) * 4) as usize;
                rgba[start..start + 4].to_vec()
            };
            assert_eq!(at(32, 2), vec![0x25, 0x63, 0xEB, 255]);
            assert_eq!(at(0, 0)[3], 0);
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

    use super::{
        Badge, Event, Look, OPEN, PAUSE, QUIT, RESUME, Shade, Style, SyncControl, dot, raster,
    };
    use crate::{APP_ID, APP_TITLE};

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
        SIZES
            .iter()
            .filter_map(|&size| raster::house(colour, size).map(|rgba| (rgba, size, size)))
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

#[cfg(target_os = "windows")]
mod imp {
    use std::{
        cell::RefCell,
        ffi::c_void,
        fmt, mem, ptr,
        sync::{
            atomic::{AtomicPtr, AtomicU32, Ordering},
            mpsc as std_mpsc,
        },
        thread,
    };

    use iced::{
        Subscription,
        futures::{
            SinkExt, Stream, StreamExt,
            channel::{mpsc, oneshot},
        },
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        },
        UI::{
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_REALTIME, NIF_SHOWTIP, NIF_TIP, NIIF_NONE,
                NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NINF_KEY,
                NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
                DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetMessageW,
                GetSystemMetrics, HICON, HMENU, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG,
                PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON,
                SM_MENUDROPALIGNMENT, SetForegroundWindow, SetMenuDefaultItem, TPM_BOTTOMALIGN,
                TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_RIGHTBUTTON,
                TrackPopupMenuEx, TranslateMessage, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
                WM_NULL, WM_SETTINGCHANGE, WNDCLASSW, WS_OVERLAPPED,
            },
        },
    };

    use super::{
        Badge, Event, Look, OPEN, PAUSE, QUIT, RESUME, Shade, Style, SyncControl, dot, raster,
    };
    use crate::{APP_TITLE, notification::Notice};

    /// The class of the hidden window that the icon's clicks and the app's looks come to.
    const CLASS: &str = "HomeSpaceTray";
    const THREAD: &str = "tray";
    /// The window's one icon.
    const ICON_ID: u32 = 1;
    /// A click, a key or a menu asked for on the icon.
    const ICON_MESSAGE: u32 = WM_APP + 1;
    /// A new look waits in the window's channel.
    const LOOK_MESSAGE: u32 = WM_APP + 2;
    /// The icon chosen with the keyboard, as `NIN_KEYSELECT` in the SDK's headers.
    const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
    /// What Explorer tells every top-level window when the taskbar comes up again.
    const TASKBAR_CREATED: &str = "TaskbarCreated";
    /// Where Windows keeps whether the taskbar is light: Settings → Personalization → Colors,
    /// the Windows mode.
    const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    const SYSTEM_USES_LIGHT_THEME: &str = "SystemUsesLightTheme";
    /// The shades of the monochrome icon, as the taskbar's own icons are: white on a dark
    /// taskbar, near black on a light one.
    const LIGHT: [u8; 3] = [0xFF, 0xFF, 0xFF];
    const DARK: [u8; 3] = [0x1C, 0x1C, 0x1C];
    /// The size of a small icon before the system tells it.
    const SMALL_ICON: u32 = 16;

    thread_local! {
        /// The icon, on the thread of its window.
        static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    }

    /// The window of the running icon, which notifications come from; null while there is none.
    static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
    /// The number Windows gave [`TASKBAR_CREATED`]; zero until it is asked.
    static TASKBAR_CREATED_MESSAGE: AtomicU32 = AtomicU32::new(0);

    /// The hidden window, which other threads post to.
    #[derive(Clone, Copy)]
    struct Window(HWND);

    // SAFETY: a window handle is a plain number that any thread may post messages to and name to
    // the shell; it is never dereferenced.
    unsafe impl Send for Window {}
    // SAFETY: as for `Send`: nothing is reached through the handle.
    unsafe impl Sync for Window {}

    /// Sets the look of the running icon.
    #[derive(Clone)]
    pub struct Handle {
        window: Window,
        looks: std_mpsc::Sender<Look>,
    }

    impl fmt::Debug for Handle {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("tray::Handle")
        }
    }

    impl Handle {
        /// Shows `look`.
        pub async fn show(self, look: Look) {
            if self.looks.send(look).is_ok() {
                // SAFETY: posting to a window that is gone by now fails, and changes nothing.
                unsafe { PostMessageW(self.window.0, LOOK_MESSAGE, 0, 0) };
            }
        }
    }

    pub fn subscription() -> Subscription<Event> {
        Subscription::run(running)
    }

    pub fn window_shown(_shown: bool) {}

    /// Shows `notice` as a balloon from the icon, which Windows turns into a notification; a
    /// brief one is dropped when it cannot be shown at once. Without the icon there is none.
    pub fn notify(notice: &Notice) {
        let window = WINDOW.load(Ordering::Acquire);
        if window.is_null() {
            return;
        }
        let (title, text) = if notice.body.is_empty() {
            ("", notice.summary.as_str())
        } else {
            (notice.summary.as_str(), notice.body.as_str())
        };
        let mut data = icon_data(window);
        data.uFlags = NIF_INFO | if notice.brief { NIF_REALTIME } else { 0 };
        data.dwInfoFlags = NIIF_NONE;
        copy_wide(&mut data.szInfoTitle, title);
        copy_wide(&mut data.szInfo, text);
        // SAFETY: the data names the app's icon, which the shell copies the text from; an icon
        // that is gone by now fails the call.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    fn running() -> impl Stream<Item = Event> {
        iced::stream::channel(8, async move |mut output: mpsc::Sender<Event>| {
            let (events, mut received) = mpsc::unbounded();
            let (looks, pending) = std_mpsc::channel();
            let (started, start) = oneshot::channel();
            let spawned = thread::Builder::new()
                .name(THREAD.to_owned())
                .spawn(move || run(events, pending, started));
            if spawned.is_err() {
                return;
            }
            let Ok(Some(window)) = start.await else {
                return;
            };
            // The icon goes with the subscription, and with the app when it quits: the shell
            // would keep showing it until the mouse passes over it.
            let _removal = Removal(window);
            if output
                .send(Event::Ready(Handle { window, looks }))
                .await
                .is_err()
            {
                return;
            }
            while let Some(event) = received.next().await {
                if output.send(event).await.is_err() {
                    return;
                }
            }
        })
    }

    /// Takes the icon down and closes its window, which ends its thread.
    struct Removal(Window);

    impl Drop for Removal {
        fn drop(&mut self) {
            remove(self.0.0);
            // SAFETY: posting to a window that is gone by now fails, and changes nothing.
            unsafe { PostMessageW(self.0.0, WM_CLOSE, 0, 0) };
        }
    }

    /// The icon's thread: its window, and the messages to it until it closes.
    fn run(
        events: mpsc::UnboundedSender<Event>,
        looks: std_mpsc::Receiver<Look>,
        started: oneshot::Sender<Option<Window>>,
    ) {
        let Some(window) = create_window() else {
            let _ = started.send(None);
            return;
        };
        let look = Look::default();
        let tray = Tray {
            window,
            events,
            looks,
            icons: Icons::new(Spec::now(look.style)),
            look,
        };
        // At login the taskbar may not be up yet; it says so when it is.
        if !tray.add() {
            tray.tell(Event::Shown(false));
        }
        TRAY.set(Some(tray));
        WINDOW.store(window, Ordering::Release);
        if started.send(Some(Window(window))).is_err() {
            // SAFETY: the window is this thread's own.
            unsafe { DestroyWindow(window) };
        }
        pump();
        let _ =
            WINDOW.compare_exchange(window, ptr::null_mut(), Ordering::AcqRel, Ordering::Relaxed);
        TRAY.take();
    }

    /// A window that is never shown: the shell sends it the icon's clicks, and it hears of the
    /// taskbar coming back and of settings changing, which only top-level windows do.
    fn create_window() -> Option<HWND> {
        let class = wide(CLASS);
        let title = wide(APP_TITLE);
        let taskbar_created = wide(TASKBAR_CREATED);
        // SAFETY: the names outlive the calls, which copy them; the class's procedure is a
        // function of the program. All zeros is an empty class.
        unsafe {
            let instance = GetModuleHandleW(ptr::null());
            let mut class_info: WNDCLASSW = mem::zeroed();
            class_info.lpfnWndProc = Some(window_proc);
            class_info.hInstance = instance;
            class_info.lpszClassName = class.as_ptr();
            // A restarted subscription registers it again, which fails and leaves the first.
            RegisterClassW(&class_info);
            TASKBAR_CREATED_MESSAGE.store(
                RegisterWindowMessageW(taskbar_created.as_ptr()),
                Ordering::Relaxed,
            );
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null(),
            );
            (!window.is_null()).then_some(window)
        }
    }

    /// Hands the thread's messages to its window until it is destroyed.
    fn pump() {
        // SAFETY: all zeros is an empty message, which the loop fills.
        let mut message: MSG = unsafe { mem::zeroed() };
        // SAFETY: the message is this thread's own, as it came.
        while unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    extern "system" fn window_proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            ICON_MESSAGE => icon_message(wparam, lparam),
            LOOK_MESSAGE => {
                with_tray(Tray::take_looks);
            }
            WM_SETTINGCHANGE => {
                with_tray(Tray::restyle);
            }
            WM_DESTROY => {
                remove(window);
                // SAFETY: ends this thread's loop.
                unsafe { PostQuitMessage(0) };
            }
            _ if is_taskbar_created(message) => {
                with_tray(Tray::add_again);
            }
            // SAFETY: the window's own message, as it came.
            _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
        0
    }

    fn is_taskbar_created(message: u32) -> bool {
        let taskbar_created = TASKBAR_CREATED_MESSAGE.load(Ordering::Relaxed);
        taskbar_created != 0 && message == taskbar_created
    }

    /// The icon, unless a call from inside its own method has it: a menu's loop hands on
    /// messages while it is open.
    fn with_tray<R>(work: impl FnOnce(&mut Tray) -> R) -> Option<R> {
        TRAY.with(|tray| {
            let mut tray = tray.try_borrow_mut().ok()?;
            tray.as_mut().map(work)
        })
    }

    /// With version 4, the event is in the low word of `lparam` and the point it happened at in
    /// `wparam`.
    fn icon_message(wparam: WPARAM, lparam: LPARAM) {
        let (event, _icon) = words(lparam as usize);
        match u32::from(event) {
            NIN_SELECT | KEY_SELECT => {
                with_tray(|tray| tray.tell(Event::Open));
            }
            WM_CONTEXTMENU => {
                let (x, y) = point(wparam);
                open_menu(x, y);
            }
            _ => {}
        }
    }

    /// Opens the menu at the point, and tells the app what was chosen.
    fn open_menu(x: i32, y: i32) {
        let Some((window, Some(menu))) =
            with_tray(|tray| (tray.window, Menu::new(&entries(&tray.look))))
        else {
            return;
        };
        // SAFETY: the menu and the window are this thread's own; the menu outlives the call.
        let chosen = unsafe {
            // The menu closes when clicked away from only while its window is in front, and the
            // next one opens only once a message follows this one (Microsoft's KB135788).
            SetForegroundWindow(window);
            let chosen = TrackPopupMenuEx(menu.0, menu_flags(), x, y, window, ptr::null());
            PostMessageW(window, WM_NULL, 0, 0);
            chosen
        };
        if let Some(command) = u32::try_from(chosen).ok().and_then(Command::from_id) {
            with_tray(|tray| tray.tell(command.event()));
        }
    }

    /// The menu returns its choice and opens beside the icon, up from the taskbar, on the side
    /// the user's menus open to.
    fn menu_flags() -> u32 {
        // SAFETY: reads a setting.
        let right = unsafe { GetSystemMetrics(SM_MENUDROPALIGNMENT) } != 0;
        let side = if right { TPM_RIGHTALIGN } else { TPM_LEFTALIGN };
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | side
    }

    struct Tray {
        window: HWND,
        events: mpsc::UnboundedSender<Event>,
        looks: std_mpsc::Receiver<Look>,
        look: Look,
        icons: Icons,
    }

    impl Tray {
        fn tell(&self, event: Event) {
            let _ = self.events.unbounded_send(event);
        }

        /// Puts the icon in the tray, or updates the one there; false while there is no
        /// taskbar.
        fn add(&self) -> bool {
            let mut data = self.data();
            data.uFlags |= NIF_MESSAGE;
            data.uCallbackMessage = ICON_MESSAGE;
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            // SAFETY: the data is whole for each message, and the shell copies it.
            unsafe {
                (Shell_NotifyIconW(NIM_ADD, &data) != 0
                    || Shell_NotifyIconW(NIM_MODIFY, &data) != 0)
                    && Shell_NotifyIconW(NIM_SETVERSION, &data) != 0
            }
        }

        fn update(&self) {
            // SAFETY: the data is whole, and the shell copies it.
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data()) };
        }

        /// The icon and its tooltip as they look now.
        fn data(&self) -> NOTIFYICONDATAW {
            let mut data = icon_data(self.window);
            data.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
            data.hIcon = self.icons.get(self.look.badge);
            copy_wide(&mut data.szTip, &tip(&self.look));
            data
        }

        /// Shows the last look the app sent.
        fn take_looks(&mut self) {
            if let Some(look) = self.looks.try_iter().last() {
                self.look = look;
                self.redraw();
                self.update();
            }
        }

        /// Follows a change of settings: the taskbar turned light or dark, or its scale changed.
        fn restyle(&mut self) {
            if self.redraw() {
                self.update();
            }
        }

        /// Puts the icon back on a taskbar that came up again, as after Explorer restarted.
        fn add_again(&mut self) {
            self.redraw();
            let shown = self.add();
            self.tell(Event::Shown(shown));
        }

        /// Draws the icons again when they would look different now; whether they did.
        fn redraw(&mut self) -> bool {
            let spec = Spec::now(self.look.style);
            let changed = spec != self.icons.spec;
            if changed {
                self.icons = Icons::new(spec);
            }
            changed
        }
    }

    /// Takes the window's icon out of the tray.
    fn remove(window: HWND) {
        // SAFETY: the data names the icon; one that is gone by now fails the call.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(window)) };
    }

    /// The data that names the window's icon, and nothing else yet.
    fn icon_data(window: HWND) -> NOTIFYICONDATAW {
        // SAFETY: plain data, for which all zeros is empty.
        let mut data: NOTIFYICONDATAW = unsafe { mem::zeroed() };
        data.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = window;
        data.uID = ICON_ID;
        data
    }

    fn tip(look: &Look) -> String {
        if look.status.is_empty() {
            APP_TITLE.to_owned()
        } else {
            format!("{APP_TITLE}\n{}", look.status)
        }
    }

    /// The menu's choices.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Command {
        Open = 1,
        Pause,
        Resume,
        Quit,
    }

    impl Command {
        const ALL: [Self; 4] = [Self::Open, Self::Pause, Self::Resume, Self::Quit];

        fn id(self) -> u32 {
            self as u32
        }

        fn from_id(id: u32) -> Option<Self> {
            Self::ALL.into_iter().find(|command| command.id() == id)
        }

        fn label(self) -> &'static str {
            match self {
                Self::Open => OPEN,
                Self::Pause => PAUSE,
                Self::Resume => RESUME,
                Self::Quit => QUIT,
            }
        }

        fn event(self) -> Event {
            match self {
                Self::Open => Event::Open,
                Self::Pause => Event::PauseSync(true),
                Self::Resume => Event::PauseSync(false),
                Self::Quit => Event::Quit,
            }
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Entry {
        Command(Command),
        /// How the sync is doing, which cannot be chosen.
        Status(String),
        Separator,
    }

    /// The menu for `look`: open, how the sync is doing and its pause, and quit.
    fn entries(look: &Look) -> Vec<Entry> {
        let status = (!look.status.is_empty()).then(|| Entry::Status(escape(&look.status)));
        let sync = match look.sync {
            SyncControl::None => None,
            SyncControl::Running => Some(Entry::Command(Command::Pause)),
            SyncControl::Paused => Some(Entry::Command(Command::Resume)),
        };
        let about_sync: Vec<Entry> = status.into_iter().chain(sync).collect();
        let after_sync = (!about_sync.is_empty()).then_some(Entry::Separator);
        [Entry::Command(Command::Open), Entry::Separator]
            .into_iter()
            .chain(about_sync)
            .chain(after_sync)
            .chain([Entry::Command(Command::Quit)])
            .collect()
    }

    /// A menu label shows `text` as it is: an ampersand there marks an access key.
    fn escape(text: &str) -> String {
        text.replace('&', "&&")
    }

    /// A popup menu, destroyed with it.
    struct Menu(HMENU);

    impl Menu {
        fn new(entries: &[Entry]) -> Option<Self> {
            // SAFETY: a new menu, which `Menu` owns.
            let menu = Self(unsafe { CreatePopupMenu() });
            if menu.0.is_null() {
                return None;
            }
            for entry in entries {
                let (flags, id, label) = match entry {
                    Entry::Command(command) => (MF_STRING, command.id(), command.label()),
                    Entry::Status(status) => (MF_STRING | MF_GRAYED, 0, status.as_str()),
                    Entry::Separator => (MF_SEPARATOR, 0, ""),
                };
                let label = wide(label);
                // SAFETY: the label outlives the call, which copies it.
                unsafe { AppendMenuW(menu.0, flags, id as usize, label.as_ptr()) };
            }
            // SAFETY: the menu is `Menu`'s own.
            unsafe { SetMenuDefaultItem(menu.0, Command::Open.id(), 0) };
            Some(menu)
        }
    }

    impl Drop for Menu {
        fn drop(&mut self) {
            // SAFETY: the menu is `Menu`'s own, and no one uses it after.
            unsafe { DestroyMenu(self.0) };
        }
    }

    /// What the icons are drawn as: the house in a shade, or the app's colours without one, at a
    /// size in pixels.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Spec {
        shade: Option<Shade>,
        size: u32,
    }

    impl Spec {
        /// What `style` is drawn as now: the house in the shade for the taskbar, which Windows
        /// tells rather than the app, at the size the taskbar shows icons at.
        fn now(style: Style) -> Self {
            Self {
                shade: match style {
                    Style::Colour => None,
                    Style::Monochrome(_) => Some(taskbar_shade()),
                },
                size: small_icon_size(),
            }
        }
    }

    /// The shade that stands out on the taskbar: light unless Windows says the taskbar is light.
    fn taskbar_shade() -> Shade {
        let (key, value) = (wide(PERSONALIZE), wide(SYSTEM_USES_LIGHT_THEME));
        let mut light: u32 = 0;
        let mut size = mem::size_of::<u32>() as u32;
        // SAFETY: the names outlive the call, and the value it writes is the u32 it is given.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                ptr::null_mut(),
                (&raw mut light).cast(),
                &mut size,
            )
        };
        if status == ERROR_SUCCESS && light != 0 {
            Shade::Dark
        } else {
            Shade::Light
        }
    }

    /// The size of the taskbar's icons, for the scale of the main screen.
    fn small_icon_size() -> u32 {
        // SAFETY: reads a setting.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
        u32::try_from(size)
            .ok()
            .filter(|&size| size > 0)
            .unwrap_or(SMALL_ICON)
    }

    /// The icon in one style, plain and with each dot.
    struct Icons {
        spec: Spec,
        plain: Icon,
        paused: Icon,
        problem: Icon,
    }

    impl Icons {
        fn new(spec: Spec) -> Self {
            let rgba = match spec.shade {
                Some(Shade::Light) => raster::house(LIGHT, spec.size),
                Some(Shade::Dark) => raster::house(DARK, spec.size),
                None => raster::colour(spec.size),
            };
            let with = |badge| {
                Icon::new(
                    rgba.as_deref().map(|rgba| {
                        let mut rgba = rgba.to_vec();
                        dot::draw(&mut rgba, spec.size, spec.size, badge);
                        rgba
                    }),
                    spec.size,
                )
            };
            Self {
                spec,
                plain: with(Badge::None),
                paused: with(Badge::Paused),
                problem: with(Badge::Problem),
            }
        }

        fn get(&self, badge: Badge) -> HICON {
            match badge {
                Badge::None => self.plain.0,
                Badge::Paused => self.paused.0,
                Badge::Problem => self.problem.0,
            }
        }
    }

    /// An icon of the system, destroyed with it; null when it could not be made, which the tray
    /// shows as empty.
    struct Icon(HICON);

    impl Icon {
        /// The icon of an RGBA image `size` pixels square.
        fn new(rgba: Option<Vec<u8>>, size: u32) -> Self {
            let (Some(rgba), Ok(side)) = (rgba, i32::try_from(size)) else {
                return Self(ptr::null_mut());
            };
            let bgra: Vec<u8> = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&[red, green, blue, alpha]| [blue, green, red, alpha])
                .collect();
            // With an alpha in the colours, the mask does not show; all zeros keeps every pixel.
            let mask = vec![0; mask_len(size)];
            // SAFETY: both images hold the `size` rows of `size` pixels the call reads, which it
            // copies.
            Self(unsafe {
                CreateIcon(
                    GetModuleHandleW(ptr::null()),
                    side,
                    side,
                    1,
                    32,
                    mask.as_ptr(),
                    bgra.as_ptr(),
                )
            })
        }
    }

    impl Drop for Icon {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the icon is `Icon`'s own; the shell keeps a copy of what it shows.
                unsafe { DestroyIcon(self.0) };
            }
        }
    }

    /// The bytes of an icon's mask `size` pixels square: a bit a pixel, in rows of whole 16-bit
    /// words.
    fn mask_len(size: u32) -> usize {
        (size.div_ceil(16) * 2 * size) as usize
    }

    /// The low and the high word of a message's parameter.
    fn words(value: usize) -> (u16, u16) {
        (value as u16, (value >> 16) as u16)
    }

    /// The point in a message's parameter, whose words are signed: a screen left of or above the
    /// main one has negative ones.
    fn point(value: usize) -> (i32, i32) {
        let (x, y) = words(value);
        (i32::from(x as i16), i32::from(y as i16))
    }

    /// `text` with a null after it, as Windows takes its strings.
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// Copies `text` into a buffer of fixed size, cut at a whole character to leave room for the
    /// null after it.
    fn copy_wide(target: &mut [u16], text: &str) {
        let room = target.len().saturating_sub(1);
        let mut at: usize = 0;
        for character in text.chars() {
            let mut units = [0; 2];
            let units = character.encode_utf16(&mut units);
            let Some(end) = at.checked_add(units.len()).filter(|&end| end <= room) else {
                break;
            };
            target[at..end].copy_from_slice(units);
            at = end;
        }
        target[at..].fill(0);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_menu_has_open_and_quit_when_nothing_syncs() {
            assert_eq!(
                entries(&Look::default()),
                vec![
                    Entry::Command(Command::Open),
                    Entry::Separator,
                    Entry::Command(Command::Quit),
                ]
            );
        }

        #[test]
        fn the_menu_tells_the_status_and_pauses_a_running_sync() {
            let look = Look {
                status: "Up to date".to_owned(),
                sync: SyncControl::Running,
                ..Look::default()
            };
            assert_eq!(
                entries(&look),
                vec![
                    Entry::Command(Command::Open),
                    Entry::Separator,
                    Entry::Status("Up to date".to_owned()),
                    Entry::Command(Command::Pause),
                    Entry::Separator,
                    Entry::Command(Command::Quit),
                ]
            );
        }

        #[test]
        fn a_paused_sync_is_resumed() {
            let look = Look {
                sync: SyncControl::Paused,
                ..Look::default()
            };
            assert!(entries(&look).contains(&Entry::Command(Command::Resume)));
        }

        #[test]
        fn every_command_comes_back_from_its_id() {
            for command in Command::ALL {
                assert_eq!(Command::from_id(command.id()), Some(command));
            }
            assert_eq!(Command::from_id(0), None);
        }

        #[test]
        fn ampersands_show_in_menu_labels() {
            assert_eq!(escape("Tom & Jerry.mp4"), "Tom && Jerry.mp4");
        }

        #[test]
        fn a_point_left_of_the_main_screen_is_negative() {
            let packed = (0x0010_usize << 16) | 0xFFF6;
            assert_eq!(point(packed), (-10, 16));
        }

        #[test]
        fn the_mask_rows_are_whole_words() {
            assert_eq!(mask_len(16), 32);
            assert_eq!(mask_len(24), 96);
        }

        #[test]
        fn long_text_is_cut_with_room_for_the_null() {
            let mut target = [1; 4];
            copy_wide(&mut target, "abcdef");
            assert_eq!(
                target,
                [u16::from(b'a'), u16::from(b'b'), u16::from(b'c'), 0]
            );
        }

        #[test]
        fn a_character_of_two_units_is_not_cut_in_half() {
            let mut target = [1; 3];
            copy_wide(&mut target, "a\u{1F600}");
            assert_eq!(target, [u16::from(b'a'), 0, 0]);
        }

        #[test]
        fn every_icon_is_made() {
            for shade in [None, Some(Shade::Light), Some(Shade::Dark)] {
                let icons = Icons::new(Spec { shade, size: 24 });
                assert!(!icons.plain.0.is_null());
                assert!(!icons.problem.0.is_null());
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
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
