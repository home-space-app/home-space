use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::{
    locate,
    prerequisites::{self, INSTALL_HINT, Smartctl},
    units::{self, CollectorCommand, SERVICE, TIMER, UNIT_DIR},
};
use crate::{
    cli::RoleDirs,
    install::{COMPOSE_FILE, system},
    installation::{self, HEALTH_DIR_MODE, HEALTH_MOUNT, Installation, health_volume},
};

const UNIT_MODE: u32 = 0o644;

struct Unit {
    name: &'static str,
    text: String,
}

/// `disks setup`: installs the timer that writes a report into the installation's drop
/// directory every 6 hours.
pub fn run(dry_run: bool) -> Result<()> {
    let installation = recorded_installation()?;
    let dirs = role_dirs(&installation);
    let health = installation.health_dir();
    ensure_health_dir(&health, dry_run)?;
    ensure_smartctl(dry_run)?;
    let program = std::env::current_exe().context("finding this program's path")?;
    let units = render_units(&program, &health, &dirs)?;
    if dry_run {
        show_units(&units);
    } else {
        install_units(&units)?;
        println!("Disk health is set up; `sudo homespace-ctl disks` shows the disks now.");
    }
    check_compose_mount(&installation)
}

fn recorded_installation() -> Result<Installation> {
    let path = installation::config_path()?;
    Installation::load(&path)?.with_context(|| {
        format!(
            "no installation is recorded in {}; run `homespace-ctl install` first, or run this \
             as the user who installed the server (without sudo)",
            path.display()
        )
    })
}

fn role_dirs(installation: &Installation) -> RoleDirs {
    let dirs = locate::role_dirs(installation).unwrap_or_else(|err| {
        eprintln!("warning: could not find the server's directories: {err:#}");
        RoleDirs::default()
    });
    for (what, dir) in [
        ("The stored files", &dirs.data_dir),
        ("The database", &dirs.db_dir),
    ] {
        match dir {
            Some(dir) => println!("• {what}: {}", dir.display()),
            None => println!("• {what}: not found, so its disk gets no role"),
        }
    }
    dirs
}

fn ensure_health_dir(health: &Path, dry_run: bool) -> Result<()> {
    if health.is_dir() {
        return Ok(());
    }
    if dry_run {
        println!("Would create {}", health.display());
        return Ok(());
    }
    println!("• Creating {}", health.display());
    system::create_dir(health, &system::current_user()?, HEALTH_DIR_MODE)
}

fn ensure_smartctl(dry_run: bool) -> Result<()> {
    let problem = match prerequisites::smartctl()? {
        Smartctl::Ready { version } => {
            println!("• smartctl {version} is installed");
            return Ok(());
        }
        Smartctl::Missing => "smartctl is not installed.".to_owned(),
        Smartctl::Unusable { reason } => reason,
    };
    println!("{problem}\n{INSTALL_HINT}");
    anyhow::ensure!(
        dry_run,
        "install smartmontools, then run `homespace-ctl disks setup` again"
    );
    Ok(())
}

fn render_units(program: &Path, health: &Path, dirs: &RoleDirs) -> Result<[Unit; 2]> {
    let command = CollectorCommand {
        program: utf8(program)?,
        out: utf8(health)?,
        data_dir: dirs.data_dir.as_deref().map(utf8).transpose()?,
        db_dir: dirs.db_dir.as_deref().map(utf8).transpose()?,
    };
    Ok([
        Unit {
            name: SERVICE,
            text: units::service(&command),
        },
        Unit {
            name: TIMER,
            text: units::timer().to_owned(),
        },
    ])
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .with_context(|| format!("{} is not UTF-8, which systemd units need", path.display()))
}

fn unit_path(name: &str) -> PathBuf {
    Path::new(UNIT_DIR).join(name)
}

fn show_units(units: &[Unit]) {
    for unit in units {
        println!("--- {}\n{}", unit_path(unit.name).display(), unit.text);
    }
    println!(
        "Would run: sudo systemctl daemon-reload; sudo systemctl enable --now {TIMER}; sudo \
         systemctl start {SERVICE}. Nothing was changed."
    );
}

fn install_units(units: &[Unit]) -> Result<()> {
    for unit in units {
        install_unit(unit)?;
    }
    system::privileged(&["systemctl", "daemon-reload"])?;
    system::privileged(&["systemctl", "enable", "--now", TIMER])?;
    println!("• Collecting the first report");
    system::privileged(&["systemctl", "start", SERVICE])
        .with_context(|| format!("the first report failed; see `journalctl -u {SERVICE}`"))
}

fn install_unit(unit: &Unit) -> Result<()> {
    let staged = std::env::temp_dir().join(format!("{}.{}", unit.name, std::process::id()));
    system::write_own_file(&staged, &unit.text, UNIT_MODE)?;
    let target = unit_path(unit.name);
    let installed = system::privileged(&[
        "install",
        "-m",
        &format!("{UNIT_MODE:04o}"),
        "--",
        utf8(&staged)?,
        utf8(&target)?,
    ]);
    std::fs::remove_file(&staged).with_context(|| format!("removing {}", staged.display()))?;
    installed
}

fn check_compose_mount(installation: &Installation) -> Result<()> {
    let path = installation.dir.join(COMPOSE_FILE);
    let compose =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    if mounts_health_dir(&compose) {
        return Ok(());
    }
    println!(
        "\n{} is from before disk health, so the server cannot see the reports yet. Add this \
         line under `volumes:` of the app service:\n      - {}\nthen run `{} compose up -d` in \
         {}.",
        path.display(),
        health_volume(),
        installation.engine.program(),
        installation.dir.display()
    );
    Ok(())
}

fn mounts_health_dir(compose: &str) -> bool {
    compose.contains(HEALTH_MOUNT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compose_file_from_before_disk_health_lacks_the_mount() {
        assert!(!mounts_health_dir(
            "services:\n  app:\n    volumes:\n      - files:/data\n"
        ));
        let current = format!(
            "services:\n  app:\n    volumes:\n      - {}\n",
            health_volume()
        );
        assert!(mounts_health_dir(&current));
    }

    #[test]
    fn the_units_run_this_program_into_the_drop_directory() {
        let dirs = RoleDirs {
            data_dir: Some("/srv/homespace/files".into()),
            db_dir: None,
        };
        let [service, timer] = render_units(
            Path::new("/usr/local/bin/homespace-ctl"),
            Path::new("/opt/homespace/health"),
            &dirs,
        )
        .expect("units");
        assert_eq!((service.name, timer.name), (SERVICE, TIMER));
        assert!(service.text.contains(
            "ExecStart=/usr/local/bin/homespace-ctl disks collect --out /opt/homespace/health \
             --data-dir /srv/homespace/files\n"
        ));
        assert_eq!(
            unit_path(TIMER),
            Path::new("/etc/systemd/system/homespace-disks.timer")
        );
    }
}
