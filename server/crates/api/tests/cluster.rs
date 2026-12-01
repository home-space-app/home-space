mod common;

use axum::http::StatusCode;
use db::{Db, replication::Role};

use common::{TestApp, setup};

#[db::test]
async fn a_secondary_answers_client_requests_with_not_primary(db: Db) {
    let app: TestApp = setup(db).await;
    let token = app.user_token("alice").await;
    let secondary = app.with_role(Some(Role::Secondary));

    let refused = secondary.get("/api/v1/nodes", &token).await;
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.json()["type"], "/api/v1/problems/not-primary");
    assert_eq!(
        refused.headers.get("retry-after").map(|v| v.to_str().ok()),
        Some(Some("5"))
    );

    let health = secondary.get("/api/v1/health", "").await;
    assert_eq!(health.status, StatusCode::OK);
}

#[db::test]
async fn a_primary_and_a_standalone_server_answer_as_usual(db: Db) {
    let app: TestApp = setup(db).await;
    let token = app.user_token("alice").await;
    for role in [None, Some(Role::Primary)] {
        let answered = app.with_role(role).get("/api/v1/nodes", &token).await;
        assert_eq!(answered.status, StatusCode::OK);
    }
}

#[db::test]
async fn the_cluster_routes_refuse_requests_without_a_token(db: Db) {
    let app: TestApp = setup(db).await;
    let primary = app.with_role(Some(Role::Primary));
    let refused = primary.get("/internal/cluster/hello", "").await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
}
