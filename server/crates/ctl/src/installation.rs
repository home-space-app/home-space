use std::{
    ffi::OsString,
    io::IsTerminal,
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const CONFIG_VAR: &str = "HOMESPACE_CTL_CONFIG";
const CONFIG_DIR: &str = "home-space";
const CONFIG_FILE: &str = "installation.toml";
const APP_SERVICE: &str = "app";
const CTL_IN_IMAGE: &str = "homespace-ctl";
/// The drop directory next to compose.yaml where the host's disk collector writes its report.
pub const HEALTH_DIR: &str = "health";
/// Where the app container sees [`HEALTH_DIR`], read-only.
pub const HEALTH_MOUNT: &str = "/run/homespace/health";
/// World-readable: the app container reads the report as a uid of its own.
pub const HEALTH_DIR_MODE: u32 = 0o755;

/// The app service's volume entry for the disk health drop directory.
pub fn health_volume() -> String {
    format!("./{HEALTH_DIR}:{HEALTH_MOUNT}:ro,z")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Docker,
    Podman,
}

impl Engine {
    pub fn program(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installation {
    pub dir: PathBuf,
    pub engine: Engine,
}

pub fn config_path() -> Result<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(path) = set(CONFIG_VAR) {
        return Ok(PathBuf::from(path));
    }
    let config = set("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| set("HOME").map(|home| PathBuf::from(home).join(".config")))
        .with_context(|| format!("neither HOME nor {CONFIG_VAR} is set"))?;
    Ok(config.join(CONFIG_DIR).join(CONFIG_FILE))
}

impl Installation {
    pub fn load(path: &Path) -> Result<Option<Self>> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text)
                .with_context(|| format!("reading {}", path.display()))
                .map(Some),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn health_dir(&self) -> PathBuf {
        self.dir.join(HEALTH_DIR)
    }

    pub fn to_toml(&self) -> Result<String> {
        let body = toml::to_string(self).context("writing the installation record")?;
        Ok(format!(
            "# Written by `homespace-ctl install`: where homespace-ctl finds this server.\n{body}"
        ))
    }

    pub fn compose<I, S>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let mut command = Command::new(self.engine.program());
        command
            .arg("compose")
            .args(args.into_iter().map(Into::into))
            .current_dir(&self.dir);
        command
    }

    pub fn exec_ctl<I, S>(&self, args: I, tty: bool) -> Command
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let mut compose_args: Vec<OsString> = vec!["exec".into()];
        if !tty {
            compose_args.push("-T".into());
        }
        compose_args.push(APP_SERVICE.into());
        compose_args.push(CTL_IN_IMAGE.into());
        compose_args.extend(args.into_iter().map(Into::into));
        self.compose(compose_args)
    }

    pub fn forward_command_line(&self) -> Result<ExitStatus> {
        let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
        self.exec_ctl(std::env::args_os().skip(1), tty)
            .status()
            .with_context(|| {
                format!(
                    "running {} compose in {}",
                    self.engine.program(),
                    self.dir.display()
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_survives_a_round_trip() {
        let installation = Installation {
            dir: PathBuf::from("/opt/homespace"),
            engine: Engine::Podman,
        };
        let text = installation.to_toml().expect("toml");
        assert!(text.contains("engine = \"podman\""), "{text}");
        let parsed: Installation = toml::from_str(&text).expect("parse");
        assert_eq!(parsed, installation);
    }

    #[test]
    fn exec_without_a_tty_passes_minus_t() {
        let installation = Installation {
            dir: PathBuf::from("/opt/homespace"),
            engine: Engine::Docker,
        };
        let command = installation.exec_ctl(["user", "list"], false);
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(command.get_program(), "docker");
        assert_eq!(
            args,
            [
                "compose",
                "exec",
                "-T",
                "app",
                "homespace-ctl",
                "user",
                "list"
            ]
        );
        assert_eq!(command.get_current_dir(), Some(Path::new("/opt/homespace")));
    }
}
