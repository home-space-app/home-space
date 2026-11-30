use iced::{
    Background, Border, Color, Font, Shadow, Theme, Vector,
    border::Radius,
    color,
    font::{Family, Stretch, Style, Weight},
    theme::Palette,
    widget::{button, container, progress_bar, text, text_input},
};

const RADIUS_SM: f32 = 6.0;
const RADIUS_MD: f32 = 10.0;
const RADIUS_LG: f32 = 16.0;
const DISC_RADIUS: f32 = 28.0;
const RADIUS_BIG_LOGO: f32 = 14.0;
const RADIUS_KBD: f32 = 4.0;
const RADIUS_LOGO: f32 = 8.0;
const RADIUS_BAR: f32 = 3.0;
const SHADOW_SM: Shadow = Shadow {
    color: Color::TRANSPARENT,
    offset: Vector::new(0.0, 1.0),
    blur_radius: 2.0,
};
const SHADOW_LG: Shadow = Shadow {
    color: Color::TRANSPARENT,
    offset: Vector::new(0.0, 12.0),
    blur_radius: 32.0,
};
pub const TEXT_SIZE: f32 = 14.0;
pub const DISABLED_ALPHA: f32 = 0.4;
pub const FADED_ALPHA: f32 = 0.55;
const CHECKBOX_BORDER: f32 = 1.5;
const ACTIVE_BORDER: f32 = 2.0;
const RADIUS_CHECKBOX: f32 = 4.0;
const RADIUS_INNER: f32 = RADIUS_MD - 1.0;
const BUTTON_DISABLED_ALPHA: f32 = 0.55;
const SOFT_ALPHA: f32 = 0.12;
const CHOSEN_ALPHA: f32 = 0.06;
const RADIO_CHOSEN_BORDER: f32 = 5.0;

#[cfg(target_os = "macos")]
const UI_FONT: &str = "Helvetica Neue";
#[cfg(target_os = "windows")]
const UI_FONT: &str = "Segoe UI";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const UI_FONT: &str = "Noto Sans";

const fn ui_font(weight: Weight) -> Font {
    Font {
        family: Family::Name(UI_FONT),
        weight,
        stretch: Stretch::Normal,
        style: Style::Normal,
    }
}

#[cfg(target_os = "macos")]
const MONO_FONT: &str = "Menlo";
#[cfg(target_os = "windows")]
const MONO_FONT: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const MONO_FONT: &str = "Noto Sans Mono";

pub const MONO: Font = Font {
    family: Family::Name(MONO_FONT),
    ..ui_font(Weight::Normal)
};
pub const FONT: Font = ui_font(Weight::Normal);
pub const MEDIUM: Font = ui_font(Weight::Medium);
pub const SEMIBOLD: Font = ui_font(Weight::Semibold);
pub const BOLD: Font = ui_font(Weight::Bold);

#[derive(Debug, Clone, Copy)]
pub struct Tokens {
    pub bg: Color,
    pub surface: Color,
    pub surface_hover: Color,
    pub sidebar: Color,
    pub text: Color,
    pub muted: Color,
    pub border: Color,
    pub border_strong: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub on_accent: Color,
    pub accent_soft: Color,
    pub danger: Color,
    pub on_danger: Color,
    pub danger_soft: Color,
    pub success: Color,
    pub warning: Color,
    pub backdrop: Color,
    pub shadow: Color,
}

const LIGHT: Tokens = Tokens {
    bg: color!(0xf4f5f7),
    surface: color!(0xffffff),
    surface_hover: color!(0xf2f4f7),
    sidebar: color!(0xeceef2),
    text: color!(0x14171c),
    muted: color!(0x5c6573),
    border: color!(0xe2e5ea),
    border_strong: color!(0xcdd2da),
    accent: color!(0x2563eb),
    accent_hover: color!(0x1d4ed8),
    on_accent: color!(0xffffff),
    accent_soft: color!(0x2563eb, 0.12),
    danger: color!(0xc0362c),
    on_danger: color!(0xffffff),
    danger_soft: color!(0xc0362c, 0.12),
    success: color!(0x15803d),
    warning: color!(0xb45309),
    backdrop: color!(0x080a0e, 0.55),
    shadow: color!(0x101828, 0.08),
};

const DARK: Tokens = Tokens {
    bg: color!(0x0e1014),
    surface: color!(0x171a20),
    surface_hover: color!(0x1e222a),
    sidebar: color!(0x13161b),
    text: color!(0xe7e9ec),
    muted: color!(0x98a1b0),
    border: color!(0x262b34),
    border_strong: color!(0x353b46),
    accent: color!(0x6d9eff),
    accent_hover: color!(0x8ab1ff),
    on_accent: color!(0x0a1220),
    accent_soft: color!(0x6d9eff, 0.12),
    danger: color!(0xff8a80),
    on_danger: color!(0x1a0705),
    danger_soft: color!(0xff8a80, 0.12),
    success: color!(0x5fd39a),
    warning: color!(0xfbbf24),
    backdrop: color!(0x080a0e, 0.55),
    shadow: color!(0x000000, 0.45),
};

pub fn app(dark: bool) -> Theme {
    let t = if dark { DARK } else { LIGHT };
    let name = if dark {
        "Home Space Dark"
    } else {
        "Home Space Light"
    };
    Theme::custom(
        name,
        Palette {
            background: t.surface,
            text: t.text,
            primary: t.accent,
            success: t.success,
            warning: if dark {
                color!(0xfbbf24)
            } else {
                color!(0xb45309)
            },
            danger: t.danger,
        },
    )
}

pub fn tokens(theme: &Theme) -> Tokens {
    if theme.extended_palette().is_dark {
        DARK
    } else {
        LIGHT
    }
}

fn shadow_sm(t: &Tokens) -> Shadow {
    Shadow {
        color: t.shadow,
        ..SHADOW_SM
    }
}

fn shadow_lg(t: &Tokens) -> Shadow {
    Shadow {
        color: t.shadow,
        ..SHADOW_LG
    }
}

fn outline(color: Color, radius: f32) -> Border {
    Border {
        color,
        width: 1.0,
        radius: Radius::from(radius),
    }
}

fn filled(status: button::Status, fill: Color, hover: Color, label: Color) -> button::Style {
    let (background, text_color) = match status {
        button::Status::Active => (fill, label),
        button::Status::Hovered | button::Status::Pressed => (hover, label),
        button::Status::Disabled => (
            fill.scale_alpha(BUTTON_DISABLED_ALPHA),
            label.scale_alpha(BUTTON_DISABLED_ALPHA),
        ),
    };
    button::Style {
        background: Some(Background::Color(background)),
        text_color,
        border: Border::default().rounded(RADIUS_SM),
        ..button::Style::default()
    }
}

pub fn primary(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    filled(status, t.accent, t.accent_hover, t.on_accent)
}

pub fn danger(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    filled(status, t.danger, t.danger, t.on_danger)
}

pub fn secondary(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let hover = t.surface_hover;
    let style = filled(status, t.surface, hover, t.text);
    button::Style {
        border: outline(t.border_strong, RADIUS_SM),
        shadow: shadow_sm(&t),
        ..style
    }
}

pub fn row(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens(theme);
        let background = match (selected, status) {
            (true, _) => Some(t.accent_soft),
            (false, button::Status::Hovered | button::Status::Pressed) => Some(t.surface_hover),
            (false, _) => None,
        };
        button::Style {
            background: background.map(Background::Color),
            text_color: t.text,
            ..button::Style::default()
        }
    }
}

pub fn name_link(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    button::Style {
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => t.accent,
            button::Status::Active | button::Status::Disabled => t.text,
        },
        ..button::Style::default()
    }
}

pub fn header(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.surface_hover.into()),
        text_color: Some(t.muted),
        border: Border::default().rounded(Radius::default().top(RADIUS_INNER)),
        ..container::Style::default()
    }
}

pub fn column_title(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    button::Style {
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => t.text,
            button::Status::Active | button::Status::Disabled => t.muted,
        },
        ..button::Style::default()
    }
}

pub fn tool(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let background = match status {
        button::Status::Hovered | button::Status::Pressed => Some(t.surface_hover),
        button::Status::Active | button::Status::Disabled => None,
    };
    let text_color = match status {
        button::Status::Disabled => t.text.scale_alpha(DISABLED_ALPHA),
        _ => t.text,
    };
    button::Style {
        background: background.map(Background::Color),
        text_color,
        border: Border::default().rounded(RADIUS_SM),
        ..button::Style::default()
    }
}

pub fn danger_tool(theme: &Theme, status: button::Status) -> button::Style {
    let base = tool(theme, status);
    match status {
        button::Status::Disabled => base,
        _ => button::Style {
            text_color: tokens(theme).danger,
            ..base
        },
    }
}

pub fn input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let t = tokens(theme);
    let (background, border) = match status {
        text_input::Status::Active | text_input::Status::Hovered => (t.surface, t.border_strong),
        text_input::Status::Focused { .. } => (t.surface, t.accent),
        text_input::Status::Disabled => (t.surface_hover, t.border),
    };
    text_input::Style {
        background: background.into(),
        border: outline(border, RADIUS_SM),
        icon: t.muted,
        placeholder: t.muted,
        value: t.text,
        selection: t.accent_soft,
    }
}

pub fn progress(theme: &Theme) -> progress_bar::Style {
    let t = tokens(theme);
    progress_bar::Style {
        background: t.surface_hover.into(),
        bar: t.accent.into(),
        border: Border::default().rounded(RADIUS_BAR),
    }
}

pub fn window(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.bg.into()),
        text_color: Some(t.text),
        ..container::Style::default()
    }
}

pub fn backdrop(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).backdrop.into()),
        ..container::Style::default()
    }
}

pub fn panel(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.surface.into()),
        text_color: Some(t.text),
        border: outline(t.border, RADIUS_LG),
        shadow: shadow_lg(&t),
        ..container::Style::default()
    }
}

pub fn menu(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.surface.into()),
        text_color: Some(t.text),
        border: outline(t.border, RADIUS_MD),
        shadow: shadow_lg(&t),
        ..container::Style::default()
    }
}

pub fn divider(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).border.into()),
        ..container::Style::default()
    }
}

pub fn error(theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(tokens(theme).danger),
        ..container::Style::default()
    }
}

pub fn badge(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).surface.into()),
        border: Border::default().rounded(f32::MAX),
        ..container::Style::default()
    }
}

pub fn muted(theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(tokens(theme).muted),
        ..container::Style::default()
    }
}

pub fn muted_text(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(tokens(theme).muted),
    }
}

pub fn strong_text(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(tokens(theme).text),
    }
}

pub fn success_text(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(tokens(theme).success),
    }
}

pub fn danger_text(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(tokens(theme).danger),
    }
}

pub fn disabled(theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(tokens(theme).text.scale_alpha(DISABLED_ALPHA)),
        ..container::Style::default()
    }
}

pub fn sidebar(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).sidebar.into()),
        ..container::Style::default()
    }
}

pub fn nav(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens(theme);
        if active {
            button::Style {
                background: Some(t.accent_soft.into()),
                text_color: t.accent,
                border: Border::default().rounded(RADIUS_SM),
                ..button::Style::default()
            }
        } else {
            tool(theme, status)
        }
    }
}

pub fn status_card(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens(theme);
        let background = match status {
            button::Status::Hovered | button::Status::Pressed => t.surface_hover,
            button::Status::Active | button::Status::Disabled => t.surface,
        };
        let (color, width) = if active {
            (t.accent, ACTIVE_BORDER)
        } else {
            (t.border, 1.0)
        };
        button::Style {
            background: Some(background.into()),
            text_color: t.text,
            border: Border {
                color,
                width,
                radius: Radius::from(RADIUS_MD),
            },
            ..button::Style::default()
        }
    }
}

pub fn crumb(theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        text_color: tokens(theme).muted,
        ..tool(theme, status)
    }
}

pub fn crumb_separator(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(tokens(theme).border_strong),
    }
}

pub fn card(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.surface.into()),
        text_color: Some(t.text),
        border: outline(t.border, RADIUS_MD),
        shadow: shadow_sm(&t),
        ..container::Style::default()
    }
}

pub fn selection_bar(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).accent_soft.into()),
        border: Border::default().rounded(RADIUS_SM),
        ..container::Style::default()
    }
}

pub fn accent_text(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(tokens(theme).accent),
    }
}

pub fn kbd(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        text_color: Some(t.muted),
        border: outline(t.border_strong, RADIUS_KBD),
        ..container::Style::default()
    }
}

pub fn danger_count(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.danger_soft.into()),
        text_color: Some(t.danger),
        border: Border::default().rounded(f32::MAX),
        ..container::Style::default()
    }
}

pub fn logo(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).accent.into()),
        border: Border::default().rounded(RADIUS_LOGO),
        ..container::Style::default()
    }
}

pub fn big_logo(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).accent.into()),
        border: Border::default().rounded(RADIUS_BIG_LOGO),
        ..container::Style::default()
    }
}

pub fn avatar(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.accent_soft.into()),
        text_color: Some(t.accent),
        border: Border::default().rounded(f32::MAX),
        ..container::Style::default()
    }
}

pub fn checkbox(filled: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens(theme);
        let (background, border) = if filled {
            (t.accent, t.accent)
        } else {
            (t.surface, t.border_strong)
        };
        container::Style {
            background: Some(background.into()),
            border: Border {
                color: border,
                width: CHECKBOX_BORDER,
                radius: Radius::from(RADIUS_CHECKBOX),
            },
            ..container::Style::default()
        }
    }
}

pub fn checkbox_dash(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).on_accent.into()),
        border: Border::default().rounded(1.0),
        ..container::Style::default()
    }
}

pub fn chip(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.surface.into()),
        text_color: Some(t.muted),
        border: outline(t.border, f32::MAX),
        ..container::Style::default()
    }
}

pub fn first_section(theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(tokens(theme).text),
        ..header(theme)
    }
}

pub fn section(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.surface_hover.into()),
        ..container::Style::default()
    }
}

pub fn alert_error(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.danger_soft.into()),
        text_color: Some(t.danger),
        border: Border::default().rounded(RADIUS_SM),
        ..container::Style::default()
    }
}

pub fn alert_info(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.accent_soft.into()),
        text_color: Some(t.text),
        border: Border::default().rounded(RADIUS_SM),
        ..container::Style::default()
    }
}

pub fn field(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    container::Style {
        background: Some(t.surface.into()),
        text_color: Some(t.text),
        border: outline(t.border_strong, RADIUS_SM),
        ..container::Style::default()
    }
}

pub fn combo(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let border = match status {
        button::Status::Hovered | button::Status::Pressed => t.accent,
        button::Status::Active | button::Status::Disabled => t.border_strong,
    };
    button::Style {
        background: Some(t.surface.into()),
        text_color: t.muted,
        border: outline(border, RADIUS_SM),
        ..button::Style::default()
    }
}

pub fn danger_disc(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).danger_soft.into()),
        border: Border::default().rounded(DISC_RADIUS),
        ..container::Style::default()
    }
}

pub fn drop_zone(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).accent_soft.into()),
        border: Border::default().rounded(RADIUS_MD),
        ..container::Style::default()
    }
}

pub fn pill(on: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens(theme);
        let (background, color) = if on {
            (t.accent_soft, t.accent)
        } else {
            (t.surface_hover, t.muted)
        };
        container::Style {
            background: Some(background.into()),
            text_color: Some(color),
            border: Border::default().rounded(f32::MAX),
            ..container::Style::default()
        }
    }
}

pub fn plain(_theme: &Theme) -> container::Style {
    container::Style::default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Accent,
    Muted,
    Success,
    Danger,
}

pub fn tone_pill(tone: Tone) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens(theme);
        let (background, color) = match tone {
            Tone::Accent => (t.accent_soft, t.accent),
            Tone::Muted => (t.surface_hover, t.muted),
            Tone::Success => (t.success.scale_alpha(SOFT_ALPHA), t.success),
            Tone::Danger => (t.danger_soft, t.danger),
        };
        container::Style {
            background: Some(background.into()),
            text_color: Some(color),
            border: Border::default().rounded(f32::MAX),
            ..container::Style::default()
        }
    }
}

pub fn radio(selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens(theme);
        let (color, width) = if selected {
            (t.accent, RADIO_CHOSEN_BORDER)
        } else {
            (t.border_strong, CHECKBOX_BORDER)
        };
        container::Style {
            background: Some(t.surface.into()),
            border: Border {
                color,
                width,
                radius: Radius::from(f32::MAX),
            },
            ..container::Style::default()
        }
    }
}

pub fn choice(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens(theme);
        let background = match (selected, status) {
            (true, _) => Some(t.accent.scale_alpha(CHOSEN_ALPHA)),
            (false, button::Status::Hovered | button::Status::Pressed) => Some(t.surface_hover),
            (false, _) => None,
        };
        button::Style {
            background: background.map(Background::Color),
            text_color: t.text,
            ..button::Style::default()
        }
    }
}

pub fn accent(theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(tokens(theme).accent),
        ..container::Style::default()
    }
}

pub fn filter_chip(chosen: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens(theme);
        let (background, text_color, border) = match (chosen, status) {
            (true, _) => (Some(t.accent_soft), t.accent, Color::TRANSPARENT),
            (false, button::Status::Hovered | button::Status::Pressed) => {
                (Some(t.surface_hover), t.text, t.border_strong)
            }
            (false, _) => (Some(t.surface), t.text, t.border_strong),
        };
        button::Style {
            background: background.map(Background::Color),
            text_color,
            border: outline(border, f32::MAX),
            ..button::Style::default()
        }
    }
}

pub fn switch(on: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, _status| {
        let t = tokens(theme);
        button::Style {
            background: Some(Background::Color(if on {
                t.accent
            } else {
                t.border_strong
            })),
            border: Border::default().rounded(f32::MAX),
            ..button::Style::default()
        }
    }
}

pub fn switch_thumb(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Color::WHITE.into()),
        border: Border::default().rounded(f32::MAX),
        ..container::Style::default()
    }
}

fn version_color(t: &Tokens, tone: client_core::versions::Tone) -> Color {
    match tone {
        client_core::versions::Tone::Same => t.success,
        client_core::versions::Tone::Warning => t.warning,
        client_core::versions::Tone::Error => t.danger,
    }
}

pub fn version_chip(
    tone: client_core::versions::Tone,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens(theme);
        let color = version_color(&t, tone);
        let alpha = match status {
            button::Status::Hovered | button::Status::Pressed => SOFT_ALPHA * 2.0,
            _ => SOFT_ALPHA,
        };
        button::Style {
            background: Some(color.scale_alpha(alpha).into()),
            text_color: color,
            border: outline(color.scale_alpha(0.35), f32::MAX),
            ..button::Style::default()
        }
    }
}

pub fn version_dot(tone: client_core::versions::Tone) -> impl Fn(&Theme) -> container::Style {
    move |theme| container::Style {
        background: Some(version_color(&tokens(theme), tone).into()),
        border: Border::default().rounded(f32::MAX),
        ..container::Style::default()
    }
}

pub fn version_text(tone: client_core::versions::Tone) -> impl Fn(&Theme) -> text::Style {
    move |theme| text::Style {
        color: Some(version_color(&tokens(theme), tone)),
    }
}
