use std::collections::HashMap;

use zbus::{Connection, zvariant::Value};

use super::Notice;
use crate::APP_TITLE;

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// The capability of a server that reads the body as markup.
const BODY_MARKUP: &str = "body-markup";
/// The server's default time on screen.
const DEFAULT_TIMEOUT: i32 = -1;
/// The time on screen of a brief notice, in milliseconds. GNOME keeps its own, but drops a
/// transient notice from its list.
const BRIEF_TIMEOUT: i32 = 3_000;

pub async fn show(notice: &Notice) {
    let _ = notify(notice).await;
}

async fn notify(notice: &Notice) -> zbus::Result<()> {
    let connection = Connection::session().await?;
    let app_id = crate::app_id();
    // The desktop entry lets the desktop group the notifications under the app.
    let mut hints = HashMap::from([("desktop-entry", Value::from(app_id.as_str()))]);
    let timeout = if notice.brief {
        hints.insert("transient", Value::from(true));
        BRIEF_TIMEOUT
    } else {
        DEFAULT_TIMEOUT
    };
    let capabilities: Vec<String> = connection
        .call_method(Some(SERVICE), PATH, Some(SERVICE), "GetCapabilities", &())
        .await?
        .body()
        .deserialize()?;
    let body = if capabilities
        .iter()
        .any(|capability| capability == BODY_MARKUP)
    {
        escape_markup(notice.body())
    } else {
        notice.body().to_owned()
    };
    let actions: Vec<&str> = Vec::new();
    connection
        .call_method(
            Some(SERVICE),
            PATH,
            Some(SERVICE),
            "Notify",
            &(
                APP_TITLE,
                0u32,
                app_id.as_str(),
                notice.summary(),
                body.as_str(),
                actions,
                hints,
                timeout,
            ),
        )
        .await?;
    Ok(())
}

/// `text` for a body read as markup, where a file named `<b>x</b>` would show in bold.
fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_in_the_body_shows_as_text() {
        assert_eq!(escape_markup("<b>R&D</b>"), "&lt;b&gt;R&amp;D&lt;/b&gt;");
    }
}
