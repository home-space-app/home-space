use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{Paragraph as _, Text};
use iced::widget::text::{LineHeight, Shaping, Wrapping};
use iced::widget::{Responsive, responsive, text};
use iced::{Alignment, Length, Pixels, Size, alignment};

use crate::theme;

const ELLIPSIS: &str = "\u{2026}";

pub fn ellipsized<'a, Message: 'a>(
    content: impl Into<String>,
    size: f32,
    align_x: Alignment,
) -> Responsive<'a, Message> {
    let content = content.into();
    responsive(move |bounds| {
        text(fit(&content, size, bounds.width))
            .size(size)
            .wrapping(Wrapping::None)
            .width(Length::Fill)
            .align_x(align_x)
            .into()
    })
    .height(Length::Shrink)
}

pub fn fit(content: &str, size: f32, max_width: f32) -> String {
    if text_width(content, size) <= max_width {
        return content.to_owned();
    }
    let ends: Vec<usize> = content
        .char_indices()
        .map(|(i, _)| i)
        .skip(1)
        .chain([content.len()])
        .collect();
    let (mut low, mut high) = (0, ends.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        let candidate = format!("{}{ELLIPSIS}", content[..ends[mid - 1]].trim_end());
        if text_width(&candidate, size) <= max_width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    match low {
        0 => ELLIPSIS.to_owned(),
        n => format!("{}{ELLIPSIS}", content[..ends[n - 1]].trim_end()),
    }
}

pub fn text_width(content: &str, size: f32) -> f32 {
    Paragraph::with_text(Text {
        content,
        bounds: Size::INFINITE,
        size: Pixels(size),
        line_height: LineHeight::default(),
        font: theme::FONT,
        align_x: Alignment::Start.into(),
        align_y: alignment::Vertical::Top,
        shaping: Shaping::default(),
        wrapping: Wrapping::None,
    })
    .min_width()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "8b019c14-9952-4f96-8154-35181274837d.jpeg";

    #[test]
    fn keeps_text_that_fits() {
        assert_eq!(fit(NAME, 15.0, f32::INFINITY), NAME);
    }

    #[test]
    fn cuts_long_text_to_the_width() {
        let cut = fit(NAME, 15.0, 120.0);
        assert!(cut.ends_with(ELLIPSIS));
        assert!(NAME.starts_with(cut.trim_end_matches(ELLIPSIS)));
        assert!(text_width(&cut, 15.0) <= 120.0);
    }

    #[test]
    fn leaves_only_the_ellipsis_when_nothing_fits() {
        assert_eq!(fit(NAME, 15.0, 1.0), ELLIPSIS);
    }
}
