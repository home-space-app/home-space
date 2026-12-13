use std::path::Path;

use time::{Duration, OffsetDateTime};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

use db::{Db, TenantId, UserId};
use disk_health::{CollectedDisk, CollectorReport, REPORT_FILE, REPORT_FORMAT};
use notifications::Hub;
use protocol::{AlertKind, AlertLevel, CollectorState, DiskHealth, DiskReading, DiskRole, Event};

use super::*;

const HEALTHY: &str = include_str!("../../disk-health/tests/fixtures/sata_hdd_healthy.json");
const FAILING: &str = include_str!("../../disk-health/tests/fixtures/sata_hdd_failing.json");
const IDENTITY: &str = "wwn:5000c500a1b2c3d4";
const FAILING_EXIT: i32 = 216;

fn monitor(db: &Db, hub: &Hub, drop_dir: &Path, webhook: Option<WebhookConfig>) -> Monitor {
    Monitor::new(
        db.clone(),
        hub.clone(),
        MonitorConfig {
            drop_dir: drop_dir.to_path_buf(),
            webhook,
        },
    )
}

fn checked(fixture: &str, exit: i32, roles: &[DiskRole]) -> CollectedDisk {
    CollectedDisk {
        identity: IDENTITY.to_owned(),
        device: "/dev/sda".to_owned(),
        roles: roles.to_vec(),
        status: DiskReading::Ok,
        message: None,
        smartctl_exit: Some(exit),
        smartctl: Some(serde_json::from_str(fixture).expect("fixture")),
    }
}

fn healthy() -> CollectedDisk {
    checked(HEALTHY, 0, &[DiskRole::Data])
}

fn failing() -> CollectedDisk {
    checked(FAILING, FAILING_EXIT, &[DiskRole::Data])
}

fn without_data(status: DiskReading) -> CollectedDisk {
    CollectedDisk {
        status,
        smartctl_exit: None,
        smartctl: None,
        message: Some("Unknown USB bridge".to_owned()),
        ..healthy()
    }
}

fn report(collected_at: OffsetDateTime, disks: Vec<CollectedDisk>) -> CollectorReport {
    CollectorReport {
        format: REPORT_FORMAT,
        collected_at,
        host: "pi".to_owned(),
        collector_version: "0.0.0-test".to_owned(),
        smartctl_version: Some("7.4".to_owned()),
        disks,
    }
}

async fn admin(db: &Db) -> UserId {
    let user = db
        .create_user(TenantId::DEFAULT, "admin", "hash")
        .await
        .expect("user");
    db.set_admin(user.id, true).await.expect("admin");
    user.id
}

async fn open_kinds(monitor: &Monitor) -> Vec<(AlertKind, AlertLevel)> {
    let alerts = monitor.alerts().await.expect("alerts");
    alerts
        .iter()
        .map(|alert| (alert.kind, alert.level))
        .collect()
}

#[db::test]
async fn a_report_stores_its_disks_and_the_collector(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let now = OffsetDateTime::now_utc();
    assert!(
        monitor
            .ingest(&report(now, vec![healthy()]), now)
            .await
            .expect("ingest")
    );
    let overview = monitor.overview(now).await.expect("overview");
    assert_eq!(overview.state, CollectorState::Current);
    assert_eq!(overview.disks.len(), 1);
    assert_eq!(overview.disks[0].health, DiskHealth::Ok);
    assert_eq!(overview.collector.expect("collector").host, "pi");
    assert!(open_kinds(&monitor).await.is_empty());
}

#[db::test]
async fn the_same_report_read_twice_is_taken_once(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let now = OffsetDateTime::now_utc();
    let checked = report(now, vec![healthy()]);
    monitor.ingest(&checked, now).await.expect("first");
    assert!(!monitor.ingest(&checked, now).await.expect("again"));
}

#[db::test]
async fn a_failing_disk_raises_an_alert_and_tells_the_admins(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let hub = Hub::new();
    let admin = admin(&db).await;
    let mut events = hub.subscribe(admin);
    let monitor = monitor(&db, &hub, dir.path(), None);
    let now = OffsetDateTime::now_utc();
    monitor
        .ingest(&report(now, vec![failing()]), now)
        .await
        .expect("ingest");
    assert_eq!(
        open_kinds(&monitor).await,
        [(AlertKind::DiskHealth, AlertLevel::Failing)]
    );
    assert_eq!(
        events.try_recv().expect("event"),
        Event::ServerAlertsChanged
    );
    let summary = monitor.summary(now).await.expect("summary");
    assert_eq!(summary.worst, Some(DiskHealth::Failing));
}

#[db::test]
async fn a_disk_that_recovers_resolves_its_alert(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let now = OffsetDateTime::now_utc();
    monitor
        .ingest(&report(now - Duration::hours(6), vec![failing()]), now)
        .await
        .expect("failing");
    monitor
        .ingest(&report(now, vec![healthy()]), now)
        .await
        .expect("healthy");
    assert!(open_kinds(&monitor).await.is_empty());
}

#[db::test]
async fn a_sleeping_disk_keeps_what_its_last_check_found(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let now = OffsetDateTime::now_utc();
    monitor
        .ingest(&report(now - Duration::hours(6), vec![failing()]), now)
        .await
        .expect("failing");
    monitor
        .ingest(&report(now, vec![without_data(DiskReading::Standby)]), now)
        .await
        .expect("asleep");
    let disk = &monitor.overview(now).await.expect("overview").disks[0];
    assert_eq!(disk.health, DiskHealth::Failing);
    assert_eq!(disk.reading, DiskReading::Standby);
    assert_eq!(open_kinds(&monitor).await.len(), 1);
}

#[db::test]
async fn an_unsupported_disk_is_unknown_and_keeps_an_open_alert(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let now = OffsetDateTime::now_utc();
    monitor
        .ingest(&report(now - Duration::hours(6), vec![failing()]), now)
        .await
        .expect("failing");
    monitor
        .ingest(
            &report(now, vec![without_data(DiskReading::Unsupported)]),
            now,
        )
        .await
        .expect("unsupported");
    let disk = &monitor.overview(now).await.expect("overview").disks[0];
    assert_eq!(disk.health, DiskHealth::Unknown);
    assert_eq!(disk.reading_message.as_deref(), Some("Unknown USB bridge"));
    assert_eq!(open_kinds(&monitor).await.len(), 1);
}

#[db::test]
async fn a_used_disk_that_disappears_is_missing_until_marked_removed(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let now = OffsetDateTime::now_utc();
    monitor
        .ingest(&report(now - Duration::hours(6), vec![healthy()]), now)
        .await
        .expect("present");
    monitor
        .ingest(&report(now, Vec::new()), now)
        .await
        .expect("gone");
    assert_eq!(
        open_kinds(&monitor).await,
        [(AlertKind::DiskMissing, AlertLevel::Replace)]
    );
    let disk = monitor.overview(now).await.expect("overview").disks[0].id;
    monitor.set_retired(disk, true, now).await.expect("retire");
    assert!(open_kinds(&monitor).await.is_empty());
    assert!(
        monitor
            .overview(now)
            .await
            .expect("overview")
            .disks
            .is_empty()
    );
}

#[db::test]
async fn a_disk_without_a_role_is_never_missing(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let now = OffsetDateTime::now_utc();
    let spare = checked(HEALTHY, 0, &[]);
    monitor
        .ingest(&report(now - Duration::hours(6), vec![spare]), now)
        .await
        .expect("present");
    monitor
        .ingest(&report(now, Vec::new()), now)
        .await
        .expect("gone");
    assert!(open_kinds(&monitor).await.is_empty());
}

#[db::test]
async fn reports_that_stop_raise_a_stale_alert_until_the_next_one(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let start = OffsetDateTime::now_utc() - Duration::hours(14);
    monitor
        .ingest(&report(start, vec![healthy()]), start)
        .await
        .expect("first");
    let now = OffsetDateTime::now_utc();
    monitor.check(now).await.expect("check");
    assert_eq!(
        open_kinds(&monitor).await,
        [(AlertKind::HealthStale, AlertLevel::Replace)]
    );
    assert_eq!(
        monitor.overview(now).await.expect("overview").state,
        CollectorState::Stale
    );
    monitor
        .ingest(&report(now, vec![healthy()]), now)
        .await
        .expect("next");
    assert!(open_kinds(&monitor).await.is_empty());
}

#[db::test]
async fn without_the_drop_directory_disk_health_is_not_set_up(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let missing = dir.path().join("health");
    let monitor = monitor(&db, &Hub::new(), &missing, None);
    let now = OffsetDateTime::now_utc();
    assert_eq!(
        monitor.overview(now).await.expect("overview").state,
        CollectorState::NotSetUp
    );
    std::fs::create_dir(&missing).expect("create");
    assert_eq!(
        monitor.overview(now).await.expect("overview").state,
        CollectorState::Waiting
    );
}

#[db::test]
async fn the_drop_file_is_read_once_until_it_changes(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let now = OffsetDateTime::now_utc();
    let json = report(now, vec![healthy()]).to_json().expect("json");
    std::fs::write(dir.path().join(REPORT_FILE), json).expect("write");
    assert!(monitor.read_drop_file(now).await.expect("read"));
    assert!(!monitor.read_drop_file(now).await.expect("again"));
    assert_eq!(
        monitor.overview(now).await.expect("overview").disks.len(),
        1
    );
}

#[db::test]
async fn without_a_drop_file_nothing_is_read(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let now = OffsetDateTime::now_utc();
    assert!(!monitor.read_drop_file(now).await.expect("read"));
}

#[db::test]
async fn a_failing_disk_is_sent_to_the_webhook(db: Db) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().expect("dir");
    let webhook = WebhookConfig {
        url: server.uri(),
        format: WebhookFormat::Json,
    };
    let monitor = monitor(&db, &Hub::new(), dir.path(), Some(webhook));
    let now = OffsetDateTime::now_utc();
    monitor
        .ingest(&report(now, vec![failing()]), now)
        .await
        .expect("ingest");
}

#[db::test]
async fn acknowledging_records_the_admin(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let admin = admin(&db).await;
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let now = OffsetDateTime::now_utc();
    monitor
        .ingest(&report(now, vec![failing()]), now)
        .await
        .expect("ingest");
    let alert = monitor.alerts().await.expect("alerts")[0].id;
    let acknowledged = monitor
        .acknowledge(alert, admin, now)
        .await
        .expect("acknowledge");
    assert_eq!(acknowledged.acknowledged_by, Some(admin));
    assert!(!acknowledged.needs_attention());
}

#[db::test]
async fn acknowledging_an_unknown_alert_is_not_found(db: Db) {
    let dir = tempfile::tempdir().expect("dir");
    let admin = admin(&db).await;
    let monitor = monitor(&db, &Hub::new(), dir.path(), None);
    let missing = uuid::Uuid::now_v7();
    let outcome = monitor
        .acknowledge(missing, admin, OffsetDateTime::now_utc())
        .await;
    assert!(matches!(outcome, Err(MonitorError::NotFound)));
}
