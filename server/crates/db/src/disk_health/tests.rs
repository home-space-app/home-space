use time::Duration;

use protocol::FindingLevel;

use super::*;

const IDENTITY: &str = "wwn:5000c500a1b2c3d4";
const REPORT: &str = r#"{"model_name":"WDC WD40EFRX"}"#;

fn finding() -> Finding {
    Finding {
        level: FindingLevel::Watch,
        code: "reallocated_sectors".to_owned(),
        message: "8 reallocated sectors.".to_owned(),
    }
}

fn check<'a>(findings: &'a [Finding], at: OffsetDateTime) -> DiskCheck<'a> {
    DiskCheck {
        identity: IDENTITY,
        host: "pi",
        kind: DiskKind::AtaHdd,
        model: Some("WDC WD40EFRX"),
        serial: Some("WD-1"),
        firmware: Some("82.00A82"),
        capacity_bytes: Some(4_000_787_030_016),
        roles: &[DiskRole::Data, DiskRole::System],
        device: Some("/dev/sda"),
        health: DiskHealth::Watch,
        findings,
        reading: DiskReading::Ok,
        reading_message: None,
        power_on_hours: Some(12_000),
        temperature_c: Some(36),
        last_report: Some(REPORT),
        at,
    }
}

fn sample(taken_at: OffsetDateTime, reallocated: u64) -> DiskSample {
    DiskSample {
        taken_at,
        power_on_hours: Some(12_000),
        temperature_c: Some(36),
        reallocated: Some(reallocated),
        pending: Some(0),
        offline_uncorrectable: None,
        reported_uncorrect: None,
        crc_errors: Some(0),
        spin_retry: None,
        program_erase_failures: None,
        media_errors: None,
        error_log_entries: None,
        unsafe_shutdowns: None,
        percentage_used: Some(3),
        available_spare: None,
        bytes_written: Some(u64::MAX),
    }
}

#[db::test]
async fn a_check_is_stored_and_read_back(db: Db) {
    let findings = [finding()];
    let now = OffsetDateTime::now_utc();
    let id = db
        .save_disk_check(&check(&findings, now))
        .await
        .expect("save");
    let stored = db.disk(id).await.expect("read").expect("disk");
    assert_eq!(stored.identity, IDENTITY);
    assert_eq!(stored.disk.roles, vec![DiskRole::Data, DiskRole::System]);
    assert_eq!(stored.disk.findings, findings);
    assert_eq!(stored.disk.capacity_bytes, Some(4_000_787_030_016));
    assert_eq!(
        db.disk_report(id).await.expect("report").as_deref(),
        Some(REPORT)
    );
}

#[db::test]
async fn the_same_identity_keeps_its_id_and_first_sighting(db: Db) {
    let now = OffsetDateTime::now_utc();
    let first = db.save_disk_check(&check(&[], now)).await.expect("first");
    let later = now + Duration::hours(6);
    let again = DiskCheck {
        device: Some("/dev/sdb"),
        health: DiskHealth::Ok,
        last_report: None,
        ..check(&[], later)
    };
    let second = db.save_disk_check(&again).await.expect("second");
    assert_eq!(second, first);
    let stored = db.disk(first).await.expect("read").expect("disk").disk;
    assert_eq!(stored.device.as_deref(), Some("/dev/sdb"));
    assert_eq!(stored.first_seen.unix_timestamp(), now.unix_timestamp());
    assert_eq!(
        db.disk_report(first).await.expect("report").as_deref(),
        Some(REPORT),
        "a check without data keeps the last report"
    );
}

#[db::test]
async fn a_retired_disk_is_hidden_until_it_reports_again(db: Db) {
    let now = OffsetDateTime::now_utc();
    let id = db.save_disk_check(&check(&[], now)).await.expect("save");
    let retired = db
        .retire_disk(id, now)
        .await
        .expect("retire")
        .expect("disk");
    assert!(retired.disk.retired_at.is_some());
    assert!(db.disks().await.expect("disks").is_empty());
    db.save_disk_check(&check(&[], now + Duration::hours(6)))
        .await
        .expect("reports again");
    assert_eq!(db.disks().await.expect("disks").len(), 1);
}

#[db::test]
async fn retiring_an_unknown_disk_finds_nothing(db: Db) {
    let now = OffsetDateTime::now_utc();
    assert_eq!(
        db.retire_disk(Uuid::now_v7(), now).await.expect("retire"),
        None
    );
}

#[db::test]
async fn samples_come_back_oldest_first_from_since(db: Db) {
    let now = OffsetDateTime::now_utc();
    let id = db.save_disk_check(&check(&[], now)).await.expect("save");
    for (days_ago, reallocated) in [(1, 8), (10, 0), (3, 4)] {
        db.add_disk_sample(id, &sample(now - Duration::days(days_ago), reallocated))
            .await
            .expect("sample");
    }
    let samples = db
        .disk_samples(id, now - Duration::days(5))
        .await
        .expect("samples");
    let counts: Vec<_> = samples.iter().map(|sample| sample.reallocated).collect();
    assert_eq!(counts, [Some(4), Some(8)]);
    assert_eq!(samples[0].bytes_written, None, "too large to store");
}

#[db::test]
async fn the_same_report_read_twice_adds_one_sample(db: Db) {
    let now = OffsetDateTime::now_utc();
    let id = db.save_disk_check(&check(&[], now)).await.expect("save");
    db.add_disk_sample(id, &sample(now, 8))
        .await
        .expect("first");
    db.add_disk_sample(id, &sample(now, 8))
        .await
        .expect("again");
    let since = now - Duration::days(1);
    assert_eq!(db.disk_samples(id, since).await.expect("samples").len(), 1);
}

#[db::test]
async fn old_samples_are_thinned_to_one_a_day_then_deleted(db: Db) {
    let noon =
        OffsetDateTime::now_utc().replace_time(time::Time::from_hms(12, 0, 0).expect("noon"));
    let id = db.save_disk_check(&check(&[], noon)).await.expect("save");
    let old_day = noon - Duration::days(100);
    let ancient = noon - Duration::days(2000);
    for taken_at in [
        old_day,
        old_day + Duration::hours(6),
        noon - Duration::hours(6),
        noon,
        ancient,
    ] {
        db.add_disk_sample(id, &sample(taken_at, 0))
            .await
            .expect("sample");
    }
    let removed = db
        .thin_disk_samples(noon - Duration::days(90), noon - Duration::days(1095))
        .await
        .expect("thin");
    assert_eq!(removed, 2);
    let left = db
        .disk_samples(id, OffsetDateTime::UNIX_EPOCH)
        .await
        .expect("samples");
    let kept: Vec<_> = left
        .iter()
        .map(|sample| sample.taken_at.unix_timestamp())
        .collect();
    assert_eq!(
        kept,
        [
            old_day.unix_timestamp(),
            (noon - Duration::hours(6)).unix_timestamp(),
            noon.unix_timestamp()
        ]
    );
}

#[db::test]
async fn the_collector_keeps_only_its_last_report(db: Db) {
    let now = OffsetDateTime::now_utc();
    assert_eq!(db.disk_collector().await.expect("none"), None);
    let record = |version: &str| CollectorRecord {
        host: "pi".to_owned(),
        collected_at: now,
        received_at: now,
        collector_version: version.to_owned(),
        smartctl_version: Some("7.3".to_owned()),
    };
    db.save_disk_collector(&record("0.15.2"))
        .await
        .expect("first");
    db.save_disk_collector(&record("0.16.0"))
        .await
        .expect("second");
    let stored = db.disk_collector().await.expect("read").expect("record");
    assert_eq!(stored.collector_version, "0.16.0");
}
