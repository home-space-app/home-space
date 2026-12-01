use time::macros::datetime;
use uuid::Uuid;

use crate::{
    ChangesSince, Db, DbError, FOLDER_MIME, NewContent, NewNode, Node, NodeId, NodeKind, TenantId,
    UserId, backend::Either,
};

async fn user(db: &Db, name: &str) -> UserId {
    db.create_user(TenantId::DEFAULT, name, "x")
        .await
        .expect("user")
        .id
}

async fn folder(
    db: &Db,
    owner: UserId,
    parent: Option<NodeId>,
    name: &str,
) -> Result<Node, DbError> {
    let new = NewNode {
        id: NodeId::new(),
        parent_id: parent,
        kind: NodeKind::Folder,
        name: name.to_owned(),
        size: 0,
        sha256: None,
        mime: FOLDER_MIME.to_owned(),
    };
    db.create_node(owner, new).await
}

fn content(modified_at: Option<time::OffsetDateTime>) -> NewContent {
    NewContent {
        blob_id: uuid::Uuid::now_v7(),
        size: 1,
        sha256: vec![1],
        mime: "text/plain".to_owned(),
        modified_at,
    }
}

async fn file(db: &Db, owner: UserId, parent: Option<NodeId>, name: &str) -> Node {
    let mut tx = db.transaction(owner).await.expect("tx");
    let file = tx
        .insert_file(parent, name, &content(None))
        .await
        .expect("file");
    tx.commit().await.expect("commit");
    file
}

async fn changed_since(db: &Db, owner: UserId, since: i64) -> Vec<(NodeId, bool)> {
    let ChangesSince::Kept(batch) = db.changes(owner, Some(since), 100).await.expect("changes")
    else {
        panic!("the changes were pruned");
    };
    batch
        .changes
        .into_iter()
        .map(|change| (change.id, change.node.is_some()))
        .collect()
}

async fn cursor(db: &Db, owner: UserId) -> i64 {
    match db.changes(owner, None, 1).await.expect("changes") {
        ChangesSince::Kept(batch) => batch.cursor,
        ChangesSince::Pruned => panic!("the changes were pruned"),
    }
}

#[db::test]
async fn children_are_listed_by_kind_then_by_name_whatever_the_case(db: Db) {
    let alice = user(&db, "alice").await;
    let parent = folder(&db, alice, None, "mixed").await.expect("mixed").id;
    for name in ["banana", "Cherry", "apple"] {
        file(&db, alice, Some(parent), name).await;
    }
    folder(&db, alice, Some(parent), "Zeta")
        .await
        .expect("Zeta");
    folder(&db, alice, Some(parent), "alpha")
        .await
        .expect("alpha");

    let children = db
        .list_children(alice, Some(parent))
        .await
        .expect("children");

    let names: Vec<&str> = children.iter().map(|node| node.name.as_str()).collect();
    assert_eq!(names, ["apple", "banana", "Cherry", "alpha", "Zeta"]);
}

#[db::test]
async fn names_are_unique_among_siblings_at_the_root_and_below(db: Db) {
    let alice = user(&db, "alice").await;
    let docs = folder(&db, alice, None, "docs").await.expect("docs");
    folder(&db, alice, Some(docs.id), "a").await.expect("a");

    let at_root = folder(&db, alice, None, "docs").await;
    let below = folder(&db, alice, Some(docs.id), "a").await;

    assert!(matches!(at_root, Err(DbError::Conflict)));
    assert!(matches!(below, Err(DbError::Conflict)));
    let bob = user(&db, "bob").await;
    folder(&db, bob, None, "docs").await.expect("another owner");
}

#[db::test]
async fn a_folder_is_listed_with_its_ancestors_from_the_root(db: Db) {
    let alice = user(&db, "alice").await;
    let a = folder(&db, alice, None, "a").await.expect("a");
    let b = folder(&db, alice, Some(a.id), "b").await.expect("b");
    let c = file(&db, alice, Some(b.id), "c.txt").await;

    let ancestors = db.list_ancestors(alice, c.id).await.expect("ancestors");
    let children = db.list_children(alice, Some(b.id)).await.expect("children");

    let names: Vec<_> = ancestors.iter().map(|node| node.name.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(children, std::slice::from_ref(&c));
    assert_eq!(db.get_node(alice, c.id).await.expect("node"), c);
}

#[db::test]
async fn deleting_a_folder_journals_every_node_below_it(db: Db) {
    let alice = user(&db, "alice").await;
    let outer = folder(&db, alice, None, "outer").await.expect("outer");
    let inner = folder(&db, alice, Some(outer.id), "inner")
        .await
        .expect("inner");
    let deep = file(&db, alice, Some(inner.id), "deep.txt").await;
    let start = cursor(&db, alice).await;

    let deleted = db.delete_node(alice, outer.id).await.expect("delete");

    assert_eq!(deleted.files, [deep.id]);
    let mut changed = changed_since(&db, alice, start).await;
    changed.sort_by_key(|(id, _)| id.0);
    let mut expected = vec![(outer.id, false), (inner.id, false), (deep.id, false)];
    expected.sort_by_key(|(id, _)| id.0);
    assert_eq!(changed, expected);
    assert!(matches!(
        db.get_node(alice, deep.id).await,
        Err(DbError::NotFound)
    ));
}

#[db::test]
async fn locking_nodes_takes_all_of_them_or_none(db: Db) {
    let alice = user(&db, "alice").await;
    let a = folder(&db, alice, None, "a").await.expect("a");
    let b = folder(&db, alice, Some(a.id), "b").await.expect("b");
    let mut tx = db.transaction(alice).await.expect("tx");

    let locked = tx.lock_nodes(&[b.id, a.id]).await.expect("lock");
    let missing = tx.lock_nodes(&[a.id, NodeId::new()]).await;
    let nested = tx.nested_in(&[a.id, b.id]).await.expect("nested");

    let mut expected = vec![a.id, b.id];
    expected.sort_by_key(|id| id.0);
    assert_eq!(
        locked.iter().map(|node| node.id).collect::<Vec<_>>(),
        expected
    );
    assert!(matches!(missing, Err(DbError::NotFound)));
    assert_eq!(nested, [b.id]);
}

#[db::test]
async fn a_node_keeps_the_device_that_wrote_it(db: Db) {
    let alice = user(&db, "alice").await;
    let laptop = Uuid::now_v7();
    let on_laptop = db.on_device(Some(laptop));

    let created = folder(&on_laptop, alice, None, "a").await.expect("a");
    let mut tx = on_laptop.transaction(alice).await.expect("tx");
    let written = tx
        .insert_file(None, "b.txt", &content(None))
        .await
        .expect("file");
    tx.commit().await.expect("commit");
    let elsewhere = folder(&db, alice, None, "c").await.expect("c");

    assert_eq!(created.edited_on, Some(laptop));
    assert_eq!(written.edited_on, Some(laptop));
    assert_eq!(
        db.get_node(alice, written.id).await.expect("b").edited_on,
        Some(laptop)
    );
    assert_eq!(elsewhere.edited_on, None);
}

#[db::test]
async fn a_modification_time_is_kept_to_the_microsecond(db: Db) {
    let alice = user(&db, "alice").await;
    let whole = datetime!(2026-01-02 03:04:05 UTC);
    let fraction = datetime!(2026-01-02 05:04:05.000_250 +02:00);
    let mut tx = db.transaction(alice).await.expect("tx");

    let first = tx
        .insert_file(None, "a.txt", &content(Some(whole)))
        .await
        .expect("a");
    let second = tx
        .insert_file(None, "b.txt", &content(Some(fraction)))
        .await
        .expect("b");
    tx.commit().await.expect("commit");

    assert_eq!(first.updated_at, whole);
    assert_eq!(second.updated_at, fraction);
    assert!(db.get_node(alice, first.id).await.expect("a").updated_at < second.updated_at);
}

#[tokio::test]
async fn sqlite_refuses_a_time_not_written_as_db_time() {
    let (db, _dir) = crate::testing::sqlite_db().await;
    let alice = user(&db, "alice").await;
    let mut tx = db.transaction(alice).await.expect("tx");
    let Either::Sqlite(conn) = tx.conn.conn() else {
        panic!("a SQLite transaction");
    };

    let written = sqlx::query("UPDATE nodes SET updated_at = $1 WHERE owner_id = $2")
        .bind(datetime!(2026-01-02 03:04:05 UTC))
        .bind(alice)
        .execute(conn)
        .await;

    assert!(matches!(
        DbError::from(written.expect_err("refused")),
        DbError::Invalid
    ));
}
