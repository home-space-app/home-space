use std::cmp::Reverse;

use time::{Duration, OffsetDateTime};

use protocol::{
    AlertKind, AlertLevel, ChannelResult, CollectorState, Disk, DiskCollector, DiskHealth,
    DiskReading, DiskRole, FindingLevel, ServerAlert,
};

use crate::storage::duration;

/// Shown when the server has no drop directory for the collector's reports.
pub const NOT_SET_UP: &str = "Disk health is not set up. \
    Run homespace-ctl disks setup on the server to start checking the disks.";

pub const NO_CHANNEL: &str = "No notification channel is set up (HOMESPACE_ALERT_WEBHOOK_URL).";

const UNKNOWN_DISK: &str = "Unknown disk";
const NO_ROLE: &str = "Not used by Home Space";
const SEPARATOR: &str = " · ";
const DECIMAL_STEP: f64 = 1000.0;
const DECIMAL_UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
const HOURS_PER_DAY: u64 = 24;
const DAYS_PER_MONTH: u64 = 30;
const DAYS_PER_YEAR: u64 = 365;
const MONTHS_PER_YEAR: u64 = 12;
const HOURS_SHOWN_UP_TO: u64 = 2 * HOURS_PER_DAY;
const DAYS_SHOWN_UP_TO: u64 = 2 * DAYS_PER_MONTH;

/// How alarming something is, for the client to pick a colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Success,
    Warning,
    Danger,
}

pub fn health_label(health: DiskHealth) -> &'static str {
    match health {
        DiskHealth::Ok => "Healthy",
        DiskHealth::Unknown => "Unknown",
        DiskHealth::Watch => "Watch",
        DiskHealth::Replace => "Replace soon",
        DiskHealth::Failing => "Failing",
    }
}

pub fn health_tone(health: DiskHealth) -> Tone {
    match health {
        DiskHealth::Ok => Tone::Success,
        DiskHealth::Unknown => Tone::Neutral,
        DiskHealth::Watch => Tone::Warning,
        DiskHealth::Replace | DiskHealth::Failing => Tone::Danger,
    }
}

pub fn finding_tone(level: FindingLevel) -> Tone {
    match level {
        FindingLevel::Info => Tone::Neutral,
        FindingLevel::Watch => Tone::Warning,
        FindingLevel::Replace | FindingLevel::Failing => Tone::Danger,
    }
}

pub fn alert_label(level: AlertLevel) -> &'static str {
    match level {
        AlertLevel::Watch => "Watch",
        AlertLevel::Replace => "Needs action",
        AlertLevel::Failing => "Urgent",
    }
}

pub fn alert_tone(level: AlertLevel) -> Tone {
    match level {
        AlertLevel::Watch => Tone::Warning,
        AlertLevel::Replace | AlertLevel::Failing => Tone::Danger,
    }
}

/// A size the way disk vendors print it: decimal units, three significant digits.
pub fn decimal_capacity(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= DECIMAL_STEP && unit + 1 < DECIMAL_UNITS.len() {
        value /= DECIMAL_STEP;
        unit += 1;
    }
    let decimals = match value {
        value if value >= 100.0 => 0,
        value if value >= 10.0 => 1,
        _ => 2,
    };
    let number = format!("{value:.decimals$}");
    let number = if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        &number
    };
    let label = DECIMAL_UNITS.get(unit).copied().unwrap_or("B");
    format!("{number} {label}")
}

pub fn disk_title(disk: &Disk) -> String {
    let name = disk
        .model
        .as_deref()
        .or(disk.device.as_deref())
        .unwrap_or(UNKNOWN_DISK);
    match disk.capacity_bytes {
        Some(capacity) => format!("{name}{SEPARATOR}{}", decimal_capacity(capacity)),
        None => name.to_owned(),
    }
}

fn role_label(role: DiskRole) -> &'static str {
    match role {
        DiskRole::Data => "Data",
        DiskRole::Database => "Database",
        DiskRole::System => "System",
    }
}

pub fn roles_text(roles: &[DiskRole]) -> String {
    if roles.is_empty() {
        return NO_ROLE.to_owned();
    }
    roles
        .iter()
        .copied()
        .map(role_label)
        .collect::<Vec<_>>()
        .join(SEPARATOR)
}

fn count(value: u64, unit: &str) -> String {
    if value == 1 {
        format!("1 {unit}")
    } else {
        format!("{value} {unit}s")
    }
}

pub fn power_on_text(hours: u64) -> String {
    let days = hours / HOURS_PER_DAY;
    if hours < HOURS_SHOWN_UP_TO {
        return format!("Powered on for {}", count(hours, "hour"));
    }
    if days < DAYS_SHOWN_UP_TO {
        return format!("Powered on for {}", count(days, "day"));
    }
    let years = days / DAYS_PER_YEAR;
    let months = (days % DAYS_PER_YEAR / DAYS_PER_MONTH).min(MONTHS_PER_YEAR - 1);
    let span = match (years, months) {
        (0, months) => count(months, "month"),
        (years, 0) => count(years, "year"),
        (years, months) => format!("{} {}", count(years, "year"), count(months, "month")),
    };
    format!("Powered on for {span}")
}

pub fn temperature_text(celsius: i32) -> String {
    format!("{celsius} °C")
}

/// What a disk is, holds and measures, in one line.
pub fn disk_details(disk: &Disk) -> String {
    [
        Some(roles_text(&disk.roles)),
        disk.device.clone(),
        disk.power_on_hours.map(power_on_text),
        disk.temperature_c.map(temperature_text),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(SEPARATOR)
}

fn with_message(text: &str, message: Option<&str>) -> String {
    match message.map(str::trim).filter(|message| !message.is_empty()) {
        Some(message) => format!("{text}: {message}"),
        None => format!("{text}."),
    }
}

/// Why the latest check has no fresh data, or `None` when it has.
pub fn reading_note(disk: &Disk) -> Option<String> {
    let message = disk.reading_message.as_deref();
    match disk.reading {
        DiskReading::Ok => None,
        DiskReading::Standby => Some(
            "Asleep at the last check and not woken; the health is from an earlier check."
                .to_owned(),
        ),
        DiskReading::Unsupported => Some(with_message(
            "Not monitored: the disk or its USB bridge does not answer SMART commands",
            message,
        )),
        DiskReading::Error => Some(with_message("The last check failed", message)),
    }
}

fn ago(then: OffsetDateTime, now: OffsetDateTime) -> String {
    let elapsed = now - then;
    if elapsed < Duration::minutes(1) {
        "just now".to_owned()
    } else {
        format!("{} ago", duration(elapsed))
    }
}

/// Whether the collector's reports arrive, in one sentence.
pub fn collector_text(
    state: CollectorState,
    collector: Option<&DiskCollector>,
    now: OffsetDateTime,
) -> String {
    let reported =
        collector.map(|collector| (ago(collector.collected_at, now), collector.host.as_str()));
    match (state, reported) {
        (CollectorState::NotSetUp, _) => NOT_SET_UP.to_owned(),
        (CollectorState::Waiting, _) | (_, None) => {
            "Set up. Waiting for the first report from the collector.".to_owned()
        }
        (CollectorState::Current, Some((when, host))) => format!("Checked {when} on {host}."),
        (CollectorState::Stale, Some((when, host))) => format!(
            "Reports stopped arriving: the last one came {when} from {host}. The collector may \
             have stopped; check systemctl status homespace-disks.timer on the host."
        ),
    }
}

pub fn collector_tone(state: CollectorState) -> Tone {
    match state {
        CollectorState::Stale => Tone::Warning,
        CollectorState::NotSetUp | CollectorState::Waiting | CollectorState::Current => {
            Tone::Neutral
        }
    }
}

/// Disks in the order an administrator should look at them: the worst first, then the ones
/// that hold Home Space's data, then by name.
pub fn worst_first(disks: &mut [Disk]) {
    disks.sort_by_cached_key(|disk| {
        (
            Reverse(disk.health),
            disk.roles.is_empty(),
            disk_title(disk).to_lowercase(),
        )
    });
}

fn is_about_a_disk(kind: AlertKind) -> bool {
    match kind {
        AlertKind::DiskHealth | AlertKind::DiskMissing | AlertKind::DiskConnection => true,
        AlertKind::HealthStale => false,
    }
}

/// The banner for administrators while some alert needs attention.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attention {
    pub message: String,
    pub tone: Tone,
}

pub fn attention(alerts: &[ServerAlert]) -> Option<Attention> {
    let pressing: Vec<&ServerAlert> = alerts
        .iter()
        .filter(|alert| alert.needs_attention())
        .collect();
    let worst = pressing.iter().map(|alert| alert.level).max()?;
    let message = if pressing.iter().all(|alert| is_about_a_disk(alert.kind)) {
        let mut disks: Vec<&str> = pressing
            .iter()
            .map(|alert| alert.subject.as_str())
            .collect();
        disks.sort_unstable();
        disks.dedup();
        match disks.len() {
            1 => "1 disk needs attention".to_owned(),
            many => format!("{many} disks need attention"),
        }
    } else {
        match pressing.len() {
            1 => "1 server alert needs attention".to_owned(),
            many => format!("{many} server alerts need attention"),
        }
    };
    Some(Attention {
        message,
        tone: alert_tone(worst),
    })
}

/// When an alert was first and last seen, and whether someone acknowledged it.
pub fn alert_times(alert: &ServerAlert, now: OffsetDateTime) -> String {
    let seen = format!(
        "First seen {}{SEPARATOR}last seen {}",
        ago(alert.first_seen, now),
        ago(alert.last_seen, now)
    );
    match alert.acknowledged_at {
        Some(at) => format!("{seen}{SEPARATOR}acknowledged {}", ago(at, now)),
        None => seen,
    }
}

pub fn open_alerts_text(count: usize) -> String {
    match count {
        0 => "No open alerts.".to_owned(),
        1 => "1 open alert.".to_owned(),
        many => format!("{many} open alerts, the most serious first."),
    }
}

/// What sending a test notification through one channel did.
pub fn channel_outcome(result: &ChannelResult) -> (Tone, String) {
    match &result.error {
        None => (Tone::Success, format!("{}: sent", result.channel)),
        Some(error) => (Tone::Danger, format!("{}: failed: {error}", result.channel)),
    }
}

#[cfg(test)]
mod tests {
    use protocol::{Finding, UserId};
    use time::macros::datetime;
    use uuid::Uuid;

    use super::*;

    const NOW: OffsetDateTime = datetime!(2026-12-02 12:00 UTC);

    fn disk(model: &str, health: DiskHealth, roles: Vec<DiskRole>) -> Disk {
        Disk {
            id: Uuid::nil(),
            host: "pi".to_owned(),
            kind: protocol::DiskKind::AtaHdd,
            model: Some(model.to_owned()),
            serial: None,
            firmware: None,
            capacity_bytes: Some(4_000_787_030_016),
            roles,
            device: Some("/dev/sda".to_owned()),
            health,
            findings: Vec::<Finding>::new(),
            reading: DiskReading::Ok,
            reading_message: None,
            power_on_hours: None,
            temperature_c: None,
            first_seen: NOW,
            last_seen: NOW,
            retired_at: None,
        }
    }

    fn alert(kind: AlertKind, subject: &str, level: AlertLevel) -> ServerAlert {
        ServerAlert {
            id: Uuid::nil(),
            kind,
            subject: subject.to_owned(),
            level,
            message: String::new(),
            first_seen: NOW - Duration::days(3),
            last_seen: NOW - Duration::hours(2),
            acknowledged_at: None,
            acknowledged_by: None,
        }
    }

    fn collector(hours_ago: i64) -> DiskCollector {
        DiskCollector {
            host: "pi".to_owned(),
            collected_at: NOW - Duration::hours(hours_ago),
            collector_version: "0.16.0".to_owned(),
            smartctl_version: Some("7.3".to_owned()),
        }
    }

    #[test]
    fn capacities_read_like_the_label_on_the_disk() {
        assert_eq!(decimal_capacity(4_000_787_030_016), "4 TB");
        assert_eq!(decimal_capacity(500_107_862_016), "500 GB");
        assert_eq!(decimal_capacity(1_920_383_410_176), "1.92 TB");
        assert_eq!(decimal_capacity(31_914_983_424), "31.9 GB");
    }

    #[test]
    fn the_title_names_the_model_and_its_capacity() {
        let disk = disk("WDC WD40EFRX", DiskHealth::Ok, Vec::new());
        assert_eq!(disk_title(&disk), "WDC WD40EFRX · 4 TB");
    }

    #[test]
    fn a_disk_without_a_model_is_named_by_its_device() {
        let mut disk = disk("", DiskHealth::Ok, Vec::new());
        disk.model = None;
        disk.capacity_bytes = None;
        assert_eq!(disk_title(&disk), "/dev/sda");
    }

    #[test]
    fn roles_are_joined_in_plain_words() {
        assert_eq!(
            roles_text(&[DiskRole::Data, DiskRole::Database]),
            "Data · Database"
        );
    }

    #[test]
    fn a_disk_without_a_role_says_home_space_does_not_use_it() {
        assert_eq!(roles_text(&[]), NO_ROLE);
    }

    #[test]
    fn a_young_disk_counts_power_on_time_in_hours_or_days() {
        assert_eq!(power_on_text(1), "Powered on for 1 hour");
        assert_eq!(power_on_text(30), "Powered on for 30 hours");
        assert_eq!(power_on_text(24 * 20), "Powered on for 20 days");
    }

    #[test]
    fn an_old_disk_counts_power_on_time_in_years_and_months() {
        assert_eq!(power_on_text(24 * 100), "Powered on for 3 months");
        assert_eq!(
            power_on_text(24 * (3 * 365 + 65)),
            "Powered on for 3 years 2 months"
        );
        assert_eq!(power_on_text(24 * 365), "Powered on for 1 year");
    }

    #[test]
    fn details_list_roles_device_power_on_time_and_temperature() {
        let mut disk = disk("WD", DiskHealth::Ok, vec![DiskRole::Data]);
        disk.power_on_hours = Some(30);
        disk.temperature_c = Some(41);
        assert_eq!(
            disk_details(&disk),
            "Data · /dev/sda · Powered on for 30 hours · 41 °C"
        );
    }

    #[test]
    fn a_disk_read_normally_has_no_note() {
        assert_eq!(reading_note(&disk("WD", DiskHealth::Ok, Vec::new())), None);
    }

    #[test]
    fn a_sleeping_disk_says_its_health_is_older() {
        let mut disk = disk("WD", DiskHealth::Ok, Vec::new());
        disk.reading = DiskReading::Standby;
        assert!(
            reading_note(&disk)
                .expect("note")
                .starts_with("Asleep at the last check")
        );
    }

    #[test]
    fn an_unsupported_bridge_quotes_smartctl() {
        let mut disk = disk("WD", DiskHealth::Unknown, Vec::new());
        disk.reading = DiskReading::Unsupported;
        disk.reading_message = Some("Unknown USB bridge [0x152d:0x0578]".to_owned());
        assert_eq!(
            reading_note(&disk).as_deref(),
            Some(
                "Not monitored: the disk or its USB bridge does not answer SMART commands: Unknown USB bridge [0x152d:0x0578]"
            )
        );
    }

    #[test]
    fn a_failed_check_without_a_message_ends_the_sentence() {
        let mut disk = disk("WD", DiskHealth::Unknown, Vec::new());
        disk.reading = DiskReading::Error;
        assert_eq!(
            reading_note(&disk).as_deref(),
            Some("The last check failed.")
        );
    }

    #[test]
    fn a_server_without_the_collector_says_how_to_set_it_up() {
        assert_eq!(
            collector_text(CollectorState::NotSetUp, None, NOW),
            NOT_SET_UP
        );
    }

    #[test]
    fn a_current_collector_says_when_it_last_checked() {
        assert_eq!(
            collector_text(CollectorState::Current, Some(&collector(3)), NOW),
            "Checked 3 hours ago on pi."
        );
    }

    #[test]
    fn a_stale_collector_warns_that_reports_stopped() {
        let text = collector_text(CollectorState::Stale, Some(&collector(26)), NOW);
        assert!(text.starts_with("Reports stopped arriving: the last one came 1 day ago from pi."));
        assert_eq!(collector_tone(CollectorState::Stale), Tone::Warning);
    }

    #[test]
    fn a_collector_without_a_report_is_waiting() {
        assert_eq!(
            collector_text(CollectorState::Waiting, None, NOW),
            "Set up. Waiting for the first report from the collector."
        );
    }

    #[test]
    fn disks_are_sorted_worst_first_then_used_ones_then_by_name() {
        let mut disks = vec![
            disk("b", DiskHealth::Ok, vec![DiskRole::Data]),
            disk("spare", DiskHealth::Ok, Vec::new()),
            disk("a", DiskHealth::Ok, vec![DiskRole::Data]),
            disk("old", DiskHealth::Replace, Vec::new()),
        ];
        worst_first(&mut disks);
        let models: Vec<_> = disks
            .iter()
            .filter_map(|disk| disk.model.as_deref())
            .collect();
        assert_eq!(models, ["old", "a", "b", "spare"]);
    }

    #[test]
    fn alerts_for_one_disk_count_as_one_disk_needing_attention() {
        let alerts = [
            alert(AlertKind::DiskHealth, "disk-1", AlertLevel::Replace),
            alert(AlertKind::DiskConnection, "disk-1", AlertLevel::Failing),
        ];
        assert_eq!(
            attention(&alerts),
            Some(Attention {
                message: "1 disk needs attention".to_owned(),
                tone: Tone::Danger,
            })
        );
    }

    #[test]
    fn alerts_not_about_disks_are_counted_as_server_alerts() {
        let alerts = [
            alert(AlertKind::DiskHealth, "disk-1", AlertLevel::Replace),
            alert(AlertKind::HealthStale, "collector", AlertLevel::Replace),
        ];
        assert_eq!(
            attention(&alerts)
                .map(|attention| attention.message)
                .as_deref(),
            Some("2 server alerts need attention")
        );
    }

    #[test]
    fn watch_and_acknowledged_alerts_raise_no_banner() {
        let mut acknowledged = alert(AlertKind::DiskHealth, "disk-1", AlertLevel::Failing);
        acknowledged.acknowledged_at = Some(NOW);
        acknowledged.acknowledged_by = Some(UserId(Uuid::nil()));
        let watch = alert(AlertKind::DiskHealth, "disk-2", AlertLevel::Watch);
        assert_eq!(attention(&[acknowledged, watch]), None);
    }

    #[test]
    fn alert_times_say_when_it_was_first_and_last_seen() {
        let alert = alert(AlertKind::DiskHealth, "disk-1", AlertLevel::Watch);
        assert_eq!(
            alert_times(&alert, NOW),
            "First seen 3 days ago · last seen 2 hours ago"
        );
    }

    #[test]
    fn the_number_of_open_alerts_reads_naturally() {
        assert_eq!(open_alerts_text(0), "No open alerts.");
        assert_eq!(open_alerts_text(1), "1 open alert.");
        assert_eq!(
            open_alerts_text(3),
            "3 open alerts, the most serious first."
        );
    }

    #[test]
    fn a_failed_channel_names_its_error() {
        let failed = ChannelResult {
            channel: "webhook".to_owned(),
            error: Some("connection refused".to_owned()),
        };
        assert_eq!(
            channel_outcome(&failed),
            (
                Tone::Danger,
                "webhook: failed: connection refused".to_owned()
            )
        );
    }

    #[test]
    fn worse_health_reads_more_alarming() {
        assert_eq!(health_tone(DiskHealth::Ok), Tone::Success);
        assert_eq!(health_tone(DiskHealth::Watch), Tone::Warning);
        assert_eq!(health_label(DiskHealth::Replace), "Replace soon");
        assert_eq!(health_tone(DiskHealth::Failing), Tone::Danger);
    }
}
