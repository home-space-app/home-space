const MAX_SUMMARY: usize = 63;
const MAX_BODY: usize = 255;
const ELLIPSIS: char = '\u{2026}';

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    summary: String,
    body: String,
    pub brief: bool,
}

impl Notice {
    pub fn new(summary: impl AsRef<str>, body: impl AsRef<str>) -> Self {
        Self {
            summary: clean(summary.as_ref(), MAX_SUMMARY),
            body: clean(body.as_ref(), MAX_BODY),
            brief: false,
        }
    }

    pub fn summary(&self) -> &str {
        &self.summary
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn brief(self) -> Self {
        Self {
            brief: true,
            ..self
        }
    }
}

pub async fn show(notice: Notice) {
    imp::show(&notice).await;
}

fn clean(text: &str, limit: usize) -> String {
    let mut chars = text
        .chars()
        .filter_map(|c| match c {
            c if c.is_whitespace() && c.is_control() => Some(' '),
            c if c.is_control() || is_bidi_control(c) => None,
            c => Some(c),
        })
        .peekable();
    let mut cleaned: String = chars.by_ref().take(limit).collect();
    if chars.peek().is_some() {
        cleaned.pop();
        cleaned.push(ELLIPSIS);
    }
    cleaned
}

fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_are_dropped_and_breaks_become_spaces() {
        let notice = Notice::new("Ann\u{7}\u{1B}[31m sent", "a.txt\nfrom\tLaptop");
        assert_eq!(notice.summary(), "Ann[31m sent");
        assert_eq!(notice.body(), "a.txt from Laptop");
    }

    #[test]
    fn a_bidirectional_override_is_dropped() {
        let notice = Notice::new("photo\u{202E}gpj.exe", "");
        assert_eq!(notice.summary(), "photogpj.exe");
    }

    #[test]
    fn a_long_text_is_cut_with_an_ellipsis() {
        let notice = Notice::new("é".repeat(MAX_SUMMARY + 10), "b".repeat(MAX_BODY));
        assert_eq!(notice.summary().chars().count(), MAX_SUMMARY);
        assert!(notice.summary().ends_with(ELLIPSIS));
        assert_eq!(notice.body(), "b".repeat(MAX_BODY));
    }
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as imp;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as imp;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as imp;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod unsupported;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
use unsupported as imp;
