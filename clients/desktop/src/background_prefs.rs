//! What the user chose about running in the background on this computer: keeping the app in the
//! tray when its window closes, starting it at login, and notifications while the window is
//! closed. Kept in `background.json` next to the session, never synced.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{atomic_file, session::data_dir, tray};

const FILE: &str = "background.json";

/// What the user chose about running in the background.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundPrefs {
    /// Whether closing the window leaves the app running in the tray, when there is one.
    #[serde(default = "on")]
    pub tray: bool,
    /// Whether the app starts, in the tray, when the user logs in.
    #[serde(default)]
    pub start_at_login: bool,
    /// Whether the app tells about received files and sync problems while its window is closed.
    #[serde(default = "on")]
    pub notifications: bool,
    /// Whether the user was told, once, that the app went on running in the tray.
    #[serde(default)]
    pub told_about_tray: bool,
    /// How the tray icon is drawn; until the user chooses, as the desktop's other icons are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tray_icon: Option<TrayIcon>,
}

/// The tray icon the user chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrayIcon {
    /// The app's icon, in its colours.
    Colour,
    /// The house alone, in a shade for the panel.
    Monochrome,
}

fn on() -> bool {
    true
}

impl Default for BackgroundPrefs {
    fn default() -> Self {
        Self {
            tray: on(),
            start_at_login: false,
            notifications: on(),
            told_about_tray: false,
            tray_icon: None,
        }
    }
}

impl BackgroundPrefs {
    /// The saved choices; the defaults when there are none or they cannot be read.
    pub fn load() -> Self {
        path().map_or_else(Self::default, |path| load_from(&path))
    }

    /// Whether the tray icon is monochrome, as chosen or, until then, as fits the desktop.
    pub fn monochrome_tray(&self) -> bool {
        self.tray_icon
            .map_or_else(tray::monochrome_by_default, |icon| {
                icon == TrayIcon::Monochrome
            })
    }

    /// Saves the choices.
    pub fn save(&self) -> Result<(), String> {
        let path = path().ok_or("no home folder to keep settings in")?;
        save_to(self, &path)
    }
}

fn path() -> Option<PathBuf> {
    Some(data_dir()?.join(FILE))
}

fn load_from(path: &Path) -> BackgroundPrefs {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_to(prefs: &BackgroundPrefs, path: &Path) -> Result<(), String> {
    let text = serde_json::to_string_pretty(prefs).map_err(|err| err.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    }
    atomic_file::write(path, text.as_bytes())
        .map_err(|err| format!("could not save {}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "home-space-background-{name}-{}",
                std::process::id()
            ))
            .join(FILE)
    }

    #[test]
    fn keeps_to_the_tray_and_notifies_until_told_otherwise() {
        let prefs = load_from(&temp_file("missing"));
        assert!(prefs.tray);
        assert!(prefs.notifications);
        assert!(!prefs.start_at_login);
    }

    #[test]
    fn a_choice_left_out_of_the_file_takes_its_default() {
        let prefs: BackgroundPrefs =
            serde_json::from_str(r#"{"start_at_login": true}"#).expect("prefs");
        assert!(prefs.tray);
        assert!(prefs.start_at_login);
    }

    #[test]
    fn the_tray_icon_is_kept_by_name_once_chosen() {
        let prefs: BackgroundPrefs =
            serde_json::from_str(r#"{"tray_icon": "colour"}"#).expect("prefs");
        assert_eq!(prefs.tray_icon, Some(TrayIcon::Colour));
        assert!(!prefs.monochrome_tray());
        let text = serde_json::to_string(&BackgroundPrefs::default()).expect("text");
        assert!(!text.contains("tray_icon"));
    }

    #[test]
    fn the_choices_are_kept() {
        let path = temp_file("kept");
        let prefs = BackgroundPrefs {
            tray: false,
            start_at_login: true,
            notifications: false,
            told_about_tray: true,
            tray_icon: Some(TrayIcon::Monochrome),
        };

        save_to(&prefs, &path).expect("save");

        assert_eq!(load_from(&path), prefs);
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }
}
