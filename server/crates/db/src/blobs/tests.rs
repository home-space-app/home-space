use uuid::Uuid;

use crate::{Db, NewContent, Node, TenantId, UserId};

async fn owner(db: &Db) -> UserId {
    db.create_user(TenantId::DEFAULT, "alice", "x")
        .await
        .expect("user")
        .id
}

fn content(sha: u8) -> NewContent {
    NewContent {
        blob_id: Uuid::now_v7(),
        size: 1,
        sha256: vec![sha],
        mime: "text/plain".to_owned(),
        modified_at: None,
    }
}

async fn store(db: &Db, owner: UserId, content: &NewContent) -> Node {
    let mut tx = db.transaction(owner).await.expect("tx");
    let file = tx.insert_file(None, "a.txt", content).await.expect("file");
    tx.commit().await.expect("commit");
    file
}

#[db::test]
async fn a_blob_is_referenced_by_its_file_and_then_by_the_version_it_became(db: Db) {
    let owner = owner(&db).await;
    let first = content(1);
    let file = store(&db, owner, &first).await;
    assert_eq!(file.blob_id, Some(first.blob_id));

    let second = content(2);
    let mut tx = db.transaction(owner).await.expect("tx");
    tx.archive_current(&file).await.expect("archive");
    let file = tx.set_content(file.id, &second).await.expect("content");
    tx.commit().await.expect("commit");
    assert_eq!(file.blob_id, Some(second.blob_id));

    let versions = db.list_versions(owner, file.id).await.expect("versions");
    assert_eq!(versions[0].blob_id, first.blob_id);
    let stray = Uuid::now_v7();
    let unreferenced = db
        .unreferenced_blobs(&[first.blob_id, second.blob_id, stray])
        .await
        .expect("unreferenced");
    assert_eq!(unreferenced, vec![stray]);
}

#[db::test]
async fn deleting_a_file_returns_the_blobs_of_its_content_and_versions(db: Db) {
    let owner = owner(&db).await;
    let first = content(1);
    let file = store(&db, owner, &first).await;
    let second = content(2);
    let mut tx = db.transaction(owner).await.expect("tx");
    tx.archive_current(&file).await.expect("archive");
    tx.set_content(file.id, &second).await.expect("content");
    tx.commit().await.expect("commit");

    let deleted = db.delete_node(owner, file.id).await.expect("delete");
    let mut blobs = deleted.blobs.clone();
    blobs.sort();
    let mut expected = vec![first.blob_id, second.blob_id];
    expected.sort();
    assert_eq!(blobs, expected);
    assert_eq!(deleted.files, vec![file.id]);
    let mut unreferenced = db.unreferenced_blobs(&blobs).await.expect("unreferenced");
    unreferenced.sort();
    assert_eq!(unreferenced, expected);
}

#[db::test]
async fn a_folder_has_no_blob(db: Db) {
    let owner = owner(&db).await;
    let mut tx = db.transaction(owner).await.expect("tx");
    let folder = tx.insert_folder(None, "docs").await.expect("folder");
    tx.commit().await.expect("commit");
    assert_eq!(folder.blob_id, None);
}

#[sqlx::test(migrations = false)]
async fn upgrade_gives_existing_files_and_versions_their_own_blob_id(pool: sqlx::PgPool) {
    const BLOB_IDS: i64 = 37;
    let mut before = sqlx::migrate!("../../migrations/postgres");
    let upto = before
        .migrations
        .iter()
        .position(|migration| migration.version == BLOB_IDS)
        .expect("0037");
    before.migrations = before.migrations[..upto].to_vec().into();
    before.run(&pool).await.expect("migrate");
    let (owner, file, version) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    sqlx::query(
        "INSERT INTO users (id, tenant_id, username, password_hash) VALUES ($1, 1, 'alice', 'x')",
    )
    .bind(owner)
    .execute(&pool)
    .await
    .expect("user");
    sqlx::query(
        "INSERT INTO nodes (id, owner_id, kind, name, size, sha256, mime) \
         VALUES ($1, $2, 'file', 'a.txt', 1, '\\x01', 'text/plain')",
    )
    .bind(file)
    .bind(owner)
    .execute(&pool)
    .await
    .expect("file");
    sqlx::query(
        "INSERT INTO file_versions (id, node_id, owner_id, version, size, sha256, mime, modified_at) \
         VALUES ($1, $2, $3, 1, 1, '\\x02', 'text/plain', now())",
    )
    .bind(version)
    .bind(file)
    .bind(owner)
    .execute(&pool)
    .await
    .expect("version");

    Db::from_pool(pool.clone())
        .migrate()
        .await
        .expect("upgrade");

    let file_blob: Uuid = sqlx::query_scalar("SELECT blob_id FROM nodes WHERE id = $1")
        .bind(file)
        .fetch_one(&pool)
        .await
        .expect("file blob");
    let version_blob: Uuid = sqlx::query_scalar("SELECT blob_id FROM file_versions WHERE id = $1")
        .bind(version)
        .fetch_one(&pool)
        .await
        .expect("version blob");
    assert_eq!((file_blob, version_blob), (file, version));
}
