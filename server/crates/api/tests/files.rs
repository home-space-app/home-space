mod common;

use axum::{
    body::Body,
    http::{Method, StatusCode},
};
use db::Db;
use serde_json::{Value, json};

use common::setup;

fn id_of(response: &common::Response) -> String {
    response.json()["id"].as_str().expect("id").to_owned()
}

#[db::test]
async fn uploaded_file_downloads_with_same_content(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let created = app.upload(&token, "name=hello.txt", "hello world").await;
    assert_eq!(created.status, StatusCode::CREATED);

    let download = app
        .get(
            &format!("/api/v1/files/{}/content", id_of(&created)),
            &token,
        )
        .await;

    assert_eq!(download.body, b"hello world");
}

#[db::test]
async fn an_interrupted_download_of_ones_own_file_resumes(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let created = app.upload(&token, "name=hello.txt", "hello world").await;
    let uri = format!("/api/v1/files/{}/content", id_of(&created));

    let rest = app
        .send_with(
            Method::GET,
            &uri,
            Some(&token),
            Body::empty(),
            None,
            &[("range", "bytes=6-")],
        )
        .await;

    assert_eq!(rest.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(rest.body, b"world");
    assert_eq!(rest.headers["content-range"], "bytes 6-10/11");
}

#[db::test]
async fn a_stream_ticket_serves_every_range_a_player_asks_for(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let created = app.upload(&token, "name=clip.txt", "hello world").await;
    let id = id_of(&created);
    let ticket = app
        .json(
            Method::POST,
            "/api/v1/tickets",
            Some(&token),
            json!({ "scope": "stream", "node_id": id }),
        )
        .await;
    assert_eq!(ticket.json()["expires_in"], 3600);
    let ticket = ticket.json()["ticket"].as_str().expect("ticket").to_owned();
    let uri = format!("/api/v1/files/{id}/content?ticket={ticket}");

    let mut parts = Vec::new();
    for range in ["bytes=0-4", "bytes=6-"] {
        let part = app
            .send_with(
                Method::GET,
                &uri,
                None,
                Body::empty(),
                None,
                &[("range", range)],
            )
            .await;
        assert_eq!(part.status, StatusCode::PARTIAL_CONTENT);
        parts.push(part.body);
    }

    assert_eq!(parts, [b"hello".to_vec(), b"world".to_vec()]);
}

#[db::test]
async fn a_download_ticket_serves_one_request(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let created = app.upload(&token, "name=hello.txt", "hello world").await;
    let id = id_of(&created);
    let ticket = app
        .json(
            Method::POST,
            "/api/v1/tickets",
            Some(&token),
            json!({ "scope": "download", "node_id": id }),
        )
        .await;
    let ticket = ticket.json()["ticket"].as_str().expect("ticket").to_owned();
    let uri = format!("/api/v1/files/{id}/content?ticket={ticket}");

    let first = app.send(Method::GET, &uri, None, Body::empty(), None).await;
    let second = app.send(Method::GET, &uri, None, Body::empty(), None).await;

    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(second.status, StatusCode::UNAUTHORIZED);
}

#[db::test]
async fn declared_content_type_is_stored_as_mime(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;

    let image = app
        .upload_as(&token, "name=photo.bin", "x", "image/png")
        .await;
    let text = app.upload(&token, "name=notes.txt", "x").await;

    assert_eq!(image.json()["mime"], "image/png");
    assert_eq!(text.json()["mime"], "text/plain");
}

#[db::test]
async fn renaming_a_file_without_a_type_guesses_it_from_the_new_name(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let created = app.upload(&token, "name=notes", "hello").await;
    assert_eq!(created.json()["mime"], "application/octet-stream");

    let renamed = app
        .json(
            Method::PATCH,
            &format!("/api/v1/nodes/{}", id_of(&created)),
            Some(&token),
            json!({ "name": "notes.txt" }),
        )
        .await;

    assert_eq!(renamed.status, StatusCode::OK);
    assert_eq!(renamed.json()["mime"], "text/plain");
}

#[db::test]
async fn renaming_keeps_a_declared_type(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let created = app
        .upload_as(&token, "name=photo.bin", "x", "image/png")
        .await;

    let renamed = app
        .json(
            Method::PATCH,
            &format!("/api/v1/nodes/{}", id_of(&created)),
            Some(&token),
            json!({ "name": "photo.txt" }),
        )
        .await;

    assert_eq!(renamed.json()["mime"], "image/png");
}

#[db::test]
async fn uploading_the_same_content_again_sets_a_missing_type(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let first = app
        .upload_as(
            &token,
            "name=notes.zzzz",
            "hello",
            "application/octet-stream",
        )
        .await;
    assert_eq!(first.json()["mime"], "application/octet-stream");

    let again = app
        .upload_as(&token, "name=notes.zzzz", "hello", "text/plain")
        .await;
    let fetched = app
        .get(&format!("/api/v1/nodes/{}", id_of(&first)), &token)
        .await;

    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.json()["mime"], "text/plain");
    assert_eq!(again.json()["version"], first.json()["version"]);
    assert_eq!(fetched.json()["mime"], "text/plain");
}

#[db::test]
async fn uploading_the_same_content_again_replaces_a_known_type(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let first = app
        .upload_as(&token, "name=notes.md", "# hi", "text/plain")
        .await;

    let again = app
        .upload_as(&token, "name=notes.md", "# hi", "text/markdown")
        .await;
    let unknown = app
        .upload_as(&token, "name=notes.md", "# hi", "application/octet-stream")
        .await;

    assert_eq!(first.json()["mime"], "text/plain");
    assert_eq!(again.json()["mime"], "text/markdown");
    assert_eq!(unknown.json()["mime"], "text/markdown");
}

#[db::test]
async fn listing_returns_children_of_a_folder(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let folder = app
        .json(
            Method::POST,
            "/api/v1/folders",
            Some(&token),
            json!({ "name": "docs" }),
        )
        .await;
    let folder_id = id_of(&folder);
    app.upload(&token, &format!("name=a.txt&parent_id={folder_id}"), "a")
        .await;

    let listing = app
        .get(&format!("/api/v1/nodes?parent_id={folder_id}"), &token)
        .await;
    let root = app.get("/api/v1/nodes", &token).await;

    assert_eq!(listing.json().as_array().map(Vec::len), Some(1));
    assert_eq!(root.json().as_array().map(Vec::len), Some(2));
}

async fn create_folder(
    app: &common::TestApp,
    token: &str,
    name: &str,
    parent: Option<&str>,
) -> common::Response {
    app.json(
        Method::POST,
        "/api/v1/folders",
        Some(token),
        json!({ "name": name, "parent_id": parent }),
    )
    .await
}

#[db::test]
async fn duplicate_folder_names_conflict(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    create_folder(&app, &token, "docs", None).await;
    let second = create_folder(&app, &token, "docs", None).await;
    assert_eq!(second.status, StatusCode::CONFLICT);
}

#[db::test]
async fn folders_have_a_directory_mime(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let folder = create_folder(&app, &token, "docs", None).await;
    assert_eq!(folder.json()["mime"], "inode/directory");
}

#[db::test]
async fn a_file_and_a_folder_may_share_a_name(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    app.upload(&token, "name=same", "1").await;
    let folder = create_folder(&app, &token, "same", None).await;
    assert_eq!(folder.status, StatusCode::CREATED);
}

#[db::test]
async fn uploading_identical_content_keeps_the_file_unchanged(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    app.upload(&token, "name=a.txt", "same").await;
    let second = app.upload(&token, "name=a.txt", "same").await;
    let versions = app
        .get(
            &format!("/api/v1/nodes/{}/versions", id_of(&second)),
            &token,
        )
        .await;
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(second.json()["version"], 1);
    assert_eq!(versions.json().as_array().map(Vec::len), Some(0));
}

#[db::test]
async fn uploading_different_content_creates_a_downloadable_version(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let first = app.upload(&token, "name=a.txt", "one").await;
    let second = app.upload(&token, "name=a.txt", "two!").await;
    let id = id_of(&first);
    let old = app
        .get(&format!("/api/v1/files/{id}/versions/1/content"), &token)
        .await;
    let current = app
        .get(&format!("/api/v1/files/{id}/content"), &token)
        .await;
    let versions = app
        .get(&format!("/api/v1/nodes/{id}/versions"), &token)
        .await;
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(id_of(&second), id);
    assert_eq!(second.json()["version"], 2);
    assert_eq!(old.body, b"one");
    assert_eq!(current.body, b"two!");
    assert_eq!(versions.json()[0]["version"], 1);
}

#[db::test]
async fn deleting_a_version_removes_it(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let first = app.upload(&token, "name=a.txt", "one").await;
    app.upload(&token, "name=a.txt", "two").await;
    let id = id_of(&first);
    let deleted = app
        .send(
            Method::DELETE,
            &format!("/api/v1/nodes/{id}/versions/1"),
            Some(&token),
            Body::empty(),
            None,
        )
        .await;
    let gone = app
        .get(&format!("/api/v1/files/{id}/versions/1/content"), &token)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[db::test]
async fn other_users_cannot_see_versions(db: Db) {
    let app = setup(db).await;
    let alice = app.user_token("alice").await;
    let bob = app.user_token("bob").await;
    let file = app.upload(&alice, "name=a.txt", "one").await;
    app.upload(&alice, "name=a.txt", "two").await;
    let id = id_of(&file);
    let list = app.get(&format!("/api/v1/nodes/{id}/versions"), &bob).await;
    let content = app
        .get(&format!("/api/v1/files/{id}/versions/1/content"), &bob)
        .await;
    assert_eq!(list.status, StatusCode::NOT_FOUND);
    assert_eq!(content.status, StatusCode::NOT_FOUND);
}

#[db::test]
async fn moving_a_folder_onto_a_same_named_folder_merges_it(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let target = id_of(&create_folder(&app, &token, "target", None).await);
    let kept = id_of(&create_folder(&app, &token, "docs", Some(&target)).await);
    let source = id_of(&create_folder(&app, &token, "docs", None).await);
    app.upload(&token, &format!("name=a.txt&parent_id={source}"), "1")
        .await;
    app.upload(&token, &format!("name=a.txt&parent_id={kept}"), "2")
        .await;

    let moved = app
        .json(
            Method::PATCH,
            &format!("/api/v1/nodes/{source}"),
            Some(&token),
            json!({ "parent_id": target }),
        )
        .await;
    let listing = app
        .get(&format!("/api/v1/nodes?parent_id={kept}"), &token)
        .await;
    let gone = app.get(&format!("/api/v1/nodes/{source}"), &token).await;

    assert_eq!(id_of(&moved), kept);
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    assert_eq!(listing.json().as_array().map(Vec::len), Some(1));
    assert_eq!(listing.json()[0]["version"], 2);
}

#[db::test]
async fn renaming_onto_a_taken_name_conflicts(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    app.upload(&token, "name=a.txt", "1").await;
    let other = app.upload(&token, "name=b.txt", "2").await;
    let response = app
        .json(
            Method::PATCH,
            &format!("/api/v1/nodes/{}", id_of(&other)),
            Some(&token),
            json!({ "name": "a.txt" }),
        )
        .await;
    assert_eq!(response.status, StatusCode::CONFLICT);
}

#[db::test]
async fn invalid_names_are_rejected(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let response = app.upload(&token, "name=..", "1").await;
    assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[db::test]
async fn moving_a_folder_into_its_child_is_rejected(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let outer = app
        .json(
            Method::POST,
            "/api/v1/folders",
            Some(&token),
            json!({ "name": "outer" }),
        )
        .await;
    let inner = app
        .json(
            Method::POST,
            "/api/v1/folders",
            Some(&token),
            json!({ "name": "inner", "parent_id": id_of(&outer) }),
        )
        .await;

    let response = app
        .json(
            Method::PATCH,
            &format!("/api/v1/nodes/{}", id_of(&outer)),
            Some(&token),
            json!({ "parent_id": id_of(&inner) }),
        )
        .await;

    assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[db::test]
async fn rename_and_move_to_root_work(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let folder = app
        .json(
            Method::POST,
            "/api/v1/folders",
            Some(&token),
            json!({ "name": "docs" }),
        )
        .await;
    let file = app
        .upload(
            &token,
            &format!("name=a.txt&parent_id={}", id_of(&folder)),
            "a",
        )
        .await;

    let moved = app
        .json(
            Method::PATCH,
            &format!("/api/v1/nodes/{}", id_of(&file)),
            Some(&token),
            json!({ "name": "b.txt", "parent_id": null }),
        )
        .await;

    assert_eq!(moved.json()["name"], "b.txt");
    assert_eq!(moved.json()["parent_id"], Value::Null);
}

#[db::test]
async fn delete_removes_the_node(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let file = app.upload(&token, "name=a.txt", "a").await;
    let uri = format!("/api/v1/nodes/{}", id_of(&file));

    let deleted = app
        .send(Method::DELETE, &uri, Some(&token), Body::empty(), None)
        .await;
    let after = app.get(&uri, &token).await;

    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(after.status, StatusCode::NOT_FOUND);
}

#[db::test]
async fn oversized_upload_returns_413(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let big = "x".repeat(1024 * 1024 + 1);
    let response = app
        .send(
            Method::POST,
            "/api/v1/files?name=big.bin",
            Some(&token),
            Body::from(big),
            None,
        )
        .await;
    assert_eq!(response.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[db::test]
async fn replace_content_changes_downloaded_bytes(db: Db) {
    let app = setup(db).await;
    let token = app.user_token("alice").await;
    let file = app.upload(&token, "name=a.txt", "old").await;
    let uri = format!("/api/v1/files/{}/content", id_of(&file));

    app.send(
        Method::PUT,
        &uri,
        Some(&token),
        Body::from("new content"),
        None,
    )
    .await;

    assert_eq!(app.get(&uri, &token).await.body, b"new content");
}

#[db::test]
async fn ancestors_endpoint_returns_the_chain_and_hides_foreign_nodes(db: Db) {
    let app = setup(db).await;
    let alice = app.user_token("alice").await;
    let bob = app.user_token("bob").await;
    let parent = app
        .json(
            Method::POST,
            "/api/v1/folders",
            Some(&alice),
            json!({ "name": "docs" }),
        )
        .await
        .json()["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let child = app
        .json(
            Method::POST,
            "/api/v1/folders",
            Some(&alice),
            json!({ "name": "inner", "parent_id": parent }),
        )
        .await
        .json()["id"]
        .as_str()
        .expect("id")
        .to_owned();

    let own = app
        .get(&format!("/api/v1/nodes/{child}/ancestors"), &alice)
        .await;
    let foreign = app
        .get(&format!("/api/v1/nodes/{child}/ancestors"), &bob)
        .await;

    assert_eq!(own.json()[0]["name"], "docs");
    assert_eq!(foreign.status, StatusCode::NOT_FOUND);
}
