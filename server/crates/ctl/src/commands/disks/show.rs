use std::fmt::Write as _;

use anyhow::Result;
use time::OffsetDateTime;

use disk_health::{Assessment, CollectedDisk, assess, parse_reading, unreadable};
use protocol::{DiskHealth, DiskReading, DiskRole, FindingLevel};

use super::{collect, role_name};
use crate::cli::RoleDirs;

const DECIMAL_STEP: f64 = 1000.0;
const CAPACITY_UNITS: [&str; 6] = ["B", "kB", "MB", "GB", "TB", "PB"];
const UNKNOWN: &str = "unknown";
const NO_ROLES: &str = "none";
const ROLE_SEPARATOR: &str = ", ";

/// `homespace-ctl disks`: reads every disk now and prints how healthy it is.
pub fn run(dirs: &RoleDirs) -> Result<()> {
    super::require_root()?;
    let report = collect::report(dirs)?;
    if report.disks.is_empty() {
        println!("smartctl found no disks.");
        return Ok(());
    }
    let now = OffsetDateTime::now_utc();
    let blocks: Vec<String> = report
        .disks
        .iter()
        .map(|disk| block(&DiskView::of(disk, now)))
        .collect();
    print!("{}", blocks.join("\n"));
    Ok(())
}

struct DiskView<'a> {
    device: &'a str,
    model: Option<String>,
    capacity_bytes: Option<u64>,
    roles: &'a [DiskRole],
    verdict: Verdict,
}

enum Verdict {
    Asleep,
    Assessed(Assessment),
}

impl<'a> DiskView<'a> {
    fn of(disk: &'a CollectedDisk, now: OffsetDateTime) -> Self {
        let reading = disk
            .smartctl
            .as_ref()
            .map(|smartctl| parse_reading(smartctl, disk.smartctl_exit));
        let verdict = match (disk.status, &reading) {
            (DiskReading::Standby, _) => Verdict::Asleep,
            (DiskReading::Ok, Some(reading)) => Verdict::Assessed(assess(reading, &[], now)),
            (status, _) => Verdict::Assessed(unreadable(status, disk.message.as_deref())),
        };
        let (model, capacity_bytes) = reading.map_or((None, None), |reading| {
            (reading.model, reading.capacity_bytes)
        });
        Self {
            device: &disk.device,
            model,
            capacity_bytes,
            roles: &disk.roles,
            verdict,
        }
    }
}

fn block(view: &DiskView) -> String {
    let mut out = format!("{}\n", view.device);
    let model = view.model.as_deref().unwrap_or(UNKNOWN);
    let capacity = view
        .capacity_bytes
        .map_or_else(|| UNKNOWN.to_owned(), capacity);
    let _ = writeln!(out, "  Model:    {model}");
    let _ = writeln!(out, "  Capacity: {capacity}");
    let _ = writeln!(out, "  Roles:    {}", roles(view.roles));
    match &view.verdict {
        Verdict::Asleep => {
            out.push_str("  Health:   asleep; not checked, so that it is not woken up\n");
        }
        Verdict::Assessed(assessment) => {
            let _ = writeln!(out, "  Health:   {}", health_text(assessment.health));
            for finding in &assessment.findings {
                let _ = writeln!(
                    out,
                    "    - {}: {}",
                    level_text(finding.level),
                    finding.message
                );
            }
        }
    }
    out
}

fn roles(roles: &[DiskRole]) -> String {
    if roles.is_empty() {
        return NO_ROLES.to_owned();
    }
    let names: Vec<&str> = roles.iter().map(|&role| role_name(role)).collect();
    names.join(ROLE_SEPARATOR)
}

/// Decimal units, as disks are sold: a 4 TB disk shows as 4.0 TB.
fn capacity(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= DECIMAL_STEP && unit + 1 < CAPACITY_UNITS.len() {
        value /= DECIMAL_STEP;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", CAPACITY_UNITS[0])
    } else {
        format!("{value:.1} {}", CAPACITY_UNITS[unit])
    }
}

fn health_text(health: DiskHealth) -> &'static str {
    match health {
        DiskHealth::Ok => "ok",
        DiskHealth::Unknown => "unknown: no SMART data",
        DiskHealth::Watch => "watch: keep an eye on it and check the backup",
        DiskHealth::Replace => "replace: plan a replacement in the coming weeks",
        DiskHealth::Failing => "failing: back up now and replace it",
    }
}

fn level_text(level: FindingLevel) -> &'static str {
    match level {
        FindingLevel::Info => "info",
        FindingLevel::Watch => "watch",
        FindingLevel::Replace => "replace",
        FindingLevel::Failing => "failing",
    }
}

#[cfg(test)]
mod tests {
    use protocol::Finding;

    use super::*;

    fn view(verdict: Verdict) -> DiskView<'static> {
        DiskView {
            device: "/dev/sda",
            model: Some("WDC WD40EFRX".to_owned()),
            capacity_bytes: Some(4_000_787_030_016),
            roles: &[DiskRole::Data, DiskRole::System],
            verdict,
        }
    }

    #[test]
    fn capacities_are_shown_in_decimal_units() {
        assert_eq!(capacity(512), "512 B");
        assert_eq!(capacity(500_107_862_016), "500.1 GB");
        assert_eq!(capacity(4_000_787_030_016), "4.0 TB");
        assert_eq!(capacity(u64::MAX), "18446.7 PB");
    }

    #[test]
    fn a_disk_with_findings_lists_them_under_its_health() {
        let assessment = Assessment {
            health: DiskHealth::Watch,
            findings: vec![Finding {
                level: FindingLevel::Watch,
                code: "reallocated_sectors".to_owned(),
                message: "8 reallocated sectors".to_owned(),
            }],
        };
        assert_eq!(
            block(&view(Verdict::Assessed(assessment))),
            "/dev/sda\n  Model:    WDC WD40EFRX\n  Capacity: 4.0 TB\n  Roles:    data, system\n  \
             Health:   watch: keep an eye on it and check the backup\n    - watch: 8 reallocated \
             sectors\n"
        );
    }

    #[test]
    fn a_sleeping_disk_is_shown_as_asleep() {
        assert!(
            block(&view(Verdict::Asleep))
                .ends_with("  Health:   asleep; not checked, so that it is not woken up\n")
        );
    }

    #[test]
    fn a_disk_without_data_or_roles_says_so() {
        let unknown = DiskView {
            device: "/dev/sdb",
            model: None,
            capacity_bytes: None,
            roles: &[],
            verdict: Verdict::Asleep,
        };
        assert!(
            block(&unknown).starts_with(
                "/dev/sdb\n  Model:    unknown\n  Capacity: unknown\n  Roles:    none\n"
            )
        );
    }
}
