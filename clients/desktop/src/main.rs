#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod app_link;
mod atomic_file;
mod autostart;
mod background_prefs;
mod browser;
mod color_scheme;
mod device;
mod ellipsis;
mod events;
mod executor;
mod file_dialog;
mod icons;
mod last_server;
mod locale;
mod login;
mod notification;
mod protected;
mod session;
mod sso;
mod sync;
mod theme;
mod transfers;
mod tray;
mod update_prefs;
mod viewers;

const APP_TITLE: &str = "Home Space";
const APP_ID: &str = "home-space";
const FLATPAK_ID_VAR: &str = "FLATPAK_ID";
const FLATPAK_INFO: &str = "/.flatpak-info";
const WINDOW: iced::Size = iced::Size::new(1280.0, 800.0);
const MIN_WINDOW: iced::Size = iced::Size::new(480.0, 360.0);
const APP_ICON: &[u8] = include_bytes!("../packaging/home-space.png");
#[cfg(target_os = "macos")]
const APP_ICNS: &[u8] = include_bytes!("../packaging/home-space.icns");

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> iced::Result {
    locale::init_local_offset();
    let link = app_link::from_args();
    let background = link.is_none()
        && std::env::args()
            .skip(1)
            .any(|arg| arg == autostart::BACKGROUND_ARG);
    let handoff = match &link {
        Some(link) => app_link::Handoff::Link(link.clone()),
        None if background => app_link::Handoff::Ping,
        None => app_link::Handoff::Show,
    };
    if app_link::hand_over(&handoff) {
        return Ok(());
    }
    app_link::register();
    protected::files::sweep();
    #[cfg(target_os = "macos")]
    set_dock_icon();
    iced::daemon(
        move || app::App::new(link.clone(), background),
        app::App::update,
        app::App::view,
    )
    .title(APP_TITLE)
    .executor::<executor::Executor>()
    .subscription(app::App::subscription)
    .theme(app::App::theme)
    .settings(iced::Settings {
        id: Some(app_id()),
        default_font: theme::FONT,
        default_text_size: iced::Pixels(theme::TEXT_SIZE),
        ..iced::Settings::default()
    })
    .run()
}

pub fn app_id() -> String {
    std::env::var(FLATPAK_ID_VAR).unwrap_or_else(|_| APP_ID.to_owned())
}

pub fn in_flatpak() -> bool {
    std::path::Path::new(FLATPAK_INFO).exists()
}

pub fn window_settings(size: iced::Size) -> iced::window::Settings {
    iced::window::Settings {
        size,
        icon: window_icon(),
        min_size: Some(MIN_WINDOW),
        platform_specific: platform_specific(app_id()),
        exit_on_close_request: false,
        ..iced::window::Settings::default()
    }
}

#[cfg(target_os = "linux")]
fn platform_specific(app_id: String) -> iced::window::settings::PlatformSpecific {
    iced::window::settings::PlatformSpecific {
        application_id: app_id,
        ..iced::window::settings::PlatformSpecific::default()
    }
}

#[cfg(not(target_os = "linux"))]
fn platform_specific(_app_id: String) -> iced::window::settings::PlatformSpecific {
    iced::window::settings::PlatformSpecific::default()
}

fn window_icon() -> Option<iced::window::Icon> {
    let (rgba, width, height) = decode_png(APP_ICON)?;
    iced::window::icon::from_rgba(rgba, width, height).ok()
}

pub fn decode_png(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    rgba.truncate(info.buffer_size());
    Some((rgba, info.width, info.height))
}

#[cfg(target_os = "macos")]
fn set_dock_icon() {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSApplicationDidFinishLaunchingNotification,
        NSImage,
    };
    use objc2_foundation::{NSData, NSNotification, NSNotificationCenter};

    let block = RcBlock::new(|_: NonNull<NSNotification>| {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        let data = NSData::with_bytes(APP_ICNS);
        if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
            unsafe { app.setApplicationIconImage(Some(&image)) };
        }
    });
    std::mem::forget(unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationDidFinishLaunchingNotification),
            None,
            None,
            &block,
        )
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn window_icon_decodes() {
        assert!(super::window_icon().is_some());
    }
}
