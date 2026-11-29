//! Saving a file whole or not at all. A crash while saving leaves the old file, never part of the
//! new one.

use std::{
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// What the sibling that a file is written to first ends in.
const TEMP_SUFFIX: &str = ".tmp";

/// Writes `contents` to a sibling of `path`, flushes it to disk and renames it over `path`.
///
/// # Errors
///
/// When the sibling cannot be written or renamed. `path` is then left as it was, and the
/// sibling is removed.
pub fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    let temp = temp_path(path);
    let saved = File::create(&temp)
        .and_then(|mut file| {
            file.write_all(contents)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&temp, path));
    if saved.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    saved
}

/// `path` with [`TEMP_SUFFIX`] after its file name, in the same folder so the rename does not
/// cross file systems.
fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(TEMP_SUFFIX);
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("home-space-atomic-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn the_file_is_replaced_and_no_sibling_is_left() {
        let dir = temp_dir("replaced");
        let path = dir.join("prefs.json");
        std::fs::write(&path, "old").expect("old");

        write(&path, b"new").expect("written");

        assert_eq!(std::fs::read_to_string(&path).expect("read"), "new");
        assert!(!temp_path(&path).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_save_leaves_the_file_as_it_was() {
        let dir = temp_dir("failed");
        let path = dir.join("prefs.json");
        std::fs::write(&path, "old").expect("old");
        std::fs::create_dir(temp_path(&path)).expect("a folder in the sibling's place");

        assert!(write(&path, b"new").is_err());

        assert_eq!(std::fs::read_to_string(&path).expect("read"), "old");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_sibling_keeps_the_whole_name() {
        assert_eq!(
            temp_path(Path::new("/a/home-space.desktop")),
            Path::new("/a/home-space.desktop.tmp")
        );
    }
}
