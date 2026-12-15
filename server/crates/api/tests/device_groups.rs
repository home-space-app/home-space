mod common;

use axum::{
    body::Body,
    http::{Method, StatusCode},
};
use db::{Db, TenantId};
use serde_json::{Value, json};
use tokio::sync::broadcast::{Receiver, error::TryRecvError};
use uuid::Uuid;

use common::{TestApp, setup};
use protocol::Event;

const DEVICES: &str = "/api/v1/devices";
const GROUPS: &str = "/api/v1/admin/groups";

async fn set_visibility(app: &TestApp, token: &str, device: Uuid, body: Value) -> StatusCode {
    app.json(
        Method::PUT,
        &format!("{DEVICES}/{device}/visibility"),
        Some(token),
        body,
    )
    .await
    .status
}

async fn send_status(app: &TestApp, token: &str, to: &str, device: Uuid) -> StatusCode {
    app.json(
        Method::POST,
        "/api/v1/transfers",
        Some(token),
        json!({
            "recipient_id": app.user_id(to).await,
            "recipient_device": device,
            "items": [{ "path": "a.txt", "kind": "file", "size": 1 }],
        }),
    )
    .await
    .status
}

async fn admin(app: &TestApp) -> String {
    let token = app.user_token("root").await;
    let id = app.user_id("root").await;
    app.db.set_admin(id, true).await.expect("admin");
    token
}

async fn change_group(app: &TestApp, admin: &str, method: Method, path: &str) {
    let response = app
        .send(
            method,
            &format!("{GROUPS}/{path}"),
            Some(admin),
            Body::empty(),
            None,
        )
        .await;
    assert!(response.status.is_success());
}

fn devices_changed(events: &mut Receiver<Event>) -> bool {
    let mut changed = false;
    loop {
        match events.try_recv() {
            Ok(event) => changed |= event == Event::DevicesChanged,
            Err(TryRecvError::Empty) => return changed,
            Err(err) => panic!("{err}"),
        }
    }
}

#[db::test]
async fn a_device_shown_to_a_group_takes_files_from_its_members_only(db: Db) {
    let app = setup(db).await;
    let admin = admin(&app).await;
    let laptop = Uuid::now_v7();
    let alice = app.sign_in_from("alice", laptop, "Laptop").await;
    let bob = app.user_token("bob").await;
    let carol = app.user_token("carol").await;
    let (bob_id, carol_id) = (app.user_id("bob").await, app.user_id("carol").await);
    let created = app
        .json(
            Method::POST,
            GROUPS,
            Some(&admin),
            json!({ "name": "Family" }),
        )
        .await;
    let family = created.json()["id"].as_str().expect("id").to_owned();
    change_group(
        &app,
        &admin,
        Method::PUT,
        &format!("{family}/members/{bob_id}"),
    )
    .await;
    let mut alice_hears = app.state.hub.subscribe(app.user_id("alice").await);
    let mut bob_hears = app.state.hub.subscribe(bob_id);
    let mut carol_hears = app.state.hub.subscribe(carol_id);

    let shown = json!({ "visibility": "users", "groups": [family] });
    assert_eq!(
        set_visibility(&app, &alice, laptop, shown).await,
        StatusCode::NO_CONTENT
    );
    assert!(devices_changed(&mut alice_hears));
    assert!(devices_changed(&mut bob_hears));
    assert!(!devices_changed(&mut carol_hears));
    let listed = app.get(DEVICES, &alice).await.json();
    assert_eq!(
        listed[0]["visible_to_groups"],
        json!([{ "id": family, "name": "Family" }])
    );
    assert!(listed[0].get("visible_to").is_none());
    assert_eq!(
        send_status(&app, &bob, "alice", laptop).await,
        StatusCode::CREATED
    );
    assert_eq!(
        send_status(&app, &carol, "alice", laptop).await,
        StatusCode::FORBIDDEN
    );

    change_group(
        &app,
        &admin,
        Method::PUT,
        &format!("{family}/members/{carol_id}"),
    )
    .await;
    assert!(devices_changed(&mut carol_hears));
    assert_eq!(
        send_status(&app, &carol, "alice", laptop).await,
        StatusCode::CREATED
    );

    change_group(
        &app,
        &admin,
        Method::DELETE,
        &format!("{family}/members/{bob_id}"),
    )
    .await;
    assert!(devices_changed(&mut bob_hears));
    assert_eq!(
        send_status(&app, &bob, "alice", laptop).await,
        StatusCode::FORBIDDEN
    );

    devices_changed(&mut alice_hears);
    change_group(&app, &admin, Method::DELETE, &family).await;
    assert!(devices_changed(&mut alice_hears));
    assert!(devices_changed(&mut carol_hears));
    assert_eq!(
        send_status(&app, &carol, "alice", laptop).await,
        StatusCode::FORBIDDEN
    );
}

#[db::test]
async fn a_client_that_does_not_know_groups_leaves_them_as_they_are(db: Db) {
    let app = setup(db).await;
    let laptop = Uuid::now_v7();
    let alice = app.sign_in_from("alice", laptop, "Laptop").await;
    app.user_token("bob").await;
    let bob = app.user_id("bob").await;
    let family = app
        .db
        .create_group(TenantId::DEFAULT, "Family")
        .await
        .expect("group")
        .id;

    for body in [
        json!({ "visibility": "users", "groups": [family] }),
        json!({ "visibility": "users", "users": [bob] }),
    ] {
        let status = set_visibility(&app, &alice, laptop, body).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    let listed = app.get(DEVICES, &alice).await.json();
    assert_eq!(listed[0]["visible_to"][0]["username"], "bob");
    assert_eq!(listed[0]["visible_to_groups"][0]["name"], "Family");
}

#[db::test]
async fn a_device_cannot_be_shown_to_an_unknown_group(db: Db) {
    let app = setup(db).await;
    let laptop = Uuid::now_v7();
    let alice = app.sign_in_from("alice", laptop, "Laptop").await;

    let unknown = json!({ "visibility": "users", "groups": [Uuid::now_v7()] });

    assert_eq!(
        set_visibility(&app, &alice, laptop, unknown).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}
