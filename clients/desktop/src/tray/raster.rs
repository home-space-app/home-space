//! The icons drawn from their SVGs, at the size a tray asks for.

use resvg::{tiny_skia, usvg};

/// The house alone, drawn in one shade for the monochrome icon.
const HOUSE: &str = include_str!("../../packaging/home-space-menubar.svg");
/// The app's icon, in its colours.
#[cfg(any(test, target_os = "windows"))]
const COLOUR: &str = include_str!("../../packaging/home-space.svg");

/// The house, `size` pixels square, in `colour`, as an RGBA image. Trays draw the pixels as
/// they are, so the shade is picked for the panel by the caller.
pub fn house(colour: [u8; 3], size: u32) -> Option<Vec<u8>> {
    let pixmap = render(HOUSE, size)?;
    // Only the coverage counts, which the alpha keeps.
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| [colour[0], colour[1], colour[2], pixel.alpha()])
        .collect();
    Some(rgba)
}

/// The app's icon, `size` pixels square, as an RGBA image.
#[cfg(any(test, target_os = "windows"))]
pub fn colour(size: u32) -> Option<Vec<u8>> {
    let pixmap = render(COLOUR, size)?;
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let pixel = pixel.demultiply();
            [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
        })
        .collect();
    Some(rgba)
}

fn render(svg: &str, size: u32) -> Option<tiny_skia::Pixmap> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let scale = tiny_skia::Transform::from_scale(
        size as f32 / tree.size().width(),
        size as f32 / tree.size().height(),
    );
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    Some(pixmap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colour_icon_has_the_light_schemes_tile_and_round_corners() {
        let size = 64;
        let rgba = colour(size).expect("rendered");
        let at = |x: u32, y: u32| {
            let start = ((y * size + x) * 4) as usize;
            rgba[start..start + 4].to_vec()
        };
        assert_eq!(at(32, 2), vec![0x25, 0x63, 0xEB, 255]);
        assert_eq!(at(0, 0)[3], 0);
    }
}
