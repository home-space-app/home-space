use std::sync::LazyLock;

use client_core::viewers::{ViewerKind, Viewers};

const BROWSER_IMAGE_TYPES: &[&str] = &[
    "image/svg+xml",
    "image/avif",
    "image/x-icon",
    "image/vnd.microsoft.icon",
];

static VIEWERS: LazyLock<Viewers> = LazyLock::new(|| {
    Viewers::shared()
        .with_types(ViewerKind::Image, BROWSER_IMAGE_TYPES.iter().copied())
        .with_video()
});

pub fn viewers() -> &'static Viewers {
    &VIEWERS
}
