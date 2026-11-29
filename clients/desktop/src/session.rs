use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use serde::{Deserialize, Serialize};

use api_client::{ApiError, Client};
use protocol::Me;

#[cfg(not(feature = "keyring"))]
use store_file::{forget, load, save};
#[cfg(feature = "keyring")]
use store_keyring::{forget, load, save};

/// A session kept between runs: in the system keyring with the `keyring` feature, otherwise
/// in `session.json` in the [data folder](data_dir).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub server: String,
    pub refresh_token: String,
}

/// The app's data folder in the home folder, outside Windows.
#[cfg(not(windows))]
const DATA_DIR: &str = ".local/share/home-space";
/// The app's data folder in `%LOCALAPPDATA%`, on Windows.
#[cfg(windows)]
const WINDOWS_DATA_DIR: &str = "HomeSpace";
#[cfg(windows)]
const LOCAL_APP_DATA: &str = "LOCALAPPDATA";
/// What an error says when there is no data folder.
pub const NO_DATA_DIR: &str = "no folder to keep the app's data in";

/// Where the app keeps its files between runs: `~/.local/share/home-space`, and on Windows,
/// which has no `HOME`, `%LOCALAPPDATA%\HomeSpace`.
#[cfg(not(windows))]
pub fn data_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(DATA_DIR))
}

/// Where the app keeps its files between runs: `~/.local/share/home-space`, and on Windows,
/// which has no `HOME`, `%LOCALAPPDATA%\HomeSpace`.
#[cfg(windows)]
pub fn data_dir() -> Option<PathBuf> {
    let local = std::env::var_os(LOCAL_APP_DATA).filter(|dir| !dir.is_empty())?;
    Some(PathBuf::from(local).join(WINDOWS_DATA_DIR))
}

/// The result of resuming the saved session at startup.
#[derive(Debug, Clone)]
pub enum Restored {
    SignedIn { client: Client, me: Me },
    Failed { server: String, error: ApiError },
}

/// A client for `server` that keeps its refresh token between runs, so the
/// next start can resume the session; signing out removes it. It signs in as this
/// install's [device](crate::device).
pub fn client(server: &str) -> Client {
    let (sender, receiver) = mpsc::channel::<Option<String>>();
    let server = server.to_owned();
    let base_url = server.clone();
    std::thread::spawn(move || persist(&server, &receiver));
    let client = Client::with_listener(
        base_url,
        Arc::new(move |token: Option<&str>| {
            let _ = sender.send(token.map(str::to_owned));
        }),
    );
    match crate::device::info() {
        Some(device) => client.with_device(device),
        None => client,
    }
}

/// The session saved by an earlier run, if any.
pub async fn load_saved() -> Option<Saved> {
    tokio::task::spawn_blocking(load).await.ok().flatten()
}

/// Forgets the session saved by an earlier run, without telling the server, which may be away.
pub async fn forget_saved() {
    let result = tokio::task::spawn_blocking(forget).await;
    if let Ok(Err(err)) = result {
        eprintln!("could not forget the saved session: {err}");
    }
}

/// Resumes a session saved by an earlier run.
pub async fn resume(saved: Saved) -> Restored {
    let client = client(&saved.server);
    match client.restore(&saved.refresh_token).await {
        Ok(me) => Restored::SignedIn { client, me },
        Err(error) => Restored::Failed {
            server: saved.server,
            error,
        },
    }
}

fn persist(server: &str, tokens: &mpsc::Receiver<Option<String>>) {
    for token in tokens {
        let result = match token {
            Some(refresh_token) => save(&Saved {
                server: server.to_owned(),
                refresh_token,
            }),
            None => forget(),
        };
        if let Err(err) = result {
            eprintln!("could not update the saved session: {err}");
        }
    }
}

#[cfg(feature = "keyring")]
mod store_keyring {
    use keyring::{Entry, Error as KeyringError};

    use super::Saved;

    const SERVICE: &str = "home-space";
    const ACCOUNT: &str = "session";

    pub fn load() -> Option<Saved> {
        let secret = Entry::new(SERVICE, ACCOUNT).ok()?.get_password().ok()?;
        serde_json::from_str(&secret).ok()
    }

    pub fn save(saved: &Saved) -> Result<(), String> {
        let secret = serde_json::to_string(saved).map_err(|err| err.to_string())?;
        Entry::new(SERVICE, ACCOUNT)
            .and_then(|entry| entry.set_password(&secret))
            .map_err(|err| err.to_string())
    }

    pub fn forget() -> Result<(), String> {
        match Entry::new(SERVICE, ACCOUNT).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    }
}

#[cfg(not(feature = "keyring"))]
mod store_file {
    use std::io::{ErrorKind, Write};
    use std::path::PathBuf;

    use super::{NO_DATA_DIR, Saved, data_dir};

    /// `session.json` in the data folder.
    fn path() -> Option<PathBuf> {
        Some(data_dir()?.join("session.json"))
    }

    pub fn load() -> Option<Saved> {
        let json = std::fs::read(path()?).ok()?;
        serde_json::from_slice(&json).ok()
    }

    pub fn save(saved: &Saved) -> Result<(), String> {
        let path = path().ok_or(NO_DATA_DIR)?;
        let json = serde_json::to_vec(saved).map_err(|err| err.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
        }
        // Write a sibling and rename it over, so a crash never leaves half a session behind.
        let tmp = path.with_extension("json.tmp");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&tmp).map_err(|err| err.to_string())?;
        file.write_all(&json).map_err(|err| err.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|err| err.to_string())
    }

    pub fn forget() -> Result<(), String> {
        let Some(path) = path() else { return Ok(()) };
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_session_round_trips_through_json() {
        let saved = Saved {
            server: "http://127.0.0.1:8080".to_owned(),
            refresh_token: "token".to_owned(),
        };

        let json = serde_json::to_string(&saved).expect("serializes");

        assert_eq!(serde_json::from_str::<Saved>(&json).expect("parses"), saved);
    }
}
