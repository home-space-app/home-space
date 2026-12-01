use std::{future::Future, time::Duration};

use bytes::Bytes;
use futures_util::stream;
use tokio::{io::AsyncReadExt, net::TcpListener};

use db::{Db, Node, TenantId, UserId, replication::Role, testing::sqlite_db};
use events::Events;
use files::{Actor, BlobStore, BodyError, FileServices, FilesConfig, NewFile, StoreOutcome};

use crate::{
    ClusterError, ClusterRole, ClusterServer, Follower, LogReply, PrimaryClient, new_token, routes,
    token_hash,
};

const PATIENCE: Duration = Duration::from_secs(30);

struct Primary {
    db: Db,
    files: FileServices,
    url: String,
    token: String,
    alice: UserId,
    _dir: tempfile::TempDir,
}

async fn primary(db: Db) -> Primary {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = BlobStore::open(dir.path()).await.expect("store");
    let files = FileServices::new(
        db.clone(),
        store.clone(),
        FilesConfig::new(1 << 20),
        Events::none(),
    );
    db.init_primary("n100").await.expect("init");
    let token = new_token();
    db.add_peer("pi", &token_hash(&token)).await.expect("peer");
    let alice = db
        .create_user(TenantId::DEFAULT, "alice", "hash")
        .await
        .expect("alice")
        .id;
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let server = ClusterServer {
        db: db.clone(),
        store,
        role: ClusterRole::fixed(Some(Role::Primary)),
    };
    tokio::spawn(async move { axum::serve(listener, routes(server)).await });
    Primary {
        db,
        files,
        url,
        token,
        alice,
        _dir: dir,
    }
}

async fn upload(primary: &Primary, name: &str, text: &'static str) -> Node {
    let body = stream::iter([Ok::<_, BodyError>(Bytes::from(text))]);
    primary
        .files
        .nodes
        .upload(
            Actor::user(primary.alice),
            NewFile {
                parent: None,
                name,
                content_type: None,
                modified_at: None,
            },
            body,
        )
        .await
        .map(StoreOutcome::into_node)
        .expect("upload")
}

async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let started = tokio::time::Instant::now();
    while !check().await {
        assert!(
            started.elapsed() < PATIENCE,
            "timed out waiting until {what}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn caught_up(primary: &Db, secondary: &Db) -> bool {
    let head = primary
        .log_position()
        .await
        .expect("head")
        .map(|head| head.seq);
    let state = secondary
        .cluster_state()
        .await
        .expect("state")
        .expect("joined");
    state.applied_seq.is_some() && state.applied_seq == head
}

async fn content(store: &BlobStore, owner: UserId, node: &Node) -> Option<String> {
    let mut file = store
        .open_blob(owner, node.blob_id.expect("a file"))
        .await
        .ok()?;
    let mut text = String::new();
    file.read_to_string(&mut text).await.ok()?;
    Some(text)
}

#[db::test]
async fn a_secondary_copies_rows_and_content_and_follows_changes(db: Db) {
    let primary = primary(db).await;
    let first = upload(&primary, "a.txt", "one").await;
    let gone = upload(&primary, "gone.txt", "bye").await;

    let (secondary, _db_dir) = sqlite_db().await;
    let store_dir = tempfile::tempdir().expect("tempdir");
    let store = BlobStore::open(store_dir.path()).await.expect("store");
    secondary
        .join_as_secondary("pi", &primary.url, &primary.token)
        .await
        .expect("join");
    Follower::spawn(secondary.clone(), store.clone());

    eventually("the snapshot is loaded", || {
        caught_up(&primary.db, &secondary)
    })
    .await;
    eventually("the content is copied", || async {
        content(&store, primary.alice, &first).await.as_deref() == Some("one")
    })
    .await;

    let second = upload(&primary, "a.txt", "two").await;
    primary
        .files
        .trash
        .delete(Actor::user(primary.alice), gone.id)
        .await
        .expect("bin");
    primary
        .files
        .trash
        .purge_trashed(Actor::user(primary.alice), gone.id)
        .await
        .expect("purge");

    eventually("the changes are applied", || {
        caught_up(&primary.db, &secondary)
    })
    .await;
    let copied = secondary
        .get_node(primary.alice, first.id)
        .await
        .expect("copied");
    assert_eq!(copied.blob_id, second.blob_id);
    eventually("the new content is copied", || async {
        content(&store, primary.alice, &second).await.as_deref() == Some("two")
    })
    .await;
    assert_eq!(
        content(&store, primary.alice, &first).await.as_deref(),
        Some("one")
    );
    assert!(matches!(
        secondary.get_node(primary.alice, gone.id).await,
        Err(db::DbError::NotFound)
    ));
    assert_eq!(content(&store, primary.alice, &gone).await, None);
    let peers = primary.db.peers().await.expect("peers");
    assert!(peers[0].last_seen_at.is_some());
}

#[db::test]
async fn the_primary_refuses_an_unknown_token(db: Db) {
    let primary = primary(db).await;
    let client = PrimaryClient::new(&primary.url, "not-the-token").expect("client");
    assert!(matches!(
        client.hello().await,
        Err(ClusterError::Unauthorized)
    ));
    let client = PrimaryClient::new(&primary.url, &primary.token).expect("client");
    let hello = client.hello().await.expect("hello");
    assert_eq!((hello.name.as_str(), hello.peer.as_str()), ("n100", "pi"));
}

#[db::test]
async fn a_secondary_behind_the_pruned_log_is_told_to_load_a_snapshot(db: Db) {
    let primary = primary(db).await;
    upload(&primary, "a.txt", "one").await;
    let head = primary
        .db
        .log_position()
        .await
        .expect("head")
        .expect("position")
        .seq;
    let client = PrimaryClient::new(&primary.url, &primary.token).expect("client");
    let LogReply::Batch(batch) = client.log(0, 0, 0).await.expect("log") else {
        panic!("the whole log is still there");
    };
    assert_eq!(batch.head, head);
    assert_eq!(batch.entries.last().map(|entry| entry.seq), Some(head));

    primary
        .db
        .prune_log(Some(head), time::OffsetDateTime::now_utc())
        .await
        .expect("prune");

    assert_eq!(client.log(0, 0, 0).await.expect("log"), LogReply::Stale);
    let LogReply::Batch(caught_up) = client.log(head, 0, 0).await.expect("log") else {
        panic!("a secondary at the head is not stale");
    };
    assert!(caught_up.entries.is_empty());
    assert!(matches!(
        client.log(head + 1, 0, 0).await,
        Err(ClusterError::Refused { status: 409, .. })
    ));
}
