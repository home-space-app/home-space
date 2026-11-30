mod common;

use axum::{
    body::Body,
    http::{Method, StatusCode},
};
use db::Db;

use common::{UPLOAD_CHUNK, setup};

const CAPABILITIES: &str = "/api/v1/capabilities";

#[db::test]
async fn capabilities_report_the_upload_chunk_size(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;

    let response = app.get(CAPABILITIES, &token).await;

    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.json()["upload_chunk_bytes"], UPLOAD_CHUNK);
    assert_eq!(response.json()["stream_tickets"], true);
}

#[db::test]
async fn capabilities_report_the_version_and_every_feature(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;

    let capabilities: protocol::Capabilities =
        serde_json::from_value(app.get(CAPABILITIES, &token).await.json()).expect("capabilities");

    assert_eq!(
        capabilities.version.as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(capabilities.features, protocol::features::ALL);
}

#[db::test]
async fn capabilities_need_a_session(db: Db) {
    let app = setup(db).await;

    let response = app
        .send(Method::GET, CAPABILITIES, None, Body::empty(), None)
        .await;

    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
}
