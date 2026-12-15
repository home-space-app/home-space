use client_core::{icon::NodeIcon, people::PersonKind};
use leptos::prelude::*;

use protocol::{Node, NodeKind};

const ICON_FOLDER: &str = "folder";
const ICON_IMAGE: &str = "image";
const ICON_VIDEO: &str = "movie";
const ICON_DOCUMENT: &str = "description";
const ICON_OTHER: &str = "draft";

pub fn node_icon(node: &Node) -> &'static str {
    kind_icon(node.kind, &node.mime)
}

pub fn kind_icon(kind: NodeKind, mime: &str) -> &'static str {
    match client_core::icon::kind_icon(kind, mime) {
        NodeIcon::Folder => ICON_FOLDER,
        NodeIcon::Image => ICON_IMAGE,
        NodeIcon::Video => ICON_VIDEO,
        NodeIcon::Document => ICON_DOCUMENT,
        NodeIcon::Other => ICON_OTHER,
    }
}

pub fn person_icon(kind: PersonKind) -> &'static str {
    match kind {
        PersonKind::Group => "group",
        PersonKind::User => "person",
    }
}

#[component]
pub fn Icon(name: &'static str) -> impl IntoView {
    view! {
        <span class="icon" class:icon--folder=name == ICON_FOLDER aria-hidden="true">
            {name}
        </span>
    }
}

pub fn platform_icon(platform: &str) -> &'static str {
    match platform {
        protocol::PLATFORM_WEB => "language",
        protocol::PLATFORM_ANDROID | protocol::PLATFORM_IOS => "smartphone",
        _ => "laptop",
    }
}

pub fn visibility_icon(visibility: protocol::DeviceVisibility) -> &'static str {
    match visibility {
        protocol::DeviceVisibility::Owner => "lock",
        protocol::DeviceVisibility::Hidden => "visibility_off",
        protocol::DeviceVisibility::Everyone => "public",
        protocol::DeviceVisibility::Users => "group",
    }
}
