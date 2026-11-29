//! Desktop notifications, which tell about what happens while the window is closed. On Linux
//! through `org.freedesktop.Notifications` on the session bus; on macOS through the notification
//! centre, which asks the user the first time and only knows a bundled app (`Home Space.app`, not
//! `cargo run`); on Windows as balloons from the tray icon, which Windows shows as notifications.
//! Elsewhere they are dropped.

/// The longest summary shown, in characters; Windows keeps 63 of a balloon's title.
const MAX_SUMMARY: usize = 63;
/// The longest body shown, in characters; Windows keeps 255 of a balloon's text.
const MAX_BODY: usize = 255;
/// Ends a text that was cut.
const ELLIPSIS: char = '\u{2026}';

/// A notification: a headline and a line under it. Their text comes partly from other users
/// (names of people, devices and files), so it is kept to one plain line of a bounded length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    summary: String,
    body: String,
    /// Shown only briefly and not kept in the desktop's list of notifications.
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

    /// The notice, shown only briefly: it tells, and is of no use once read.
    pub fn brief(self) -> Self {
        Self {
            brief: true,
            ..self
        }
    }
}

/// Shows `notice`; one that cannot be shown is dropped.
pub async fn show(notice: Notice) {
    imp::show(&notice).await;
}

/// `text` on one line, without control or bidirectional formatting characters, cut to `limit`
/// characters. A line break or tab becomes a space; a bidirectional override could make
/// `photo\u{202E}gpj.exe` read as `photoexe.jpg`.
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

/// The characters that embed, override or isolate a direction of text, and the marks.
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
