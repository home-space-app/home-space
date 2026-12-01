use std::{future::Future, sync::Arc, time::Duration};

use bytes::Bytes;
use futures_util::stream;
use tokio::{io::AsyncReadExt, net::TcpListener};

use db::{
    Db, Node, NodeKind, TenantId, UserId,
    replication::{NewPrimary, NewSecondary, Role},
    testing::sqlite_db,
};
use events::Events;
use files::{Actor, BlobStore, BodyError, FileServices, FilesConfig, NewFile, StoreOutcome};

use crate::{
    ClusterError, ClusterRole, ClusterServer, Fixed, Follower, LogReply, PeerClient, Sentinel,
    SharedConfig, SharedSettings, TenantChecks, TenantSecrets, Unchecked, Verdict, new_token,
    rejoin, routes, switchover, token_hash,
};

const PATIENCE: Duration = Duration::from_secs(30);

/// An instance with its own database, storage and HTTP server.
struct Instance {
    db: Db,
    files: FileServices,
    url: String,
    _dir: tempfile::TempDir,
}

impl Instance {
    async fn start_with(db: Db, settings: SharedSettings) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = BlobStore::open(dir.path()).await.expect("store");
        let files = FileServices::new(
            db.clone(),
            store.clone(),
            FilesConfig::new(1 << 20),
            Events::none(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let server = ClusterServer {
            db: db.clone(),
            files: files.clone(),
            role: ClusterRole::fixed(None),
            settings: settings.clone(),
        };
        tokio::spawn(async move { axum::serve(listener, routes(server)).await });
        Follower::spawn(db.clone(), store, settings);
        Self {
            db,
            files,
            url,
            _dir: dir,
        }
    }

    fn store(&self) -> &BlobStore {
        self.files.store()
    }

    async fn upload(&self, owner: UserId, name: &str, text: &'static str) -> Result<Node, String> {
        let body = stream::iter([Ok::<_, BodyError>(Bytes::from(text))]);
        let file = NewFile {
            parent: None,
            name,
            content_type: None,
            modified_at: None,
        };
        self.files
            .nodes
            .upload(Actor::user(owner), file, body)
            .await
            .map(StoreOutcome::into_node)
            .map_err(|err| err.to_string())
    }

    async fn state(&self) -> db::replication::ClusterState {
        self.db
            .cluster_state()
            .await
            .expect("state")
            .expect("in a cluster")
    }
}

/// A primary with one account, and the token of a secondary it registered.
struct Cluster {
    primary: Instance,
    token: String,
    alice: UserId,
}

async fn cluster(db: Db) -> Cluster {
    cluster_with(db, Arc::new(Unchecked)).await
}

async fn cluster_with(db: Db, settings: SharedSettings) -> Cluster {
    let primary = Instance::start_with(db, settings).await;
    let own = new_token();
    primary
        .db
        .init_primary(NewPrimary {
            name: "n100",
            url: &primary.url,
            token: &own,
            token_hash: &token_hash(&own),
        })
        .await
        .expect("init");
    let token = new_token();
    primary
        .db
        .add_member("pi", &token_hash(&token))
        .await
        .expect("member");
    let alice = primary
        .db
        .create_user(TenantId::DEFAULT, "alice", "hash")
        .await
        .expect("alice")
        .id;
    Cluster {
        primary,
        token,
        alice,
    }
}

/// A new SQLite secondary of the cluster's primary.
async fn secondary(cluster: &Cluster) -> (Instance, tempfile::TempDir) {
    secondary_with(cluster, Arc::new(Unchecked)).await
}

async fn secondary_with(
    cluster: &Cluster,
    settings: SharedSettings,
) -> (Instance, tempfile::TempDir) {
    let (db, dir) = sqlite_db().await;
    let secondary = Instance::start_with(db, settings).await;
    let hello = PeerClient::new(&cluster.primary.url, &cluster.token)
        .expect("client")
        .hello(Some(&secondary.url))
        .await
        .expect("hello");
    secondary
        .db
        .join_as_secondary(NewSecondary {
            name: "pi",
            url: &secondary.url,
            primary_url: &cluster.primary.url,
            token: &cluster.token,
            member_id: hello.member_id,
        })
        .await
        .expect("join");
    (secondary, dir)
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
    state.role == Role::Secondary
        && state.applied_seq.is_some()
        && state.applied_seq == head
        && state.pending_blobs == 0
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
    let cluster = cluster(db).await;
    let (primary, alice) = (&cluster.primary, cluster.alice);
    let first = primary.upload(alice, "a.txt", "one").await.expect("a");
    let gone = primary.upload(alice, "gone.txt", "bye").await.expect("b");

    let (secondary, _dir) = secondary(&cluster).await;
    eventually("the snapshot is loaded", || {
        caught_up(&primary.db, &secondary.db)
    })
    .await;
    eventually("the content is copied", || async {
        content(secondary.store(), alice, &first).await.as_deref() == Some("one")
    })
    .await;

    let second = primary.upload(alice, "a.txt", "two").await.expect("again");
    primary
        .files
        .trash
        .delete(Actor::user(alice), gone.id)
        .await
        .expect("bin");
    primary
        .files
        .trash
        .purge_trashed(Actor::user(alice), gone.id)
        .await
        .expect("purge");

    eventually("the changes are applied", || {
        caught_up(&primary.db, &secondary.db)
    })
    .await;
    let copied = secondary
        .db
        .get_node(alice, first.id)
        .await
        .expect("copied");
    assert_eq!(copied.blob_id, second.blob_id);
    eventually("the new content is copied", || async {
        content(secondary.store(), alice, &second).await.as_deref() == Some("two")
    })
    .await;
    assert_eq!(
        content(secondary.store(), alice, &first).await.as_deref(),
        Some("one")
    );
    assert!(matches!(
        secondary.db.get_node(alice, gone.id).await,
        Err(db::DbError::NotFound)
    ));
    assert_eq!(content(secondary.store(), alice, &gone).await, None);
    let members = primary.db.members().await.expect("members");
    let pi = members.iter().find(|m| m.name == "pi").expect("pi");
    assert!(pi.last_seen_at.is_some());
    assert_eq!(pi.url.as_deref(), Some(secondary.url.as_str()));
}

#[db::test]
async fn the_primary_refuses_an_unknown_token(db: Db) {
    let cluster = cluster(db).await;
    let client = PeerClient::new(&cluster.primary.url, "not-the-token").expect("client");
    assert!(matches!(
        client.hello(None).await,
        Err(ClusterError::Unauthorized)
    ));
    let client = PeerClient::new(&cluster.primary.url, &cluster.token).expect("client");
    let hello = client.hello(None).await.expect("hello");
    assert_eq!((hello.name.as_str(), hello.peer.as_str()), ("n100", "pi"));
}

#[db::test]
async fn a_secondary_behind_the_pruned_log_is_told_to_load_a_snapshot(db: Db) {
    let cluster = cluster(db).await;
    let primary = &cluster.primary;
    primary
        .upload(cluster.alice, "a.txt", "one")
        .await
        .expect("upload");
    let head = primary
        .db
        .log_position()
        .await
        .expect("head")
        .expect("position")
        .seq;
    let client = PeerClient::new(&primary.url, &cluster.token).expect("client");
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

#[db::test]
async fn a_switchover_moves_the_primary_role_and_the_old_primary_follows(db: Db) {
    let cluster = cluster(db).await;
    let (old, alice) = (&cluster.primary, cluster.alice);
    let first = old.upload(alice, "a.txt", "one").await.expect("upload");
    let (new, _dir) = secondary(&cluster).await;
    eventually("the secondary caught up", || caught_up(&old.db, &new.db)).await;
    old.upload(alice, "b.txt", "two").await.expect("upload");

    let promoted = switchover(&new.db, PATIENCE).await.expect("switchover");

    assert_eq!((promoted.role, promoted.epoch), (Role::Primary, 2));
    let late = old.upload(alice, "late.txt", "late").await;
    assert!(late.is_err(), "the old primary takes no writes");
    let epochs = new.db.epochs().await.expect("epochs");
    let handed_over = epochs.last().expect("epoch 2").first_seq - 1;
    assert_eq!(
        old.db.log_position().await.expect("head").map(|p| p.seq),
        Some(handed_over),
        "the new primary has every write of the old one"
    );
    assert_eq!(
        Sentinel::check(&old.db).await.expect("check"),
        Verdict::Follow {
            url: new.url.clone(),
            applied: Some(handed_over),
            epoch: 2,
        }
    );
    assert_eq!(old.state().await.role, Role::Secondary);
    assert_eq!(
        Sentinel::check(&new.db).await.expect("check"),
        Verdict::Stay
    );

    let third = new.upload(alice, "c.txt", "three").await.expect("upload");
    eventually("the old primary follows the new one", || {
        caught_up(&new.db, &old.db)
    })
    .await;
    assert_eq!(
        old.db.get_node(alice, third.id).await.expect("copied").name,
        "c.txt"
    );
    assert_eq!(
        content(new.store(), alice, &first).await.as_deref(),
        Some("one")
    );
}

#[db::test]
async fn an_old_primary_that_kept_writing_fences_itself_and_rejoins_with_its_files_saved(db: Db) {
    let cluster = cluster(db).await;
    let (old, alice) = (&cluster.primary, cluster.alice);
    let kept = old.upload(alice, "kept.txt", "kept").await.expect("upload");
    let (new, _dir) = secondary(&cluster).await;
    eventually("the secondary caught up", || caught_up(&old.db, &new.db)).await;

    // The old primary is cut off: the secondary is promoted, and the old one takes a write
    // the new one never gets.
    new.db.promote().await.expect("promote");
    let late = old.upload(alice, "late.txt", "late").await.expect("late");
    new.upload(alice, "new.txt", "new").await.expect("upload");

    assert_eq!(
        Sentinel::check(&old.db).await.expect("check"),
        Verdict::Fence { epoch: 2 }
    );
    assert!(old.upload(alice, "later.txt", "x").await.is_err());
    assert_eq!(
        Sentinel::check(&old.db).await.expect("check"),
        Verdict::Stay
    );

    let rejoined = rejoin(&old.db, old.store(), None, None, "Recovered from n100")
        .await
        .expect("rejoin");
    assert_eq!(rejoined.url, new.url);
    assert_eq!(rejoined.recovered.sent, 1);

    let folders = new.db.special_folders(alice).await.expect("folders");
    let recovered = new
        .files
        .nodes
        .list(alice, Some(folders.lost_and_found_id))
        .await
        .expect("lost and found");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].name, "Recovered from n100");
    let inside = new
        .files
        .nodes
        .list(alice, Some(recovered[0].id))
        .await
        .expect("recovered");
    assert_eq!(inside.len(), 1);
    assert_eq!(
        (inside[0].kind, inside[0].name.as_str()),
        (NodeKind::File, "late.txt")
    );
    assert_eq!(
        content(new.store(), alice, &inside[0]).await.as_deref(),
        Some("late")
    );

    eventually("the old primary loaded the new one's snapshot", || {
        caught_up(&new.db, &old.db)
    })
    .await;
    assert!(matches!(
        old.db.get_node(alice, late.id).await,
        Err(db::DbError::NotFound)
    ));
    assert_eq!(content(old.store(), alice, &late).await, None);
    assert_eq!(
        content(old.store(), alice, &kept).await.as_deref(),
        Some("kept"),
        "content both had stays"
    );
}

fn settings(jwt_secret: &[u8], public_url: &str) -> SharedSettings {
    let secrets = TenantSecrets {
        secrets_key: None,
        jwt_secret,
        oidc: None,
        public_url: Some(public_url),
    };
    Arc::new(Fixed(SharedConfig {
        tenant_mode: "single".to_owned(),
        tenants: vec![TenantChecks::new(TenantId::DEFAULT, &secrets)],
    }))
}

#[db::test]
async fn a_secondary_with_other_secrets_takes_nothing_until_they_match(db: Db) {
    let cluster = cluster_with(db, settings(b"s4me-jwt", "https://files.lan")).await;
    cluster
        .primary
        .upload(cluster.alice, "a.txt", "one")
        .await
        .expect("upload");

    let (other, _dir) = secondary_with(&cluster, settings(b"0ther-jwt", "https://pi.lan")).await;
    eventually("the secondary records the mismatch", || async {
        other
            .state()
            .await
            .last_error
            .is_some_and(|error| error.contains("HOMESPACE_JWT_SECRET differs"))
    })
    .await;
    let state = other.state().await;
    assert_eq!(state.applied_seq, None, "nothing was loaded");
    let error = state.last_error.expect("an error");
    assert!(
        error.contains("HOMESPACE_PUBLIC_URL is \"https://pi.lan\""),
        "{error}"
    );
    assert!(
        !error.contains("s4me-jwt") && !error.contains("0ther-jwt"),
        "{error}"
    );

    let (same, _dir) = secondary_with(&cluster, settings(b"s4me-jwt", "https://files.lan")).await;
    eventually("the matching secondary catches up", || {
        caught_up(&cluster.primary.db, &same.db)
    })
    .await;
}
