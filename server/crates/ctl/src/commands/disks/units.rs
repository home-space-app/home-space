//! The systemd service and timer that run `disks collect` as root, locked down to reading
//! disks and writing the drop directory.

pub const UNIT_DIR: &str = "/etc/systemd/system";
pub const SERVICE: &str = "homespace-disks.service";
pub const TIMER: &str = "homespace-disks.timer";
/// Raw ATA pass-through, NVMe admin commands, and writing the drop directory an ordinary user
/// owns.
const CAPABILITIES: &str = "CAP_SYS_RAWIO CAP_SYS_ADMIN CAP_DAC_OVERRIDE";

const TIMER_UNIT: &str = "# Written by `homespace-ctl disks setup`.
[Unit]
Description=Read the disks' SMART data for Home Space every 6 hours

[Timer]
OnBootSec=5min
OnUnitActiveSec=6h
RandomizedDelaySec=10min

[Install]
WantedBy=timers.target
";

/// The `disks collect` command line the service runs.
pub struct CollectorCommand<'a> {
    /// This program's absolute path.
    pub program: &'a str,
    pub out: &'a str,
    pub data_dir: Option<&'a str>,
    pub db_dir: Option<&'a str>,
}

impl CollectorCommand<'_> {
    fn exec_start(&self) -> String {
        let role_args = [("--data-dir", self.data_dir), ("--db-dir", self.db_dir)]
            .into_iter()
            .filter_map(|(flag, dir)| dir.map(|dir| [flag, dir]))
            .flatten();
        let args: Vec<String> = [self.program, "disks", "collect", "--out", self.out]
            .into_iter()
            .chain(role_args)
            .map(exec_arg)
            .collect();
        args.join(" ")
    }
}

pub fn service(command: &CollectorCommand) -> String {
    format!(
        "# Written by `homespace-ctl disks setup`: reads the disks' SMART data for Home Space.
[Unit]
Description=Home Space disk health collector

[Service]
Type=oneshot
ExecStart={}
CapabilityBoundingSet={CAPABILITIES}
NoNewPrivileges=yes
PrivateNetwork=yes
ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths={}
",
        command.exec_start(),
        quoted(command.out)
    )
}

pub fn timer() -> &'static str {
    TIMER_UNIT
}

/// An ExecStart word: systemd expands `$` there as well as `%`.
fn exec_arg(arg: &str) -> String {
    quoted(&arg.replace('$', "$$"))
}

/// A word systemd reads back unchanged: `%` escaped, quoted when it has spaces or quotes.
fn quoted(word: &str) -> String {
    let escaped = word.replace('%', "%%");
    if escaped.contains(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\\')) {
        format!("\"{}\"", escaped.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        escaped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command<'a>(data_dir: Option<&'a str>, db_dir: Option<&'a str>) -> CollectorCommand<'a> {
        CollectorCommand {
            program: "/usr/local/bin/homespace-ctl",
            out: "/opt/homespace/health",
            data_dir,
            db_dir,
        }
    }

    #[test]
    fn the_service_collects_into_the_drop_directory_with_the_role_directories() {
        let unit = service(&command(
            Some("/srv/homespace/files"),
            Some("/srv/homespace/db"),
        ));
        assert!(
            unit.contains(
                "\nExecStart=/usr/local/bin/homespace-ctl disks collect --out \
                 /opt/homespace/health --data-dir /srv/homespace/files --db-dir \
                 /srv/homespace/db\n"
            ),
            "{unit}"
        );
        assert!(
            unit.contains("\nReadWritePaths=/opt/homespace/health\n"),
            "{unit}"
        );
    }

    #[test]
    fn the_service_is_a_locked_down_oneshot() {
        let unit = service(&command(None, None));
        for line in [
            "Type=oneshot",
            "CapabilityBoundingSet=CAP_SYS_RAWIO CAP_SYS_ADMIN CAP_DAC_OVERRIDE",
            "NoNewPrivileges=yes",
            "PrivateNetwork=yes",
            "ProtectSystem=strict",
            "ProtectHome=read-only",
        ] {
            assert!(unit.contains(&format!("\n{line}\n")), "{line} in {unit}");
        }
        assert!(
            unit.contains(
                "ExecStart=/usr/local/bin/homespace-ctl disks collect --out /opt/homespace/health\n"
            ),
            "{unit}"
        );
    }

    #[test]
    fn the_timer_runs_every_six_hours_from_boot() {
        for line in [
            "OnBootSec=5min",
            "OnUnitActiveSec=6h",
            "RandomizedDelaySec=10min",
            "WantedBy=timers.target",
        ] {
            assert!(timer().contains(&format!("\n{line}\n")), "{line}");
        }
    }

    #[test]
    fn paths_with_spaces_or_specifiers_survive_systemds_parsing() {
        let mut odd = command(Some("/mnt/usb disk/100%"), None);
        odd.program = "/opt/my $tools/homespace-ctl";
        let unit = service(&odd);
        assert!(
            unit.contains(
                "ExecStart=\"/opt/my $$tools/homespace-ctl\" disks collect --out \
                 /opt/homespace/health --data-dir \"/mnt/usb disk/100%%\"\n"
            ),
            "{unit}"
        );
        assert_eq!(quoted(r#"a"b\c"#), r#""a\"b\\c""#);
    }
}
