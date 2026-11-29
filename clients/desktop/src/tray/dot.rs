//! The dot on the icon: a badge drawn into its pixels.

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
