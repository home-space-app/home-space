//! Starting the app at login, in the tray (`--background`). On Linux an XDG autostart entry, or
//! inside Flatpak the Background portal, which writes that entry for the sandbox. On macOS a
//! launch agent of the user's, which System Settings lists under Login Items.

#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::atomic_file;

/// Whether this system can start the app at login.
pub const SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos"));

/// The argument that starts the app with no window, in the tray.
pub const BACKGROUND_ARG: &str = "--background";

/// Starts the app at login, or stops doing so with `false`.
pub async fn set(enabled: bool) -> Result<(), String> {
    imp::set(enabled).await
}

/// The file that marks a folder as a cache, which cargo writes into its target folder.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const CACHE_DIR_TAG: &str = "CACHEDIR.TAG";

/// The running executable, to start at login. A build in a cargo target folder (`cargo run`) is
/// refused: it would be started at every login from there until the folder is cleaned.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn installed_exe() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|err| err.to_string())?;
    match build_dir(&exe) {
        Some(dir) => Err(format!(
            "Only an installed Home Space can start at login; this one runs from the build folder {}.",
            dir.display()
        )),
        None => Ok(exe),
    }
}

/// The cache folder, such as cargo's target folder, that `exe` is in.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn build_dir(exe: &Path) -> Option<&Path> {
    exe.ancestors()
        .skip(1)
        .find(|dir| dir.join(CACHE_DIR_TAG).is_file())
}

/// Writes `contents` to the file at `path`, or removes the file with `None`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn write_file(path: &Path, contents: Option<String>) -> Result<(), String> {
    let Some(contents) = contents else {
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
    atomic_file::write(path, contents.as_bytes())
        .map_err(|err| format!("could not save {}: {err}", path.display()))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_written_and_removed() {
        let path = std::env::temp_dir()
            .join(format!("home-space-autostart-{}", std::process::id()))
            .join("entry");
        write_file(&path, Some("start".to_owned())).expect("written");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "start");
        write_file(&path, None).expect("removed");
        assert!(!path.exists());
        write_file(&path, None).expect("nothing to remove");
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[test]
    fn an_exe_in_a_cargo_target_folder_is_a_build() {
        let target = std::env::temp_dir()
            .join(format!("home-space-build-{}", std::process::id()))
            .join("target");
        std::fs::create_dir_all(target.join("debug")).expect("dir");
        std::fs::write(
            target.join(CACHE_DIR_TAG),
            "Signature: 8a477f597d28d172789f06886806bc55",
        )
        .expect("tag");
        let exe = target.join("debug").join("HomeSpace");

        assert_eq!(build_dir(&exe), Some(target.as_path()));
        let _ = std::fs::remove_dir_all(target.parent().expect("dir"));
    }

    #[test]
    fn an_installed_exe_is_not_a_build() {
        let dir = std::env::temp_dir().join(format!("home-space-installed-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).expect("dir");

        assert_eq!(build_dir(&dir.join("bin").join("HomeSpace")), None);
        let _ = std::fs::remove_dir_all(dir);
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

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod unsupported;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use unsupported as imp;
