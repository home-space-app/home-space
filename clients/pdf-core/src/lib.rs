pub mod messages;
#[cfg(feature = "render")]
mod render;
#[cfg(any(test, feature = "sample"))]
mod sample;

#[cfg(feature = "render")]
pub use render::{Document, Rendered};
#[cfg(any(test, feature = "sample"))]
pub use sample::sample_pdf;

use serde::{Deserialize, Serialize};

pub const MAX_SIDE_PIXELS: f32 = 8192.0;
pub const MAX_PAGE_PIXELS: f32 = 24.0 * 1024.0 * 1024.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

impl PageSize {
    pub fn scale_for_width(self, width_pixels: f32) -> f32 {
        self.clamp_scale(width_pixels / self.width.max(1.0))
    }

    pub fn clamp_scale(self, scale: f32) -> f32 {
        let (width, height) = (self.width.max(1.0), self.height.max(1.0));
        let by_side = MAX_SIDE_PIXELS / width.max(height);
        let by_area = (MAX_PAGE_PIXELS / (width * height)).sqrt();
        scale.clamp(f32::EPSILON, by_side.min(by_area))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scale_for_a_width_fills_it() {
        let page = PageSize {
            width: 612.0,
            height: 792.0,
        };
        assert!((page.scale_for_width(1224.0) - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn huge_scales_stay_within_the_limit() {
        let page = PageSize {
            width: 100.0,
            height: 400.0,
        };
        assert!((page.clamp_scale(1000.0) - MAX_SIDE_PIXELS / 400.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_large_page_stays_within_the_pixel_count() {
        let page = PageSize {
            width: 595.0,
            height: 842.0,
        };
        let scale = page.clamp_scale(8.0);
        let pixels = (page.width * scale) * (page.height * scale);
        assert!(pixels <= MAX_PAGE_PIXELS * 1.001, "{pixels}");
        assert!(pixels >= MAX_PAGE_PIXELS * 0.999, "{pixels}");
    }

    #[test]
    fn small_scales_are_kept() {
        let page = PageSize {
            width: 595.0,
            height: 842.0,
        };
        assert!((page.clamp_scale(2.0) - 2.0).abs() < f32::EPSILON);
    }
}
