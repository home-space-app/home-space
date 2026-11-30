use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::PathBuf,
    time::Duration,
};

use iced::{
    Subscription,
    futures::{SinkExt, Stream, channel::mpsc},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

pub use client_core::app_link::AppLink;

use crate::session;

const HANDOFF_FILE: &str = "app-link";
const TOKEN_LEN: usize = 16;
const HANDOFF_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_LINE: u64 = 4096;
const TAKEN: &str = "ok";
const SHOW: &str = "show";
const PING: &str = "ping";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handoff {
    Link(AppLink),
    Show,
    Ping,
}

impl Handoff {
    fn line(&self) -> String {
        match self {
            Self::Link(link) => link.to_url(),
            Self::Show => SHOW.to_owned(),
            Self::Ping => PING.to_owned(),
        }
    }

    fn parse(line: &str) -> Option<Self> {
        match line {
            SHOW => Some(Self::Show),
            PING => Some(Self::Ping),
            link => AppLink::parse(link).map(Self::Link),
        }
    }
}

pub fn from_args() -> Option<AppLink> {
    std::env::args()
        .skip(1)
        .find_map(|arg| AppLink::parse(&arg))
}

pub fn hand_over(handoff: &Handoff) -> bool {
    let Some((port, token)) = read_handoff() else {
        return false;
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, HANDOFF_TIMEOUT) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(HANDOFF_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HANDOFF_TIMEOUT));
    if writeln!(stream, "{token} {}", handoff.line()).is_err() {
        return false;
    }
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer).is_ok() && answer.trim() == TAKEN
}

pub fn listen() -> Subscription<Handoff> {
    Subscription::run(listening)
}

fn listening() -> impl Stream<Item = Handoff> {
    iced::stream::channel(8, async move |mut output: mpsc::Sender<Handoff>| {
        let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await else {
            return;
        };
        let Ok(address) = listener.local_addr() else {
            return;
        };
        let mut bytes = [0u8; TOKEN_LEN];
        rand::fill(&mut bytes);
        let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        if write_handoff(address.port(), &token).is_err() {
            return;
        }
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            let read = tokio::time::timeout(HANDOFF_TIMEOUT, take(stream, &token)).await;
            if let Ok(Some(handoff)) = read
                && handoff != Handoff::Ping
                && output.send(handoff).await.is_err()
            {
                return;
            }
        }
    })
}

async fn take(stream: tokio::net::TcpStream, token: &str) -> Option<Handoff> {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    tokio::io::BufReader::new(read.take(MAX_LINE))
        .read_line(&mut line)
        .await
        .ok()?;
    let (sent, handoff) = line.trim().split_once(' ')?;
    if sent != token {
        return None;
    }
    let handoff = Handoff::parse(handoff)?;
    write
        .write_all(format!("{TAKEN}\n").as_bytes())
        .await
        .ok()?;
    Some(handoff)
}

fn handoff_path() -> PathBuf {
    session::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(HANDOFF_FILE)
}

fn read_handoff() -> Option<(u16, String)> {
    let text = std::fs::read_to_string(handoff_path()).ok()?;
    let (port, token) = text.trim().split_once(' ')?;
    Some((port.parse().ok()?, token.to_owned()))
}

fn write_handoff(port: u16, token: &str) -> std::io::Result<()> {
    let path = handoff_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = private_file(&path)?;
    writeln!(file, "{port} {token}")
}

#[cfg(unix)]
fn private_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;

    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn private_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    std::fs::File::create(path)
}

#[cfg(windows)]
pub fn register() {
    use std::process::Command;

    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let key = format!("HKCU\\Software\\Classes\\{}", client_core::app_link::SCHEME);
    let command = format!("\"{}\" \"%1\"", exe.display());
    let entries: [(&str, Option<&str>, &str); 3] = [
        ("", None, "URL:Home Space"),
        ("", Some("URL Protocol"), ""),
        ("\\shell\\open\\command", None, &command),
    ];
    for (sub, name, value) in entries {
        let mut reg = Command::new("reg");
        reg.args(["add", &format!("{key}{sub}"), "/f", "/d", value]);
        match name {
            Some(name) => reg.args(["/v", name]),
            None => reg.arg("/ve"),
        };
        let _ = reg.output();
    }
}

#[cfg(not(windows))]
pub fn register() {}

#[cfg(test)]
mod tests {
    use protocol::NodeId;
    use uuid::Uuid;

    use super::*;

    #[tokio::test]
    async fn a_hand_over_is_taken_only_with_the_token() {
        let link =
            AppLink::folder("https://files.example.com", NodeId(Uuid::from_u128(5))).expect("link");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bound");
        let port = listener.local_addr().expect("address").port();
        let sent = link.to_url();
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connected");
            writeln!(stream, "secret {sent}").expect("sent");
            let mut answer = String::new();
            BufReader::new(stream)
                .read_line(&mut answer)
                .expect("answer");
            answer
        });
        let (stream, _) = listener.accept().await.expect("accepted");
        assert_eq!(
            take(stream, "secret").await,
            Some(Handoff::Link(link.clone()))
        );
        assert_eq!(client.join().expect("joined").trim(), TAKEN);

        let wrong = link.to_url();
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connected");
            writeln!(stream, "guess {wrong}").expect("sent");
        });
        let (stream, _) = listener.accept().await.expect("accepted");
        assert_eq!(take(stream, "secret").await, None);
        client.join().expect("joined");
    }

    #[test]
    fn a_hand_over_reads_back_as_it_was_sent() {
        let link =
            AppLink::folder("https://files.example.com", NodeId(Uuid::from_u128(5))).expect("link");
        for handoff in [Handoff::Link(link), Handoff::Show, Handoff::Ping] {
            assert_eq!(Handoff::parse(&handoff.line()), Some(handoff));
        }
        assert_eq!(Handoff::parse("open sesame"), None);
    }
}
