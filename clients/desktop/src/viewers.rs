use std::sync::LazyLock;

use client_core::viewers::{ViewerKind, Viewers};

const DECODED_IMAGE_TYPES: &[&str] = &["image/tiff", "image/x-icon", "image/vnd.microsoft.icon"];

static VIEWERS: LazyLock<Viewers> = LazyLock::new(|| {
    Viewers::shared().with_types(ViewerKind::Image, DECODED_IMAGE_TYPES.iter().copied())
});

pub fn viewers() -> &'static Viewers {
    &VIEWERS
}
