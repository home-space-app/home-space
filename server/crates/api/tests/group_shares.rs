mod common;

use axum::{
    body::Body,
    http::{Method, StatusCode},
};
use db::{Db, GroupId, TenantId};
use serde_json::{Value, json};

use common::{Response, TestApp, setup, setup_two_tenants};

fn id_of(response: &Response) -> String {
    response.json()["id"].as_str().expect("id").to_owned()
}

async fn group(app: &TestApp, name: &str, members: &[&str]) -> GroupId {
    let group = app
        .db
        .create_group(TenantId::DEFAULT, name)
        .await
        .expect("group")
        .id;
    for member in members {
        let member = app.user_id(member).await;
        app.db
            .add_group_member(TenantId::DEFAULT, group, member)
            .await
            .expect("member");
    }
    group
}

async fn report(app: &TestApp, token: &str) -> String {
    let response = app.upload(token, "name=report.txt", "text").await;
    assert_eq!(response.status, StatusCode::CREATED);
    id_of(&response)
}

async fn share(app: &TestApp, token: &str, body: Value) -> Response {
    app.json(Method::POST, "/api/v1/shares", Some(token), body)
        .await
}

async fn change(app: &TestApp, token: &str, id: &str, body: Value) -> Response {
    app.json(
        Method::PATCH,
        &format!("/api/v1/shares/{id}"),
        Some(token),
        body,
    )
    .await
}

#[db::test]
async fn every_user_lists_the_groups_by_name_without_their_members(db: Db) {
    let app = setup(db).await;
    let alice = app.user_token("alice").await;
    let family = group(&app, "Family", &["alice"]).await;
    let club = group(&app, "book club", &[]).await;

    let response = app.get("/api/v1/groups", &alice).await;

    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(
        response.json(),
        json!([{ "id": club, "name": "book club" }, { "id": family, "name": "Family" }])
    );
    let anonymous = app
        .send(Method::GET, "/api/v1/groups", None, Body::empty(), None)
        .await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
}

#[db::test]
async fn a_share_with_a_group_has_no_link_and_is_read_by_its_members_only(db: Db) {
    let app = setup(db).await;
    let alice = app.user_token("alice").await;
    let bob = app.user_token("bob").await;
    let carol = app.user_token("carol").await;
    let family = group(&app, "Family", &["alice", "bob"]).await;
    let report = report(&app, &alice).await;

    let created = share(
        &app,
        &alice,
        json!({ "node_ids": [report], "groups": [family, family] }),
    )
    .await;

    assert_eq!(created.status, StatusCode::CREATED);
    let body = created.json();
    assert!(body.get("token").is_none());
    assert!(body.get("recipients").is_none());
    let groups = body["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0]["group"],
        json!({ "id": family, "name": "Family" })
    );
    assert_eq!(groups[0]["permission"], "read");
    assert!(groups[0]["added_at"].is_string());

    let id = id_of(&created);
    let content = format!("/api/v1/shared/{id}/files/{report}/content");
    assert_eq!(app.get("/api/v1/shared", &bob).await.json()[0]["id"], id);
    assert_eq!(app.get(&content, &bob).await.body, b"text");
    for outsider in [&alice, &carol] {
        assert_eq!(app.get("/api/v1/shared", outsider).await.json(), json!([]));
        assert_eq!(
            app.get(&content, outsider).await.status,
            StatusCode::NOT_FOUND
        );
    }

    let bob_id = app.user_id("bob").await;
    app.db
        .remove_group_member(TenantId::DEFAULT, family, bob_id)
        .await
        .expect("leave");
    assert_eq!(app.get(&content, &bob).await.status, StatusCode::NOT_FOUND);
}

#[db::test]
async fn the_owner_changes_users_and_groups_apart(db: Db) {
    let app = setup(db).await;
    let alice = app.user_token("alice").await;
    app.user_token("bob").await;
    let bob = app.user_id("bob").await;
    let family = group(&app, "Family", &[]).await;
    let report = report(&app, &alice).await;
    let created = share(
        &app,
        &alice,
        json!({ "node_ids": [report], "recipients": [bob] }),
    )
    .await;
    let id = id_of(&created);

    let both = change(&app, &alice, &id, json!({ "groups": [family] }))
        .await
        .json();
    assert_eq!(both["recipients"][0]["user"]["username"], "bob");
    assert_eq!(both["groups"][0]["group"]["name"], "Family");

    let only_group = change(&app, &alice, &id, json!({ "recipients": [] })).await;
    assert_eq!(only_group.status, StatusCode::OK);
    assert!(only_group.json().get("recipients").is_none());

    let nobody = change(&app, &alice, &id, json!({ "groups": [] })).await;
    assert_eq!(nobody.status, StatusCode::UNPROCESSABLE_ENTITY);
    let nobody = change(&app, &alice, &id, json!({ "recipients": [], "groups": [] })).await;
    assert_eq!(nobody.status, StatusCode::UNPROCESSABLE_ENTITY);

    let only_user = change(
        &app,
        &alice,
        &id,
        json!({ "recipients": [bob], "groups": [] }),
    )
    .await;
    assert_eq!(only_user.status, StatusCode::OK);
    assert!(only_user.json().get("groups").is_none());
}

#[db::test]
async fn a_share_whose_group_was_deleted_stays_with_its_owner(db: Db) {
    let app = setup(db).await;
    let alice = app.user_token("alice").await;
    let bob = app.user_token("bob").await;
    let family = group(&app, "Family", &["bob"]).await;
    let report = report(&app, &alice).await;
    let created = share(
        &app,
        &alice,
        json!({ "node_ids": [report], "groups": [family] }),
    )
    .await;
    let id = id_of(&created);

    app.db
        .delete_group(TenantId::DEFAULT, family)
        .await
        .expect("delete");

    assert_eq!(app.get("/api/v1/shared", &bob).await.json(), json!([]));
    let shares = app.get("/api/v1/shares", &alice).await.json();
    assert_eq!(shares[0]["id"], id);
    assert!(shares[0].get("token").is_none());
    let renewed = change(&app, &alice, &id, json!({ "expires_at": null })).await;
    assert_eq!(renewed.status, StatusCode::OK);
}

#[db::test]
async fn a_link_is_not_given_groups_and_a_group_share_no_password(db: Db) {
    let app = setup(db).await;
    let alice = app.user_token("alice").await;
    let family = group(&app, "Family", &[]).await;
    let report = report(&app, &alice).await;
    let link = share(&app, &alice, json!({ "node_ids": [report] })).await;

    let given = change(&app, &alice, &id_of(&link), json!({ "groups": [family] })).await;
    let locked = share(
        &app,
        &alice,
        json!({ "node_ids": [report], "groups": [family], "password": "long enough" }),
    )
    .await;

    assert_eq!(given.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(locked.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[db::test]
async fn another_tenants_groups_are_neither_listed_nor_shared_with(db: Db) {
    let (a, b) = setup_two_tenants(db).await;
    let bob = b.user_token("bob").await;
    let foreign = group(&a, "Family", &[]).await;
    let report = report(&b, &bob).await;

    let listed = b.get("/api/v1/groups", &bob).await;
    let refused = share(
        &b,
        &bob,
        json!({ "node_ids": [report], "groups": [foreign] }),
    )
    .await;

    assert_eq!(listed.json(), json!([]));
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
}
