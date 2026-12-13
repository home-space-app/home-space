use serde_json::json;
use time::macros::datetime;
use uuid::Uuid;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_json, method, path, query_param},
};

use api_client::Client;
use protocol::{AlertLevel, CollectorState, DiskHealth, paths};

const DISK_ID: Uuid = Uuid::from_u128(7);

fn disk_json() -> serde_json::Value {
    json!({
        "id": DISK_ID,
        "host": "pi",
        "kind": "ata_hdd",
        "model": "WDC WD40EFRX",
        "serial": "WD-1",
        "firmware": null,
        "capacity_bytes": 4_000_787_030_016_u64,
        "roles": ["data"],
        "device": "/dev/sda",
        "health": "watch",
        "findings": [],
        "reading": "ok",
        "reading_message": null,
        "power_on_hours": 1200,
        "temperature_c": 38,
        "first_seen": "2026-12-01T00:00:00Z",
        "last_seen": "2026-12-02T00:00:00Z",
    })
}

async fn signed_in(server: &MockServer) -> Client {
    Mock::given(method("POST"))
        .and(path(paths::LOGIN))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "access_token": "access", "refresh_token": "refresh", "expires_in": 900 }),
        ))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(paths::ME))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "username": "admin",
            "lost_and_found_id": "00000000-0000-0000-0000-0000000000f0",
        })))
        .mount(server)
        .await;
    let client = Client::new(server.uri());
    client.login("admin", "pw").await.expect("login");
    client
}

fn alert_json(acknowledged: bool) -> serde_json::Value {
    json!({
        "id": Uuid::from_u128(9),
        "kind": "disk_health",
        "subject": DISK_ID.to_string(),
        "level": "replace",
        "message": "The data disk has 24 reallocated sectors.",
        "first_seen": "2026-12-01T00:00:00Z",
        "last_seen": "2026-12-02T00:00:00Z",
        "acknowledged_at": acknowledged.then_some("2026-12-02T01:00:00Z"),
    })
}

#[tokio::test]
async fn the_disks_overview_is_read_from_the_admin_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(paths::ADMIN_DISKS))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "current",
            "collector": null,
            "disks": [disk_json()],
        })))
        .mount(&server)
        .await;

    let overview = signed_in(&server).await.disks().await.expect("disks");

    assert_eq!(overview.state, CollectorState::Current);
    assert_eq!(overview.disks[0].health, DiskHealth::Watch);
}

#[tokio::test]
async fn samples_are_asked_for_since_a_moment() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{}/{DISK_ID}/samples", paths::ADMIN_DISKS)))
        .and(query_param("since", "2026-12-01T00:00:00Z"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;

    let samples = signed_in(&server)
        .await
        .disk_samples(DISK_ID, Some(datetime!(2026-12-01 0:00 UTC)))
        .await
        .expect("samples");

    assert!(samples.is_empty());
}

#[tokio::test]
async fn the_report_is_smartctls_json_as_sent() {
    let server = MockServer::start().await;
    let report = json!({ "smartctl": { "version": [7, 3] }, "smart_status": { "passed": true } });
    Mock::given(method("GET"))
        .and(path(format!("{}/{DISK_ID}/report", paths::ADMIN_DISKS)))
        .respond_with(ResponseTemplate::new(200).set_body_json(report.clone()))
        .mount(&server)
        .await;

    let received = signed_in(&server)
        .await
        .disk_report(DISK_ID)
        .await
        .expect("report");

    assert_eq!(received, report);
}

#[tokio::test]
async fn retiring_a_disk_patches_it_as_retired() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path(format!("{}/{DISK_ID}", paths::ADMIN_DISKS)))
        .and(body_json(json!({ "retired": true })))
        .respond_with(ResponseTemplate::new(200).set_body_json(disk_json()))
        .expect(1)
        .mount(&server)
        .await;

    let disk = signed_in(&server)
        .await
        .retire_disk(DISK_ID)
        .await
        .expect("retire");

    assert_eq!(disk.id, DISK_ID);
}

#[tokio::test]
async fn acknowledging_an_alert_posts_its_acknowledgement() {
    let server = MockServer::start().await;
    let id = Uuid::from_u128(9);
    Mock::given(method("POST"))
        .and(path(format!(
            "{}/{id}/acknowledgement",
            paths::ADMIN_ALERTS
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(alert_json(true)))
        .expect(1)
        .mount(&server)
        .await;

    let alert = signed_in(&server)
        .await
        .acknowledge_alert(id)
        .await
        .expect("acknowledge");

    assert!(alert.acknowledged_at.is_some());
}

#[tokio::test]
async fn open_alerts_are_listed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(paths::ADMIN_ALERTS))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([alert_json(false)])))
        .mount(&server)
        .await;

    let alerts = signed_in(&server)
        .await
        .server_alerts()
        .await
        .expect("alerts");

    assert_eq!(alerts[0].level, AlertLevel::Replace);
    assert!(alerts[0].needs_attention());
}

#[tokio::test]
async fn a_test_notification_reports_each_channel() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(paths::ADMIN_ALERTS_TEST))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "channels": [{ "channel": "webhook", "error": null }],
        })))
        .expect(1)
        .mount(&server)
        .await;

    let result = signed_in(&server)
        .await
        .send_test_alert()
        .await
        .expect("test");

    assert_eq!(result.channels[0].channel, "webhook");
}
