mod common;

use axum::{body::Body, http::Method, http::StatusCode};
use serde_json::{Value, json};
use time::OffsetDateTime;

use db::Db;
use disk_health::{CollectedDisk, CollectorReport, REPORT_FORMAT};
use protocol::{DiskReading, DiskRole};

use common::{TestApp, setup, setup_two_tenants};

const FAILING: &str = include_str!("../../disk-health/tests/fixtures/sata_hdd_failing.json");
const FAILING_EXIT: i32 = 216;
const DISKS: &str = "/api/v1/admin/disks";
const ALERTS: &str = "/api/v1/admin/alerts";

fn failing_report() -> CollectorReport {
    CollectorReport {
        format: REPORT_FORMAT,
        collected_at: OffsetDateTime::now_utc(),
        host: "pi".to_owned(),
        collector_version: "0.0.0-test".to_owned(),
        smartctl_version: Some("7.4".to_owned()),
        disks: vec![CollectedDisk {
            identity: "wwn:5000c500a1b2c3d4".to_owned(),
            device: "/dev/sda".to_owned(),
            roles: vec![DiskRole::Data],
            status: DiskReading::Ok,
            message: None,
            smartctl_exit: Some(FAILING_EXIT),
            smartctl: Some(serde_json::from_str(FAILING).expect("fixture")),
        }],
    }
}

async fn admin_token(app: &TestApp, username: &str) -> String {
    let token = app.user_token(username).await;
    let id = app.user_id(username).await;
    app.db.set_admin(id, true).await.expect("admin");
    token
}

async fn with_failing_disk(app: &TestApp, token: &str) -> Value {
    app.state
        .monitor
        .ingest(&failing_report(), OffsetDateTime::now_utc())
        .await
        .expect("ingest");
    app.get(DISKS, token).await.json()["disks"][0].clone()
}

#[db::test]
async fn an_admin_sees_the_disks_the_collector_reported(db: Db) {
    let app = setup(db).await;
    let token = admin_token(&app, "alice").await;
    let disk = with_failing_disk(&app, &token).await;
    assert_eq!(disk["health"], "failing", "{disk}");
    assert_eq!(disk["roles"], json!(["data"]));
    let overview = app.get(DISKS, &token).await.json();
    assert_eq!(overview["state"], "current");
    assert_eq!(overview["collector"]["host"], "pi");
}

#[db::test]
async fn a_member_may_not_see_the_disks(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("bob").await;
    assert_eq!(app.get(DISKS, &token).await.status, StatusCode::FORBIDDEN);
    assert_eq!(app.get(ALERTS, &token).await.status, StatusCode::FORBIDDEN);
}

#[db::test]
async fn the_status_summarises_disk_health(db: Db) {
    let app = setup(db).await;
    let token = admin_token(&app, "alice").await;
    let status = app.get("/api/v1/admin/status", &token).await.json();
    assert_eq!(status["disk_health"]["state"], "not_set_up", "{status}");
    with_failing_disk(&app, &token).await;
    let status = app.get("/api/v1/admin/status", &token).await.json();
    assert_eq!(status["disk_health"]["worst"], "failing");
}

#[db::test]
async fn an_admin_acknowledges_an_alert(db: Db) {
    let app = setup(db).await;
    let token = admin_token(&app, "alice").await;
    with_failing_disk(&app, &token).await;
    let alerts = app.get(ALERTS, &token).await.json();
    assert_eq!(alerts[0]["kind"], "disk_health", "{alerts}");
    assert_eq!(alerts[0]["level"], "failing");
    let id = alerts[0]["id"].as_str().expect("id");
    let acknowledged = app
        .send(
            Method::POST,
            &format!("{ALERTS}/{id}/acknowledgement"),
            Some(&token),
            Body::empty(),
            None,
        )
        .await;
    assert_eq!(acknowledged.status, StatusCode::OK);
    let alice = app.user_id("alice").await;
    assert_eq!(acknowledged.json()["acknowledged_by"], json!(alice));
}

#[db::test]
async fn a_disk_marked_as_removed_leaves_the_list_and_its_alerts_resolve(db: Db) {
    let app = setup(db).await;
    let token = admin_token(&app, "alice").await;
    let disk = with_failing_disk(&app, &token).await;
    let path = format!("{DISKS}/{}", disk["id"].as_str().expect("id"));
    let removed = app
        .json(Method::PATCH, &path, Some(&token), json!({"retired": true}))
        .await;
    assert_eq!(removed.status, StatusCode::OK);
    assert!(removed.json()["retired_at"].is_string());
    assert_eq!(app.get(DISKS, &token).await.json()["disks"], json!([]));
    assert_eq!(app.get(ALERTS, &token).await.json(), json!([]));
}

#[db::test]
async fn the_smartctl_report_and_history_of_a_disk_are_kept(db: Db) {
    let app = setup(db).await;
    let token = admin_token(&app, "alice").await;
    let disk = with_failing_disk(&app, &token).await;
    let path = format!("{DISKS}/{}", disk["id"].as_str().expect("id"));
    let report = app.get(&format!("{path}/report"), &token).await.json();
    assert_eq!(report["smart_status"]["passed"], false);
    let samples = app.get(&format!("{path}/samples"), &token).await.json();
    assert_eq!(samples.as_array().map(Vec::len), Some(1), "{samples}");
}

#[db::test]
async fn an_unknown_disk_is_not_found(db: Db) {
    let app = setup(db).await;
    let token = admin_token(&app, "alice").await;
    let path = format!("{DISKS}/{}/report", uuid::Uuid::now_v7());
    assert_eq!(app.get(&path, &token).await.status, StatusCode::NOT_FOUND);
}

#[db::test]
async fn a_test_notification_without_a_channel_reaches_none(db: Db) {
    let app = setup(db).await;
    let token = admin_token(&app, "alice").await;
    let sent = app
        .send(
            Method::POST,
            &format!("{ALERTS}/test"),
            Some(&token),
            Body::empty(),
            None,
        )
        .await;
    assert_eq!(sent.status, StatusCode::OK);
    assert_eq!(sent.json()["channels"], json!([]));
}

#[db::test]
async fn a_hosted_sites_admin_does_not_see_the_operators_disks(db: Db) {
    let (_operator, hosted) = setup_two_tenants(db).await;
    let token = admin_token(&hosted, "bob").await;
    assert_eq!(
        hosted.get(DISKS, &token).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        hosted.get(ALERTS, &token).await.status,
        StatusCode::NOT_FOUND
    );
    let status = hosted.get("/api/v1/admin/status", &token).await.json();
    assert!(status["disk_health"].is_null(), "{status}");
}
