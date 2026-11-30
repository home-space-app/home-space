use client_core::icon::NodeIcon;
use iced::{
    Color, Element, Theme,
    widget::{svg, svg::Handle},
};

use protocol::Node;

use crate::theme;

pub const ICON_SIZE: f32 = 20.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Folder,
    FolderOutline,
    FolderShared,
    Back,
    Schedule,
    Laptop,
    Language,
    Smartphone,
    Home,
    Search,
    MoreVert,
    Image,
    Document,
    Other,
    Upload,
    Download,
    NewFolder,
    Rename,
    Move,
    Delete,
    Restore,
    Inventory,
    EmptyBin,
    Refresh,
    Up,
    Close,
    Info,
    Check,
    Down,
    Dns,
    Key,
    Visibility,
    VisibilityOff,
    CloudOff,
    ExpandMore,
    ExpandLess,
    Chevron,
    ChevronLeft,
    Error,
    More,
    Sync,
    FolderOpen,
    Synced,
    SyncProblem,
    SyncDisabled,
    Web,
    Update,
    SignOut,
    Devices,
    Pause,
    Resume,
    Stop,
    ClearAll,
    Lock,
    LockOpen,
    Public,
    Group,
    PersonAdd,
    SwapVert,
    SaveToServer,
    UploadFolder,
    Send,
    Person,
    Add,
    Share,
    Link,
    LinkOff,
    PersonRemove,
    Copy,
    Event,
    ZoomIn,
    ZoomOut,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    Text,
    Muted,
    Accent,
    AccentFaded,
    OnAccent,
    Success,
    Danger,
    Disabled,
}

impl Icon {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Folder => include_bytes!("../assets/icons/folder_fill.svg"),
            Self::FolderOutline => include_bytes!("../assets/icons/folder.svg"),
            Self::Back => include_bytes!("../assets/icons/arrow_back.svg"),
            Self::Schedule => include_bytes!("../assets/icons/schedule.svg"),
            Self::Laptop => include_bytes!("../assets/icons/laptop.svg"),
            Self::Language => include_bytes!("../assets/icons/language.svg"),
            Self::Smartphone => include_bytes!("../assets/icons/smartphone.svg"),
            Self::Home => include_bytes!("../assets/icons/home.svg"),
            Self::Search => include_bytes!("../assets/icons/search.svg"),
            Self::MoreVert => include_bytes!("../assets/icons/more_vert.svg"),
            Self::Image => include_bytes!("../assets/icons/image.svg"),
            Self::Document => include_bytes!("../assets/icons/description.svg"),
            Self::Other => include_bytes!("../assets/icons/draft.svg"),
            Self::Upload => include_bytes!("../assets/icons/upload.svg"),
            Self::Download => include_bytes!("../assets/icons/download.svg"),
            Self::NewFolder => include_bytes!("../assets/icons/create_new_folder.svg"),
            Self::Rename => include_bytes!("../assets/icons/edit.svg"),
            Self::Move => include_bytes!("../assets/icons/drive_file_move.svg"),
            Self::Delete => include_bytes!("../assets/icons/delete.svg"),
            Self::Restore => include_bytes!("../assets/icons/restore_from_trash.svg"),
            Self::Inventory => include_bytes!("../assets/icons/inventory_2.svg"),
            Self::EmptyBin => include_bytes!("../assets/icons/delete_forever.svg"),
            Self::Refresh => include_bytes!("../assets/icons/refresh.svg"),
            Self::Up => include_bytes!("../assets/icons/arrow_upward.svg"),
            Self::Close => include_bytes!("../assets/icons/close.svg"),
            Self::Info => include_bytes!("../assets/icons/info.svg"),
            Self::Check => include_bytes!("../assets/icons/check.svg"),
            Self::FolderShared => include_bytes!("../assets/icons/folder_shared.svg"),
            Self::Down => include_bytes!("../assets/icons/arrow_downward.svg"),
            Self::Dns => include_bytes!("../assets/icons/dns.svg"),
            Self::Key => include_bytes!("../assets/icons/key.svg"),
            Self::Visibility => include_bytes!("../assets/icons/visibility.svg"),
            Self::VisibilityOff => include_bytes!("../assets/icons/visibility_off.svg"),
            Self::CloudOff => include_bytes!("../assets/icons/cloud_off.svg"),
            Self::ExpandMore => include_bytes!("../assets/icons/expand_more.svg"),
            Self::ExpandLess => include_bytes!("../assets/icons/expand_less.svg"),
            Self::Chevron => include_bytes!("../assets/icons/chevron_right.svg"),
            Self::ChevronLeft => include_bytes!("../assets/icons/chevron_left.svg"),
            Self::Error => include_bytes!("../assets/icons/error.svg"),
            Self::More => include_bytes!("../assets/icons/more_horiz.svg"),
            Self::Sync => include_bytes!("../assets/icons/sync.svg"),
            Self::FolderOpen => include_bytes!("../assets/icons/folder_open.svg"),
            Self::Synced => include_bytes!("../assets/icons/check_circle.svg"),
            Self::SyncProblem => include_bytes!("../assets/icons/sync_problem.svg"),
            Self::SyncDisabled => include_bytes!("../assets/icons/sync_disabled.svg"),
            Self::Web => include_bytes!("../assets/icons/open_in_new.svg"),
            Self::Update => include_bytes!("../assets/icons/update.svg"),
            Self::SignOut => include_bytes!("../assets/icons/logout.svg"),
            Self::Devices => include_bytes!("../assets/icons/devices.svg"),
            Self::Pause => include_bytes!("../assets/icons/pause.svg"),
            Self::Resume => include_bytes!("../assets/icons/play_arrow.svg"),
            Self::Stop => include_bytes!("../assets/icons/stop.svg"),
            Self::ClearAll => include_bytes!("../assets/icons/clear_all.svg"),
            Self::Lock => include_bytes!("../assets/icons/lock.svg"),
            Self::LockOpen => include_bytes!("../assets/icons/lock_open.svg"),
            Self::Public => include_bytes!("../assets/icons/public.svg"),
            Self::Group => include_bytes!("../assets/icons/group.svg"),
            Self::PersonAdd => include_bytes!("../assets/icons/person_add.svg"),
            Self::Settings => include_bytes!("../assets/icons/settings.svg"),
            Self::SwapVert => include_bytes!("../assets/icons/swap_vert.svg"),
            Self::SaveToServer | Self::UploadFolder => {
                include_bytes!("../assets/icons/drive_folder_upload.svg")
            }
            Self::Send => include_bytes!("../assets/icons/send.svg"),
            Self::Person => include_bytes!("../assets/icons/person.svg"),
            Self::Add => include_bytes!("../assets/icons/add.svg"),
            Self::Share => include_bytes!("../assets/icons/share.svg"),
            Self::Link => include_bytes!("../assets/icons/link.svg"),
            Self::LinkOff => include_bytes!("../assets/icons/link_off.svg"),
            Self::PersonRemove => include_bytes!("../assets/icons/person_remove.svg"),
            Self::Copy => include_bytes!("../assets/icons/content_copy.svg"),
            Self::Event => include_bytes!("../assets/icons/event.svg"),
            Self::ZoomIn => include_bytes!("../assets/icons/zoom_in.svg"),
            Self::ZoomOut => include_bytes!("../assets/icons/zoom_out.svg"),
        }
    }

    pub fn view<'a, Message: 'a>(self, size: f32, tint: Tint) -> Element<'a, Message> {
        svg(Handle::from_memory(self.bytes()))
            .width(size)
            .height(size)
            .style(move |theme: &Theme, _status| svg::Style {
                color: Some(tint_color(theme, tint)),
            })
            .into()
    }
}

fn tint_color(theme: &Theme, tint: Tint) -> Color {
    let t = theme::tokens(theme);
    match tint {
        Tint::Text => t.text,
        Tint::Muted => t.muted,
        Tint::Accent => t.accent,
        Tint::AccentFaded => mix(t.surface, t.accent, theme::FADED_ALPHA),
        Tint::OnAccent => t.on_accent,
        Tint::Success => t.success,
        Tint::Danger => t.danger,
        Tint::Disabled => mix(t.surface, t.text, theme::DISABLED_ALPHA),
    }
}

fn mix(from: Color, to: Color, amount: f32) -> Color {
    let channel = |a: f32, b: f32| a + (b - a) * amount;
    Color::from_rgb(
        channel(from.r, to.r),
        channel(from.g, to.g),
        channel(from.b, to.b),
    )
}

pub fn node_icon(node: &Node) -> Icon {
    kind_icon(node.kind, &node.mime)
}

pub fn kind_icon(kind: protocol::NodeKind, mime: &str) -> Icon {
    match client_core::icon::kind_icon(kind, mime) {
        NodeIcon::Folder => Icon::Folder,
        NodeIcon::Image => Icon::Image,
        NodeIcon::Video => Icon::Other,
        NodeIcon::Document => Icon::Document,
        NodeIcon::Other => Icon::Other,
    }
}
