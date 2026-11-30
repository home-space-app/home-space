use std::path::{Path, PathBuf};

use super::BACKGROUND_ARG;

const LABEL: &str = "io.github.indomitable.home-space";

pub async fn set(enabled: bool) -> Result<(), String> {
    let path = agent_path().ok_or("no home folder to keep the login item in")?;
    let contents = enabled
        .then(super::installed_exe)
        .transpose()?
        .map(|exe| agent(&exe));
    tokio::task::spawn_blocking(move || super::write_file(&path, contents))
        .await
        .map_err(|err| err.to_string())?
}

fn agent_path() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(
        home.join("Library")
            .join("LaunchAgents")
            .join(format!("{LABEL}.plist")),
    )
}

fn agent(exe: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>{BACKGROUND_ARG}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#,
        escape(&exe.to_string_lossy()),
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_starts_the_app_in_the_background() {
        let agent = agent(Path::new(
            "/Applications/Home Space.app/Contents/MacOS/HomeSpace",
        ));
        assert!(agent.contains(
            "<string>/Applications/Home Space.app/Contents/MacOS/HomeSpace</string>\n        \
             <string>--background</string>"
        ));
        assert!(agent.contains("<key>RunAtLoad</key>\n    <true/>"));
    }

    #[test]
    fn the_path_is_escaped() {
        assert_eq!(
            escape("/Users/me/R&D <old>"),
            "/Users/me/R&amp;D &lt;old&gt;"
        );
    }
}
