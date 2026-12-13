//! Where an installation keeps its files and its database, so the collector can name their
//! disks.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result};

use crate::{
    cli::RoleDirs,
    install::{
        COMPOSE_FILE, ENV_FILE,
        render::{FILES_VOLUME, POSTGRES_VOLUME, SQLITE_VOLUME},
        system,
    },
    installation::{Engine, Installation},
};

const DATA_DIR_VAR: &str = "HOMESPACE_DATA_DIR";
const DB_DIR_VAR: &str = "HOMESPACE_DB_DIR";
const PROJECT_KEY: &str = "name:";
const MOUNTPOINT_FORMAT: &str = "{{.Mountpoint}}";

/// The host directories from the installation's .env, else the mount points of its volumes.
pub fn role_dirs(installation: &Installation) -> Result<RoleDirs> {
    let from_env = env_role_dirs(&installation.dir.join(ENV_FILE))?;
    if from_env.data_dir.is_some() || from_env.db_dir.is_some() {
        return Ok(from_env);
    }
    volume_role_dirs(installation)
}

fn env_role_dirs(path: &Path) -> Result<RoleDirs> {
    let read = || format!("reading {}", path.display());
    let vars = dotenvy::from_path_iter(path)
        .with_context(read)?
        .collect::<Result<Vec<_>, _>>()
        .with_context(read)?;
    Ok(role_dirs_from_env(vars))
}

pub fn role_dirs_from_env(vars: impl IntoIterator<Item = (String, String)>) -> RoleDirs {
    vars.into_iter()
        .fold(RoleDirs::default(), |dirs, (key, value)| {
            match key.as_str() {
                DATA_DIR_VAR => RoleDirs {
                    data_dir: Some(value.into()),
                    ..dirs
                },
                DB_DIR_VAR => RoleDirs {
                    db_dir: Some(value.into()),
                    ..dirs
                },
                _ => dirs,
            }
        })
}

fn volume_role_dirs(installation: &Installation) -> Result<RoleDirs> {
    let path = installation.dir.join(COMPOSE_FILE);
    let compose =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let project = compose_project(&compose)
        .with_context(|| format!("{} names no project", path.display()))?;
    let mountpoint = |volume: &str| volume_mountpoint(installation.engine, project, volume);
    Ok(RoleDirs {
        data_dir: mountpoint(FILES_VOLUME),
        db_dir: [POSTGRES_VOLUME, SQLITE_VOLUME]
            .into_iter()
            .find_map(mountpoint),
    })
}

/// The compose project, which prefixes the names of its volumes.
pub fn compose_project(compose: &str) -> Option<&str> {
    compose
        .lines()
        .find_map(|line| line.strip_prefix(PROJECT_KEY))
        .map(str::trim)
        .filter(|project| !project.is_empty())
}

/// None when the volume does not exist: an installation has one of the database volumes only.
fn volume_mountpoint(engine: Engine, project: &str, volume: &str) -> Option<PathBuf> {
    let volume = format!("{project}_{volume}");
    system::output(Command::new(engine.program()).args([
        "volume",
        "inspect",
        &volume,
        "--format",
        MOUNTPOINT_FORMAT,
    ]))
    .ok()
    .filter(|mountpoint| !mountpoint.is_empty())
    .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(key: &str, value: &str) -> (String, String) {
        (key.to_owned(), value.to_owned())
    }

    #[test]
    fn host_directories_come_from_the_env_file() {
        let dirs = role_dirs_from_env([
            var("HOMESPACE_PORT", "8080"),
            var("HOMESPACE_DB_DIR", "/srv/homespace/db"),
            var("HOMESPACE_DATA_DIR", "/srv/homespace/files"),
        ]);
        assert_eq!(
            dirs,
            RoleDirs {
                data_dir: Some("/srv/homespace/files".into()),
                db_dir: Some("/srv/homespace/db".into()),
            }
        );
    }

    #[test]
    fn a_volume_install_has_no_host_directories() {
        assert_eq!(
            role_dirs_from_env([var("HOMESPACE_PORT", "8080")]),
            RoleDirs::default()
        );
    }

    #[test]
    fn the_project_is_the_top_level_name() {
        let compose = "# Home Space\nname: homespace\n\nservices:\n  app:\n    name: other\n";
        assert_eq!(compose_project(compose), Some("homespace"));
        assert_eq!(compose_project("services:\n  app:\n"), None);
    }
}
