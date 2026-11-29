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
    include_bytes!("../../packaging/icons/hicolor/22x22/apps/home-space.png"),
    include_bytes!("../../packaging/icons/hicolor/32x32/apps/home-space.png"),
    include_bytes!("../../packaging/icons/hicolor/48x48/apps/home-space.png"),
    include_bytes!("../../packaging/icons/hicolor/64x64/apps/home-space.png"),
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
