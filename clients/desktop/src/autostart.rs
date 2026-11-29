//! Starting the app at login, in the tray (`--background`). Linux only for now: an XDG autostart
//! entry, or inside Flatpak the Background portal, which writes that entry for the sandbox.

/// Whether this system can start the app at login.
pub const SUPPORTED: bool = cfg!(target_os = "linux");

/// The argument that starts the app with no window, in the tray.
pub const BACKGROUND_ARG: &str = "--background";

/// Starts the app at login, or stops doing so with `false`.
pub async fn set(enabled: bool) -> Result<(), String> {
    imp::set(enabled).await
}

#[cfg(target_os = "linux")]
mod imp {
    use std::{
        collections::HashMap,
        io::ErrorKind,
        path::{Path, PathBuf},
    };

    use iced::futures::StreamExt;
    use zbus::{
        Connection, Proxy,
        zvariant::{OwnedValue, Value},
    };

    use super::BACKGROUND_ARG;
    use crate::APP_TITLE;

    const ENTRY: &str = "home-space.desktop";
    /// The command of the Flatpak, as its manifest installs it.
    const FLATPAK_COMMAND: &str = "home-space";
    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    const REQUEST_PATH: &str = "/org/freedesktop/portal/desktop/request";
    const REASON: &str = "Home Space keeps your files in sync in the background.";
    const REFUSED: &str = "The system did not allow Home Space to start at login.";

    pub async fn set(enabled: bool) -> Result<(), String> {
        if crate::in_flatpak() {
            request_background(enabled).await
        } else {
            let path = entry_path().ok_or("no home folder to keep the autostart entry in")?;
            let exe = std::env::current_exe().map_err(|err| err.to_string())?;
            tokio::task::spawn_blocking(move || write_entry(&path, enabled.then_some(&*exe)))
                .await
                .map_err(|err| err.to_string())?
        }
    }

    /// `$XDG_CONFIG_HOME/autostart/home-space.desktop`.
    fn entry_path() -> Option<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
        Some(config.join("autostart").join(ENTRY))
    }

    /// Writes the entry starting `exe` at `path`, or removes it with `None`.
    fn write_entry(path: &Path, exe: Option<&Path>) -> Result<(), String> {
        let Some(exe) = exe else {
            return match std::fs::remove_file(path) {
                Err(err) if err.kind() != ErrorKind::NotFound => {
                    Err(format!("could not remove {}: {err}", path.display()))
                }
                _ => Ok(()),
            };
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
        }
        std::fs::write(path, entry(exe))
            .map_err(|err| format!("could not save {}: {err}", path.display()))
    }

    fn entry(exe: &Path) -> String {
        format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name={APP_TITLE}\n\
             Comment=Keeps your Home Space files in sync\n\
             Exec={} {BACKGROUND_ARG}\n\
             Icon={}\n\
             Terminal=false\n\
             X-GNOME-Autostart-enabled=true\n",
            quote_exec(&exe.to_string_lossy()),
            crate::APP_ID,
        )
    }

    /// `arg` quoted for the Exec key of a desktop entry. Inside the quotes, the
    /// reserved characters take a backslash, which the string escaping of the file doubles, so
    /// a backslash itself takes four; a `%` is doubled, or it would be a field code.
    fn quote_exec(arg: &str) -> String {
        let mut quoted = String::from('"');
        for c in arg.chars() {
            match c {
                '"' | '`' | '$' => {
                    quoted.push_str("\\\\");
                    quoted.push(c);
                }
                '\\' => quoted.push_str("\\\\\\\\"),
                '%' => quoted.push_str("%%"),
                c => quoted.push(c),
            }
        }
        quoted.push('"');
        quoted
    }

    /// Asks the Background portal to start the Flatpak at login, or not to, and waits for its
    /// answer.
    async fn request_background(enabled: bool) -> Result<(), String> {
        let text = |err: zbus::Error| err.to_string();
        let connection = Connection::session().await.map_err(text)?;
        let sender = connection
            .unique_name()
            .ok_or("not connected to the session bus")?
            .trim_start_matches(':')
            .replace('.', "_");
        let token = format!("home_space_{}", rand::random::<u32>());
        // Listens on the request before making it, or its answer could come first.
        let request = Proxy::new(
            &connection,
            PORTAL,
            format!("{REQUEST_PATH}/{sender}/{token}"),
            "org.freedesktop.portal.Request",
        )
        .await
        .map_err(text)?;
        let mut answers = request.receive_signal("Response").await.map_err(text)?;
        let options = HashMap::from([
            ("handle_token", Value::from(token.as_str())),
            ("reason", Value::from(REASON)),
            ("autostart", Value::from(enabled)),
            (
                "commandline",
                Value::from(vec![FLATPAK_COMMAND, BACKGROUND_ARG]),
            ),
            ("dbus-activatable", Value::from(false)),
        ]);
        connection
            .call_method(
                Some(PORTAL),
                PORTAL_PATH,
                Some("org.freedesktop.portal.Background"),
                "RequestBackground",
                &("", options),
            )
            .await
            .map_err(text)?;
        let answer = answers.next().await.ok_or(REFUSED)?;
        let (code, results): (u32, HashMap<String, OwnedValue>) =
            answer.body().deserialize().map_err(text)?;
        let autostart = results
            .get("autostart")
            .and_then(|value| bool::try_from(value).ok())
            .unwrap_or(false);
        if code == 0 && autostart == enabled {
            Ok(())
        } else {
            Err(REFUSED.to_owned())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_exec_line_quotes_the_path() {
            assert_eq!(quote_exec("/usr/bin/HomeSpace"), "\"/usr/bin/HomeSpace\"");
            assert_eq!(
                quote_exec(r#"/home/me/my "apps"/100%/$x\y"#),
                r#""/home/me/my \\"apps\\"/100%%/\\$x\\\\y""#
            );
        }

        #[test]
        fn the_entry_starts_in_the_tray() {
            let entry = entry(Path::new("/opt/Home Space/HomeSpace"));
            assert!(entry.contains("Exec=\"/opt/Home Space/HomeSpace\" --background\n"));
        }

        #[test]
        fn the_entry_is_written_and_removed() {
            let path = std::env::temp_dir()
                .join(format!("home-space-autostart-{}", std::process::id()))
                .join(ENTRY);
            write_entry(&path, Some(Path::new("/usr/bin/HomeSpace"))).expect("written");
            assert!(path.exists());
            write_entry(&path, None).expect("removed");
            assert!(!path.exists());
            write_entry(&path, None).expect("nothing to remove");
            let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub async fn set(_enabled: bool) -> Result<(), String> {
        Err("Starting at login is not available on this system yet.".to_owned())
    }
}
