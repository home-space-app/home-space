use std::path::{Path, PathBuf};

const MOUNTINFO: &str = "/proc/self/mountinfo";
const MMC_BLOCK_MAJOR: &str = "179";
const MMC_DEVICE_PREFIX: &str = "/dev/mmcblk";
const ESCAPED_SPACE: &str = "\\040";

pub fn is_on_sd_card(path: &Path) -> bool {
    let Some(existing) = nearest_existing(path) else {
        return false;
    };
    std::fs::read_to_string(MOUNTINFO)
        .ok()
        .and_then(|mountinfo| mount_holding(&mountinfo, &existing))
        .is_some_and(|mount| mount.is_sd_card())
}

fn nearest_existing(path: &Path) -> Option<PathBuf> {
    path.ancestors().find_map(|dir| dir.canonicalize().ok())
}

#[derive(Debug, PartialEq, Eq)]
struct Mount {
    major: String,
    point: PathBuf,
    source: String,
}

impl Mount {
    fn parse(line: &str) -> Option<Self> {
        let (mount_fields, filesystem_fields) = line.split_once(" - ")?;
        let mut mount_fields = mount_fields.split(' ');
        let device = mount_fields.nth(2)?;
        let point = mount_fields.nth(1)?;
        let source = filesystem_fields.split(' ').nth(1)?;
        Some(Self {
            major: device.split(':').next()?.to_owned(),
            point: PathBuf::from(point.replace(ESCAPED_SPACE, " ")),
            source: source.to_owned(),
        })
    }

    fn is_sd_card(&self) -> bool {
        self.major == MMC_BLOCK_MAJOR || self.source.starts_with(MMC_DEVICE_PREFIX)
    }
}

fn mount_holding(mountinfo: &str, path: &Path) -> Option<Mount> {
    mountinfo
        .lines()
        .filter_map(Mount::parse)
        .filter(|mount| path.starts_with(&mount.point))
        .max_by_key(|mount| mount.point.components().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RASPBERRY_PI: &str = "\
22 1 179:2 / / rw,noatime shared:1 - ext4 /dev/root rw
24 22 179:1 / /boot/firmware rw,relatime shared:2 - vfat /dev/mmcblk0p1 rw
30 22 8:1 / /mnt/usb\\040disk rw,relatime shared:9 - ext4 /dev/sda1 rw
31 22 0:40 /@data /srv rw,relatime shared:10 - btrfs /dev/mmcblk0p3 rw
";

    fn holding(path: &str) -> Mount {
        mount_holding(RASPBERRY_PI, Path::new(path)).expect("a mount")
    }

    #[test]
    fn the_deepest_mount_holds_a_path() {
        assert_eq!(
            holding("/boot/firmware/config.txt").point,
            Path::new("/boot/firmware")
        );
        assert_eq!(holding("/var/lib/docker").point, Path::new("/"));
    }

    #[test]
    fn the_root_of_a_pi_is_on_the_sd_card_even_as_dev_root() {
        assert!(holding("/srv/homespace/db").is_sd_card());
        assert!(holding("/var/lib/docker").is_sd_card());
    }

    #[test]
    fn a_usb_disk_is_not_an_sd_card() {
        let usb = holding("/mnt/usb disk/homespace");
        assert_eq!(usb.point, Path::new("/mnt/usb disk"));
        assert!(!usb.is_sd_card());
    }

    #[test]
    fn a_line_without_its_separator_is_skipped() {
        assert_eq!(Mount::parse("22 1 179:2 / / rw"), None);
    }
}
