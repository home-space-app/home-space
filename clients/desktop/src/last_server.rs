use std::path::{Path, PathBuf};

use crate::{
    atomic_file,
    session::{NO_DATA_DIR, data_dir},
};

const FILE: &str = "last-server";

pub async fn load() -> Option<String> {
    tokio::task::spawn_blocking(|| load_from(&path()?))
        .await
        .ok()
        .flatten()
}

pub fn remember(server: &str) -> Result<(), String> {
    let path = path().ok_or(NO_DATA_DIR)?;
    save_to(server, &path)
}

fn path() -> Option<PathBuf> {
    Some(data_dir()?.join(FILE))
}

fn load_from(path: &Path) -> Option<String> {
    let server = std::fs::read_to_string(path).ok()?.trim().to_owned();
    (!server.is_empty()).then_some(server)
}

fn save_to(server: &str, path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    }
    atomic_file::write(path, server.as_bytes())
        .map_err(|err| format!("could not save {}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "home-space-last-server-{name}-{}",
            std::process::id()
        ));
        dir.join(FILE)
    }

    #[test]
    fn no_server_is_known_before_the_first_sign_in() {
        assert_eq!(load_from(&temp_file("missing")), None);
    }

    #[test]
    fn the_last_server_is_kept() {
        let path = temp_file("kept");

        save_to("https://files.example.com", &path).expect("save");
        save_to("http://nas.local:8080", &path).expect("save");

        assert_eq!(load_from(&path).as_deref(), Some("http://nas.local:8080"));
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[test]
    fn a_blank_file_names_no_server() {
        let path = temp_file("blank");
        save_to(" \n", &path).expect("save");

        assert_eq!(load_from(&path), None);
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }
}
