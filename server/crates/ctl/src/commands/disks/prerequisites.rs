use std::{io::ErrorKind, process::Command};

use anyhow::{Context, Result};

const SMARTCTL: &str = "smartctl";
/// The first smartctl that prints JSON.
const MINIMUM_VERSION: (u32, u32) = (7, 0);
pub const INSTALL_HINT: &str = "Install smartmontools 7.0 or newer:
  Debian, Ubuntu, Raspberry Pi OS:  sudo apt install smartmontools
  Fedora, RHEL:                     sudo dnf install smartmontools
  Arch:                             sudo pacman -S smartmontools";

#[derive(Debug, PartialEq, Eq)]
pub enum Smartctl {
    Ready { version: String },
    Missing,
    Unusable { reason: String },
}

pub fn smartctl() -> Result<Smartctl> {
    let out = match Command::new(SMARTCTL).arg("--version").output() {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Smartctl::Missing),
        result => result.context("running smartctl --version")?,
    };
    anyhow::ensure!(
        out.status.success(),
        "smartctl --version failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(from_version_text(&String::from_utf8_lossy(&out.stdout)))
}

/// Reads the first line of `smartctl --version`: "smartctl 7.3 2022-02-28 r5338 [...]".
pub fn from_version_text(text: &str) -> Smartctl {
    let first_line = text.lines().next().unwrap_or_default();
    let Some((version, numbers)) = version_of(first_line) else {
        return Smartctl::Unusable {
            reason: format!("smartctl printed an unknown version: {first_line}"),
        };
    };
    if numbers < MINIMUM_VERSION {
        let (major, minor) = MINIMUM_VERSION;
        return Smartctl::Unusable {
            reason: format!(
                "smartctl {version} is too old: {major}.{minor} is the first that prints JSON"
            ),
        };
    }
    Smartctl::Ready {
        version: version.to_owned(),
    }
}

fn version_of(line: &str) -> Option<(&str, (u32, u32))> {
    let version = line.split_whitespace().nth(1)?;
    let (major, minor) = version.split_once('.')?;
    Some((version, (major.parse().ok()?, minor.parse().ok()?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_json_capable_smartctl_is_ready() {
        assert_eq!(
            from_version_text(
                "smartctl 7.5 2025-04-30 r5714 [x86_64-linux] (local build)\nCopyright"
            ),
            Smartctl::Ready {
                version: "7.5".to_owned()
            }
        );
    }

    #[test]
    fn a_smartctl_without_json_is_too_old() {
        let Smartctl::Unusable { reason } = from_version_text("smartctl 6.6 2017-11-05 r4594")
        else {
            panic!("6.6 is usable");
        };
        assert!(reason.contains("too old"), "{reason}");
    }

    #[test]
    fn an_unreadable_version_is_unusable() {
        assert!(matches!(
            from_version_text("something else"),
            Smartctl::Unusable { .. }
        ));
    }
}
