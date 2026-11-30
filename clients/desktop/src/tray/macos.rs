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
    NSFontAttributeName, NSForegroundColorAttributeName, NSImage, NSMenu, NSMenuItem, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{
    NSAttributedString, NSAttributedStringKey, NSData, NSDictionary, NSMutableAttributedString,
    NSSize, NSString, ns_string,
};

use super::{Badge, Event, Look, OPEN, PAUSE, QUIT, RESUME, Style, SyncControl, dot};
use crate::APP_TITLE;

const POINTS: f64 = 18.0;
const ICONS: [&[u8]; 2] = [
    include_bytes!("../../packaging/icons/menubar/home-space.png"),
    include_bytes!("../../packaging/icons/menubar/home-space@2x.png"),
];
const COLOUR_ICONS: [&[u8]; 2] = [
    include_bytes!("../../packaging/icons/hicolor/24x24/apps/home-space.png"),
    include_bytes!("../../packaging/icons/hicolor/48x48/apps/home-space.png"),
];
const HEADER_POINTS: f64 = 32.0;
const HEADER_ICONS: [&[u8]; 2] = [
    include_bytes!("../../packaging/icons/hicolor/32x32/apps/home-space.png"),
    include_bytes!("../../packaging/icons/hicolor/64x64/apps/home-space.png"),
];
const TITLE_SIZE: f64 = 14.0;
const STATUS_SIZE: f64 = 12.0;
const LIGHT: &str = "\u{25CF}";
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const REOPEN_APPLICATION: u32 = u32::from_be_bytes(*b"rapp");

thread_local! {
    static ICON: RefCell<Option<StatusIcon>> = const { RefCell::new(None) };
}

#[derive(Clone)]
pub struct Handle(());

impl fmt::Debug for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("tray::Handle")
    }
}

impl Handle {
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
        on_main(move |mtm| ICON.set(Some(StatusIcon::new(events, mtm))));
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

fn on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            work(mtm);
        }
    });
}

define_class!(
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

struct StatusIcon {
    item: Retained<NSStatusItem>,
    target: Retained<Target>,
    header: Retained<NSMenuItem>,
    pause: Retained<NSMenuItem>,
    resume: Retained<NSMenuItem>,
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

        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Light {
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

struct Images {
    monochrome: Badged,
    colour: Badged,
}

struct Badged {
    plain: Retained<NSImage>,
    paused: Retained<NSImage>,
    problem: Retained<NSImage>,
}

impl Images {
    fn new() -> Self {
        Self {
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
