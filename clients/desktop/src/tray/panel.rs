//! What the desktop's panel, which shows the tray, is like.

use iced::theme::Mode;

use super::Shade;

/// The desktops whose trays have monochrome icons, as `XDG_CURRENT_DESKTOP` names them.
const MONOCHROME: [&str; 2] = ["KDE", "GNOME"];

pub fn monochrome_desktop() -> bool {
    current_desktops()
        .iter()
        .any(|desktop| MONOCHROME.contains(&desktop.as_str()))
}

/// The shade that stands out on the panel. GNOME's top bar is dark in either colour scheme;
/// a Plasma style can be light or dark whatever the scheme is; other panels follow it.
pub fn shade(mode: Mode) -> Shade {
    let desktops = current_desktops();
    let has = |name: &str| desktops.iter().any(|desktop| desktop == name);
    let plasma = if has("KDE") { plasma_style() } else { None };
    shade_of(has("GNOME"), plasma.as_deref(), mode)
}

fn shade_of(gnome: bool, plasma_style: Option<&str>, mode: Mode) -> Shade {
    match (gnome, plasma_style, mode) {
        (true, _, _) | (false, Some("breeze-dark"), _) => Shade::Light,
        (false, Some("breeze-light"), _) | (false, _, Mode::Light) => Shade::Dark,
        (false, _, Mode::Dark | Mode::None) => Shade::Light,
    }
}

/// The desktops the session runs, from `XDG_CURRENT_DESKTOP` such as `ubuntu:GNOME`.
fn current_desktops() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .map(str::to_owned)
        .collect()
}

/// The Plasma style the panel has, from `~/.config/plasmarc`, when it is not the default.
fn plasma_style() -> Option<String> {
    let home = std::env::var_os("HOME")?;
    let text =
        std::fs::read_to_string(std::path::Path::new(&home).join(".config/plasmarc")).ok()?;
    theme_name(&text).map(str::to_owned)
}

/// The `name` in the `[Theme]` group of a `plasmarc`.
fn theme_name(plasmarc: &str) -> Option<&str> {
    let mut in_theme = false;
    for line in plasmarc.lines().map(str::trim) {
        if line.starts_with('[') {
            in_theme = line == "[Theme]";
        } else if in_theme && let Some(name) = line.strip_prefix("name=") {
            return Some(name.trim());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gnomes_top_bar_is_dark_in_either_scheme() {
        assert_eq!(shade_of(true, None, Mode::Light), Shade::Light);
        assert_eq!(shade_of(true, None, Mode::Dark), Shade::Light);
    }

    #[test]
    fn other_panels_follow_the_scheme() {
        assert_eq!(shade_of(false, None, Mode::Light), Shade::Dark);
        assert_eq!(shade_of(false, None, Mode::Dark), Shade::Light);
        assert_eq!(shade_of(false, Some("default"), Mode::Light), Shade::Dark);
    }

    #[test]
    fn a_plasma_style_of_its_own_shade_wins_over_the_scheme() {
        assert_eq!(
            shade_of(false, Some("breeze-dark"), Mode::Light),
            Shade::Light
        );
        assert_eq!(
            shade_of(false, Some("breeze-light"), Mode::Dark),
            Shade::Dark
        );
    }

    #[test]
    fn the_plasma_style_is_read_from_its_group() {
        let plasmarc = "[Wallpapers]\nname=other\n\n[Theme]\nname=breeze-dark\n";
        assert_eq!(theme_name(plasmarc), Some("breeze-dark"));
        assert_eq!(theme_name("[Wallpapers]\nname=other\n"), None);
    }
}
