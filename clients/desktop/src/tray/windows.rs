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
            AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
            DestroyMenu, DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics, HICON,
            HMENU, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage,
            RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SM_MENUDROPALIGNMENT,
            SetForegroundWindow, SetMenuDefaultItem, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY,
            TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage,
            WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_NULL, WM_SETTINGCHANGE, WNDCLASSW,
            WS_OVERLAPPED,
        },
    },
};

use super::{
    Badge, Event, Look, OPEN, PAUSE, QUIT, RESUME, Shade, Style, SyncControl, dot, raster,
};
use crate::{APP_TITLE, notification::Notice};

const CLASS: &str = "HomeSpaceTray";
const THREAD: &str = "tray";
const ICON_ID: u32 = 1;
const ICON_MESSAGE: u32 = WM_APP + 1;
const LOOK_MESSAGE: u32 = WM_APP + 2;
const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
const TASKBAR_CREATED: &str = "TaskbarCreated";
const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const SYSTEM_USES_LIGHT_THEME: &str = "SystemUsesLightTheme";
const LIGHT: [u8; 3] = [0xFF, 0xFF, 0xFF];
const DARK: [u8; 3] = [0x1C, 0x1C, 0x1C];
const SMALL_ICON: u32 = 16;

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static TASKBAR_CREATED_MESSAGE: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy)]
struct Window(HWND);

// SAFETY: an HWND is an opaque number that is never dereferenced. The window belongs to the
// tray's thread, which alone creates it, destroys it and reads its messages. Other threads only
// hand the number to calls that Windows lets any thread make. `PostMessageW` (`Handle::show` and
// `Removal`) queues a message for the window's own thread. `Shell_NotifyIconW` with `NIM_DELETE`
// (`Removal`) sends the shell a copy of the data naming the icon. Both fail harmlessly once the
// window is gone.
unsafe impl Send for Window {}
// SAFETY: as for `Send`: a shared `Window` gives only that number, which the calls above take by
// value.
unsafe impl Sync for Window {}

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

pub fn notify(notice: &Notice) {
    let window = WINDOW.load(Ordering::Acquire);
    if window.is_null() {
        return;
    }
    let (title, text) = if notice.body().is_empty() {
        ("", notice.summary())
    } else {
        (notice.summary(), notice.body())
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

struct Removal(Window);

impl Drop for Removal {
    fn drop(&mut self) {
        remove(self.0.0);
        // SAFETY: posting to a window that is gone by now fails, and changes nothing.
        unsafe { PostMessageW(self.0.0, WM_CLOSE, 0, 0) };
    }
}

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
    let _ = WINDOW.compare_exchange(window, ptr::null_mut(), Ordering::AcqRel, Ordering::Relaxed);
    TRAY.take();
}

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

fn with_tray<R>(work: impl FnOnce(&mut Tray) -> R) -> Option<R> {
    TRAY.with(|tray| {
        let mut tray = tray.try_borrow_mut().ok()?;
        tray.as_mut().map(work)
    })
}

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

    fn add(&self) -> bool {
        let mut data = self.data();
        data.uFlags |= NIF_MESSAGE;
        data.uCallbackMessage = ICON_MESSAGE;
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: the data is whole for each message, and the shell copies it.
        unsafe {
            (Shell_NotifyIconW(NIM_ADD, &data) != 0 || Shell_NotifyIconW(NIM_MODIFY, &data) != 0)
                && Shell_NotifyIconW(NIM_SETVERSION, &data) != 0
        }
    }

    fn update(&self) {
        // SAFETY: the data is whole, and the shell copies it.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data()) };
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut data = icon_data(self.window);
        data.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.hIcon = self.icons.get(self.look.badge);
        copy_wide(&mut data.szTip, &tip(&self.look));
        data
    }

    fn take_looks(&mut self) {
        if let Some(look) = self.looks.try_iter().last() {
            self.look = look;
            self.redraw();
            self.update();
        }
    }

    fn restyle(&mut self) {
        if self.redraw() {
            self.update();
        }
    }

    fn add_again(&mut self) {
        self.redraw();
        let shown = self.add();
        self.tell(Event::Shown(shown));
    }

    fn redraw(&mut self) -> bool {
        let spec = Spec::now(self.look.style);
        let changed = spec != self.icons.spec;
        if changed {
            self.icons = Icons::new(spec);
        }
        changed
    }
}

fn remove(window: HWND) {
    // SAFETY: the data names the icon; one that is gone by now fails the call.
    unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(window)) };
}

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
    Status(String),
    Separator,
}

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

fn escape(text: &str) -> String {
    text.replace('&', "&&")
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Spec {
    shade: Option<Shade>,
    size: u32,
}

impl Spec {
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

fn small_icon_size() -> u32 {
    // SAFETY: reads a setting.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
    u32::try_from(size)
        .ok()
        .filter(|&size| size > 0)
        .unwrap_or(SMALL_ICON)
}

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

struct Icon(HICON);

impl Icon {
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

fn mask_len(size: u32) -> usize {
    (size.div_ceil(16) * 2 * size) as usize
}

fn words(value: usize) -> (u16, u16) {
    (value as u16, (value >> 16) as u16)
}

fn point(value: usize) -> (i32, i32) {
    let (x, y) = words(value);
    (i32::from(x as i16), i32::from(y as i16))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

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
