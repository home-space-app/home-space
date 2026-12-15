mod common;

use axum::{
    body::Body,
    http::{Method, StatusCode},
};
use db::Db;
use serde_json::{Value, json};

use common::{TestApp, setup, setup_two_tenants};

const GROUPS: &str = "/api/v1/admin/groups";

async fn admin(app: &TestApp, username: &str) -> String {
    let token = app.user_token(username).await;
    let id = app.user_id(username).await;
    app.db.set_admin(id, true).await.expect("admin");
    token
}

async fn create_group(app: &TestApp, token: &str, name: &str) -> (StatusCode, Value) {
    let response = app
        .json(Method::POST, GROUPS, Some(token), json!({ "name": name }))
        .await;
    (response.status, response.json())
}

async fn new_group(app: &TestApp, token: &str, name: &str) -> String {
    let (status, body) = create_group(app, token, name).await;
    assert_eq!(status, StatusCode::CREATED);
    body["id"].as_str().expect("group id").to_owned()
}

async fn membership(
    app: &TestApp,
    method: Method,
    token: &str,
    group: &str,
    user: impl std::fmt::Display,
) -> (StatusCode, Value) {
    let response = app
        .send(
            method,
            &format!("{GROUPS}/{group}/members/{user}"),
            Some(token),
            Body::empty(),
            None,
        )
        .await;
    (response.status, response.json())
}

async fn list(app: &TestApp, token: &str) -> Vec<Value> {
    let response = app.get(GROUPS, token).await;
    assert_eq!(response.status, StatusCode::OK);
    response.json().as_array().expect("groups").clone()
}

fn member_names(group: &Value) -> Vec<&str> {
    group["members"]
        .as_array()
        .expect("members")
        .iter()
        .map(|member| member["username"].as_str().expect("username"))
        .collect()
}

#[db::test]
async fn only_administrators_manage_groups(db: Db) {
    let app = setup(db).await;
    let token = admin(&app, "sam").await;
    let group = new_group(&app, &token, "Family").await;
    let member = app.user_token("bob").await;
    let bob = app.user_id("bob").await;

    assert_eq!(app.get(GROUPS, &member).await.status, StatusCode::FORBIDDEN);
    assert_eq!(
        create_group(&app, &member, "Friends").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        membership(&app, Method::PUT, &member, &group, bob).await.0,
        StatusCode::FORBIDDEN
    );
    let removal = app
        .send(
            Method::DELETE,
            &format!("{GROUPS}/{group}"),
            Some(&member),
            Body::empty(),
            None,
        )
        .await;
    assert_eq!(removal.status, StatusCode::FORBIDDEN);
}

#[db::test]
async fn an_administrator_creates_groups_listed_by_name(db: Db) {
    let app = setup(db).await;
    let token = admin(&app, "sam").await;

    let (status, body) = create_group(&app, &token, " Family ").await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["name"], "Family");
    assert_eq!(body["members"], json!([]));
    new_group(&app, &token, "Book club").await;

    let names: Vec<_> = list(&app, &token)
        .await
        .iter()
        .map(|group| group["name"].clone())
        .collect();
    assert_eq!(names, ["Book club", "Family"]);
}

#[db::test]
async fn a_group_name_is_required_and_unique(db: Db) {
    let app = setup(db).await;
    let token = admin(&app, "sam").await;
    new_group(&app, &token, "Family").await;

    let (status, body) = create_group(&app, &token, "Family").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["errors"][0]["pointer"], "/name");

    let (status, body) = create_group(&app, &token, "   ").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["errors"][0]["pointer"], "/name");

    let (status, _) = create_group(&app, &token, &"x".repeat(65)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[db::test]
async fn users_are_assigned_to_and_unassigned_from_a_group(db: Db) {
    let app = setup(db).await;
    let token = admin(&app, "sam").await;
    let group = new_group(&app, &token, "Family").await;
    app.user_token("bob").await;
    app.user_token("anna").await;
    let bob = app.user_id("bob").await;
    let anna = app.user_id("anna").await;

    let (status, body) = membership(&app, Method::PUT, &token, &group, bob).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(member_names(&body), ["bob"]);
    membership(&app, Method::PUT, &token, &group, anna).await;
    let (status, body) = membership(&app, Method::PUT, &token, &group, bob).await;
    assert_eq!(status, StatusCode::OK, "assigning twice changes nothing");
    assert_eq!(member_names(&body), ["anna", "bob"]);

    let (status, body) = membership(&app, Method::DELETE, &token, &group, bob).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(member_names(&body), ["anna"]);
    let (status, _) = membership(&app, Method::DELETE, &token, &group, bob).await;
    assert_eq!(status, StatusCode::OK, "unassigning twice changes nothing");

    assert_eq!(member_names(&list(&app, &token).await[0]), ["anna"]);
}

#[db::test]
async fn unknown_groups_and_users_are_not_found(db: Db) {
    let app = setup(db).await;
    let token = admin(&app, "sam").await;
    let group = new_group(&app, &token, "Family").await;
    let sam = app.user_id("sam").await;
    let nobody = uuid::Uuid::now_v7();

    let (status, _) = membership(&app, Method::PUT, &token, &group, nobody).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = membership(&app, Method::PUT, &token, &nobody.to_string(), sam).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = membership(&app, Method::DELETE, &token, &nobody.to_string(), sam).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let removal = app
        .send(
            Method::DELETE,
            &format!("{GROUPS}/{nobody}"),
            Some(&token),
            Body::empty(),
            None,
        )
        .await;
    assert_eq!(removal.status, StatusCode::NOT_FOUND);
}

#[db::test]
async fn deleting_a_group_unassigns_its_members(db: Db) {
    let app = setup(db).await;
    let token = admin(&app, "sam").await;
    let family = new_group(&app, &token, "Family").await;
    let friends = new_group(&app, &token, "Friends").await;
    app.user_token("bob").await;
    let bob = app.user_id("bob").await;
    membership(&app, Method::PUT, &token, &family, bob).await;
    membership(&app, Method::PUT, &token, &friends, bob).await;

    let removal = app
        .send(
            Method::DELETE,
            &format!("{GROUPS}/{family}"),
            Some(&token),
            Body::empty(),
            None,
        )
        .await;
    assert_eq!(removal.status, StatusCode::NO_CONTENT);

    let groups = list(&app, &token).await;
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["name"], "Friends");
    assert_eq!(member_names(&groups[0]), ["bob"]);
    let recreated = new_group(&app, &token, "Family").await;
    assert_eq!(
        member_names(&list(&app, &token).await[0]),
        Vec::<&str>::new()
    );
    assert_ne!(recreated, family);
}

#[db::test]
async fn groups_stay_within_their_tenant(db: Db) {
    let (a, b) = setup_two_tenants(db).await;
    let admin_a = admin(&a, "sam").await;
    let admin_b = admin(&b, "sam").await;
    let group_a = new_group(&a, &admin_a, "Family").await;
    new_group(&b, &admin_b, "Family").await;
    b.user_token("bob").await;
    let bob_b = b.user_id("bob").await;

    assert_eq!(list(&a, &admin_a).await.len(), 1);
    let (status, _) = membership(&a, Method::PUT, &admin_a, &group_a, bob_b).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = membership(&b, Method::PUT, &admin_b, &group_a, bob_b).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
