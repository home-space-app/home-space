use std::{
    fs::{OpenOptions, Permissions},
    io::{ErrorKind, Write as _},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use time::OffsetDateTime;

use disk_health::{CollectedDisk, CollectorReport, REPORT_FILE, REPORT_FORMAT};

use super::{
    devices::{self, RoleDisks},
    smartctl,
};
use crate::cli::RoleDirs;

const HOSTNAME_FILE: &str = "/proc/sys/kernel/hostname";
/// World-readable: it holds no secrets, and the server reads it as a uid of its own.
const REPORT_MODE: u32 = 0o644;

/// `disks collect`: writes the report the server reads into `out`.
pub fn run(out: &Path, dirs: &RoleDirs) -> Result<()> {
    super::require_root()?;
    let report = report(dirs)?;
    let path = out.join(REPORT_FILE);
    write_atomically(&path, &report.to_json()?)?;
    println!("Wrote {} disk(s) to {}", report.disks.len(), path.display());
    Ok(())
}

/// Reads every disk smartctl finds and names the ones that hold `dirs` and the system.
pub fn report(dirs: &RoleDirs) -> Result<CollectorReport> {
    let scan = smartctl::scan()?;
    let located = devices::locate(dirs);
    let disks = smartctl::parse_scan(&scan)?
        .iter()
        .map(|device| with_roles(smartctl::read_disk(device), &located))
        .collect();
    Ok(CollectorReport {
        format: REPORT_FORMAT,
        collected_at: OffsetDateTime::now_utc(),
        host: hostname()?,
        collector_version: env!("CARGO_PKG_VERSION").to_owned(),
        smartctl_version: disk_health::smartctl_version(&scan),
        disks,
    })
}

fn with_roles(disk: CollectedDisk, located: &[RoleDisks]) -> CollectedDisk {
    CollectedDisk {
        roles: devices::roles_of(&disk.device, located),
        ..disk
    }
}

fn hostname() -> Result<String> {
    let name = std::fs::read_to_string(HOSTNAME_FILE)
        .with_context(|| format!("reading {HOSTNAME_FILE}"))?;
    Ok(name.trim().to_owned())
}

/// The server never sees half a report: the text goes to a temporary file in the same
/// directory first, which then replaces the report in one rename.
fn write_atomically(path: &Path, contents: &str) -> Result<()> {
    let temporary = temporary_path(path)?;
    let display = temporary.display();
    remove_leftover(&temporary)?;
    // create_new does not follow a symlink someone may have put in place of the leftover.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(REPORT_MODE)
        .open(&temporary)
        .with_context(|| format!("creating {display}"))?;
    file.write_all(contents.as_bytes())
        .with_context(|| format!("writing {display}"))?;
    file.sync_all()
        .with_context(|| format!("flushing {display}"))?;
    file.set_permissions(Permissions::from_mode(REPORT_MODE))
        .with_context(|| format!("setting the mode of {display}"))?;
    std::fs::rename(&temporary, path)
        .with_context(|| format!("replacing {} with {display}", path.display()))
}

fn temporary_path(path: &Path) -> Result<PathBuf> {
    let name = path
        .file_name()
        .with_context(|| format!("{} names no file", path.display()))?;
    Ok(path.with_file_name(format!(".{}.tmp", name.to_string_lossy())))
}

fn remove_leftover(temporary: &Path) -> Result<()> {
    match std::fs::remove_file(temporary) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("removing {}", temporary.display())),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt, symlink};

    use super::*;

    #[test]
    fn the_report_is_replaced_whole_and_readable_by_everyone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(REPORT_FILE);
        write_atomically(&path, "old").expect("first write");
        write_atomically(&path, "new").expect("second write");

        assert_eq!(std::fs::read_to_string(&path).expect("read"), "new");
        let mode = std::fs::metadata(&path).expect("metadata").mode() & 0o777;
        assert_eq!(mode, REPORT_MODE);
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .expect("list")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names, [REPORT_FILE], "no temporary file is left behind");
    }

    #[test]
    fn a_symlink_in_place_of_the_temporary_file_is_not_followed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("elsewhere");
        std::fs::write(&target, "untouched").expect("target");
        let path = dir.path().join(REPORT_FILE);
        symlink(&target, temporary_path(&path).expect("temporary")).expect("symlink");

        write_atomically(&path, "report").expect("write");

        assert_eq!(std::fs::read_to_string(&target).expect("read"), "untouched");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "report");
    }
}
