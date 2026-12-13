use std::{path::Path, process::Command};

use anyhow::{Context, Result};
use serde::Deserialize;

use protocol::DiskRole;

use super::role_name;
use crate::{cli::RoleDirs, install::system};

const SYSTEM_ROOT: &str = "/";
const DISK_TYPE: &str = "disk";
const NVME_PREFIX: &str = "/dev/nvme";
const NVME_NAMESPACE_MARK: char = 'n';
const SUBVOLUME_START: char = '[';
const SUBVOLUME_END: char = ']';

/// The physical disks behind one of the server's directories.
#[derive(Debug, PartialEq, Eq)]
pub struct RoleDisks {
    pub role: DiskRole,
    pub disks: Vec<String>,
}

/// Finds the disks behind the data and database directories and `/`. A directory whose disk
/// cannot be found is left out with a warning: its disk is still reported, without that role.
pub fn locate(dirs: &RoleDirs) -> Vec<RoleDisks> {
    role_paths(dirs)
        .into_iter()
        .filter_map(|(role, path)| match disks_holding(path) {
            Ok(disks) => Some(RoleDisks { role, disks }),
            Err(err) => {
                eprintln!(
                    "warning: the disk under {} gets no {} role: {err:#}",
                    path.display(),
                    role_name(role)
                );
                None
            }
        })
        .collect()
}

fn role_paths(dirs: &RoleDirs) -> Vec<(DiskRole, &Path)> {
    [
        (DiskRole::Data, dirs.data_dir.as_deref()),
        (DiskRole::Database, dirs.db_dir.as_deref()),
        (DiskRole::System, Some(Path::new(SYSTEM_ROOT))),
    ]
    .into_iter()
    .filter_map(|(role, path)| path.map(|path| (role, path)))
    .collect()
}

fn disks_holding(path: &Path) -> Result<Vec<String>> {
    let findmnt = system::output(
        Command::new("findmnt")
            .args(["-n", "-J", "-o", "SOURCE", "--target"])
            .arg(path),
    )?;
    let source = mount_source(&findmnt)?;
    let lsblk =
        system::output(Command::new("lsblk").args(["-J", "-s", "-o", "PATH,TYPE", "--", &source]))?;
    physical_disks(&lsblk)
}

#[derive(Deserialize)]
struct Findmnt {
    filesystems: Vec<Filesystem>,
}

#[derive(Deserialize)]
struct Filesystem {
    source: String,
}

/// The device of the file system `findmnt -J -o SOURCE` printed, without a btrfs subvolume.
pub fn mount_source(findmnt_json: &str) -> Result<String> {
    let findmnt: Findmnt = serde_json::from_str(findmnt_json).context("reading findmnt's JSON")?;
    let filesystem = findmnt
        .filesystems
        .into_iter()
        .next()
        .context("findmnt found no file system")?;
    Ok(without_subvolume(&filesystem.source).to_owned())
}

fn without_subvolume(source: &str) -> &str {
    source
        .strip_suffix(SUBVOLUME_END)
        .and_then(|rest| rest.rsplit_once(SUBVOLUME_START))
        .map_or(source, |(device, _)| device)
}

#[derive(Deserialize)]
struct Lsblk {
    blockdevices: Vec<BlockDevice>,
}

#[derive(Deserialize)]
struct BlockDevice {
    path: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    children: Vec<BlockDevice>,
}

/// The disks `lsblk -J -s` lists under a device: through partitions, LVM, LUKS and mdraid,
/// whether lsblk prints them as a tree or flat.
pub fn physical_disks(lsblk_json: &str) -> Result<Vec<String>> {
    let lsblk: Lsblk = serde_json::from_str(lsblk_json).context("reading lsblk's JSON")?;
    let mut disks = disk_paths(lsblk.blockdevices);
    disks.sort();
    disks.dedup();
    Ok(disks)
}

fn disk_paths(devices: Vec<BlockDevice>) -> Vec<String> {
    devices
        .into_iter()
        .flat_map(|device| {
            let mut paths = disk_paths(device.children);
            if device.kind == DISK_TYPE {
                paths.push(device.path);
            }
            paths
        })
        .collect()
}

/// The roles of the disk smartctl calls `device`.
pub fn roles_of(device: &str, located: &[RoleDisks]) -> Vec<DiskRole> {
    let mut roles: Vec<DiskRole> = located
        .iter()
        .filter(|role_disks| role_disks.disks.iter().any(|disk| same_disk(disk, device)))
        .map(|role_disks| role_disks.role)
        .collect();
    roles.sort_unstable();
    roles.dedup();
    roles
}

/// lsblk names an NVMe namespace (`/dev/nvme0n1`) where smartctl names its controller
/// (`/dev/nvme0`).
fn same_disk(lsblk_disk: &str, smartctl_device: &str) -> bool {
    nvme_controller(lsblk_disk) == nvme_controller(smartctl_device)
}

fn nvme_controller(device: &str) -> &str {
    let Some(rest) = device.strip_prefix(NVME_PREFIX) else {
        return device;
    };
    let controller_digits =
        rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let is_namespace = rest[controller_digits..]
        .strip_prefix(NVME_NAMESPACE_MARK)
        .is_some_and(|namespace| {
            !namespace.is_empty() && namespace.bytes().all(|b| b.is_ascii_digit())
        });
    if controller_digits > 0 && is_namespace {
        &device[..NVME_PREFIX.len() + controller_digits]
    } else {
        device
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn located(role: DiskRole, disks: &[&str]) -> RoleDisks {
        RoleDisks {
            role,
            disks: disks.iter().map(|&disk| disk.to_owned()).collect(),
        }
    }

    #[test]
    fn a_btrfs_subvolume_is_stripped_from_the_mount_source() {
        let findmnt = r#"{"filesystems": [{"source": "/dev/nvme0n1p3[/root]"}]}"#;
        assert_eq!(mount_source(findmnt).expect("source"), "/dev/nvme0n1p3");
    }

    #[test]
    fn a_plain_mount_source_is_kept() {
        let findmnt = r#"{"filesystems": [{"source": "/dev/mapper/vg-data"}]}"#;
        assert_eq!(
            mount_source(findmnt).expect("source"),
            "/dev/mapper/vg-data"
        );
    }

    #[test]
    fn no_file_system_is_an_error() {
        assert!(mount_source(r#"{"filesystems": []}"#).is_err());
    }

    #[test]
    fn a_flat_lsblk_list_yields_its_disks() {
        let lsblk = r#"{"blockdevices": [
            {"path": "/dev/nvme0n1", "type": "disk"},
            {"path": "/dev/nvme0n1p3", "type": "part"}
        ]}"#;
        assert_eq!(physical_disks(lsblk).expect("disks"), ["/dev/nvme0n1"]);
    }

    #[test]
    fn a_raid_on_luks_resolves_to_every_member_disk() {
        let lsblk = r#"{"blockdevices": [
            {"path": "/dev/mapper/data", "type": "crypt", "children": [
                {"path": "/dev/md0", "type": "raid1", "children": [
                    {"path": "/dev/sdb1", "type": "part", "children": [{"path": "/dev/sdb", "type": "disk"}]},
                    {"path": "/dev/sda1", "type": "part", "children": [{"path": "/dev/sda", "type": "disk"}]}
                ]}
            ]}
        ]}"#;
        assert_eq!(
            physical_disks(lsblk).expect("disks"),
            ["/dev/sda", "/dev/sdb"]
        );
    }

    #[test]
    fn an_nvme_namespace_is_the_disk_smartctl_names_by_its_controller() {
        assert!(same_disk("/dev/nvme0n1", "/dev/nvme0"));
        assert!(same_disk("/dev/nvme10n2", "/dev/nvme10"));
        assert!(!same_disk("/dev/nvme1n1", "/dev/nvme0"));
        assert!(
            same_disk("/dev/nvme0n2", "/dev/nvme0"),
            "every namespace is on the one drive"
        );
    }

    #[test]
    fn other_devices_match_by_their_path() {
        assert!(same_disk("/dev/sda", "/dev/sda"));
        assert!(!same_disk("/dev/sda", "/dev/sdb"));
        assert_eq!(nvme_controller("/dev/nvme0"), "/dev/nvme0");
        assert_eq!(nvme_controller("/dev/nvme0n"), "/dev/nvme0n");
    }

    #[test]
    fn a_disk_gets_every_role_it_holds_once_and_in_order() {
        let located = [
            located(DiskRole::System, &["/dev/nvme0n1"]),
            located(DiskRole::Data, &["/dev/sda", "/dev/sdb"]),
            located(DiskRole::Database, &["/dev/nvme0n1"]),
        ];
        assert_eq!(
            roles_of("/dev/nvme0", &located),
            [DiskRole::Database, DiskRole::System]
        );
        assert_eq!(roles_of("/dev/sdb", &located), [DiskRole::Data]);
        assert_eq!(roles_of("/dev/sdc", &located), []);
    }

    #[test]
    fn the_system_role_is_always_looked_for() {
        let dirs = RoleDirs {
            data_dir: Some("/srv/files".into()),
            db_dir: None,
        };
        assert_eq!(
            role_paths(&dirs),
            [
                (DiskRole::Data, Path::new("/srv/files")),
                (DiskRole::System, Path::new("/")),
            ]
        );
    }
}
