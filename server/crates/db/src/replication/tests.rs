use std::collections::BTreeMap;

use protocol::WebAuthnKind;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use super::{
    LogOp, NewPrimary, NewSecondary, ReplicationSchema, Role, SnapshotPart,
    tables::{REPLICATED, is_local},
    value::{self, Value},
};
use crate::{
    Authentication, Db, NewContent, NewCredential, Node, TenantId, UserId, testing::sqlite_db,
};

const TOKEN: &str = "token";

async fn init(db: &Db) {
    db.init_primary(NewPrimary {
        name: "n100",
        url: "https://n100.lan",
        token: TOKEN,
        token_hash: b"hash",
    })
    .await
    .expect("init");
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

struct Written {
    alice: UserId,
    docs: Node,
    file: Node,
}

/// Rows of many kinds: users, a tree, a session with a text array, a passkey with JSON.
async fn write_some(db: &Db) -> Written {
    let alice = db
        .create_user(TenantId::DEFAULT, "alice", "hash")
        .await
        .expect("alice")
        .id;
    let mut tx = db.transaction(alice).await.expect("tx");
    let docs = tx.insert_folder(None, "docs").await.expect("docs");
    let file = tx
        .insert_file(Some(docs.id), "a.txt", &content(1))
        .await
        .expect("a.txt");
    tx.commit().await.expect("commit");
    let authentication = Authentication {
        auth_methods: vec!["pwd".to_owned(), "otp".to_owned()],
        authenticated_at: OffsetDateTime::now_utc(),
        second_factor_at: None,
    };
    db.start_session(
        Uuid::now_v7(),
        alice,
        None,
        &authentication,
        b"token-hash",
        OffsetDateTime::now_utc() + Duration::days(1),
    )
    .await
    .expect("session");
    db.add_webauthn_credential(
        TenantId::DEFAULT,
        alice,
        NewCredential {
            id: Uuid::now_v7(),
            credential_id: b"cred",
            credential: r#"{"counter":0,"type":"public-key"}"#,
            kind: WebAuthnKind::Passkey,
            rp_id: "files.example.com",
            name: "YubiKey",
        },
        &[vec![1; 10]],
    )
    .await
    .expect("passkey");
    Written { alice, docs, file }
}

/// Changes on top: a new version, a rename, a new file, a deleted folder and a deleted user.
async fn write_more(db: &Db, written: &Written) -> NewContent {
    let replaced = content(2);
    let mut tx = db.transaction(written.alice).await.expect("tx");
    tx.archive_current(&written.file).await.expect("archive");
    tx.set_content(written.file.id, &replaced)
        .await
        .expect("content");
    tx.relocate(written.docs.id, None, "papers", true)
        .await
        .expect("rename");
    let old = tx.insert_folder(None, "old").await.expect("old");
    tx.insert_file(Some(old.id), "b.txt", &content(3))
        .await
        .expect("b.txt");
    tx.commit().await.expect("commit");
    db.delete_node(written.alice, old.id).await.expect("delete");
    let bob = db
        .create_user(TenantId::DEFAULT, "bob", "hash")
        .await
        .expect("bob")
        .id;
    let mut tx = db.transaction(bob).await.expect("tx");
    tx.insert_file(None, "c.txt", &content(4))
        .await
        .expect("c.txt");
    tx.commit().await.expect("commit");
    db.mark_for_deletion(bob, OffsetDateTime::now_utc() - Duration::seconds(1))
        .await
        .expect("due");
    assert!(db.delete_due_user(bob).await.expect("delete bob"));
    replaced
}

async fn snapshot(db: &Db) -> (i64, i64, Vec<(String, serde_json::Value)>) {
    let mut start = None;
    let mut rows = Vec::new();
    db.read_snapshot(|part| {
        match part {
            SnapshotPart::Start(position) => start = Some(position),
            SnapshotPart::Row { table, row } => {
                rows.push((table, serde_json::from_str(&row).expect("row json")));
            }
        }
        async { true }
    })
    .await
    .expect("snapshot");
    let start = start.expect("position");
    (start.seq, start.epoch, rows)
}

async fn copy_snapshot(from: &Db, to: &Db) -> i64 {
    let (seq, epoch, rows) = snapshot(from).await;
    let schema = to.replication_schema().await.expect("schema");
    let mut load = to.begin_snapshot_load(&schema).await.expect("load");
    for (table, row) in &rows {
        load.row(table, row).await.expect("row");
    }
    load.finish(seq, epoch).await.expect("finish");
    seq
}

/// Every replicated row, with values in one form whichever backend they came from.
async fn dump(db: &Db) -> BTreeMap<String, Vec<String>> {
    let ReplicationSchema(schema) = db.replication_schema().await.expect("schema");
    let (_, _, rows) = snapshot(db).await;
    let mut tables = BTreeMap::<String, Vec<String>>::new();
    for (table, row) in rows {
        let columns = &schema.table(&table).expect("table").columns;
        let mut values = columns
            .iter()
            .map(|column| {
                let decoded = value::decode(column.kind, &row[&column.name]).expect("value");
                (column.name.clone(), canonical(decoded))
            })
            .collect::<Vec<_>>();
        values.sort_by(|a, b| a.0.cmp(&b.0));
        tables.entry(table).or_default().push(format!("{values:?}"));
    }
    for rows in tables.values_mut() {
        rows.sort();
    }
    tables
}

fn canonical(value: Value) -> Value {
    match value {
        Value::Uuid(uuid) => Value::Bytes(uuid.as_bytes().to_vec()),
        Value::Json(json) => Value::Text(json),
        Value::TextArray(texts) => Value::Text(serde_json::to_string(&texts).expect("json")),
        Value::Text(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(json) if json.is_object() || json.is_array() => Value::Text(json.to_string()),
            _ => Value::Text(text),
        },
        other => other,
    }
}

async fn replicate(primary: &Db, secondary: &Db) {
    init(primary).await;
    let written = write_some(primary).await;
    secondary
        .join_as_secondary(NewSecondary {
            name: "pi",
            url: "https://pi.lan",
            primary_url: "https://n100.lan",
            token: TOKEN,
            member_id: Uuid::now_v7(),
        })
        .await
        .expect("join");
    let from = copy_snapshot(primary, secondary).await;
    let replaced = write_more(primary, &written).await;

    let entries = primary.log_entries(from, 10_000).await.expect("log");
    assert!(!entries.is_empty());
    let schema = secondary.replication_schema().await.expect("schema");
    let applied = secondary.apply_log(&schema, &entries).await.expect("apply");

    let copied = dump(secondary).await;
    for table in [
        "users",
        "nodes",
        "file_versions",
        "node_changes",
        "sessions",
        "user_webauthn",
    ] {
        assert!(
            copied.get(table).is_some_and(|rows| !rows.is_empty()),
            "{table}"
        );
    }
    assert_eq!(dump(primary).await, copied);
    let head = primary
        .log_position()
        .await
        .expect("head")
        .expect("position");
    let state = secondary
        .cluster_state()
        .await
        .expect("state")
        .expect("joined");
    assert_eq!(state.applied_seq, Some(head.seq));
    assert!(
        applied
            .fetch
            .iter()
            .any(|blob| blob.blob_id == replaced.blob_id && blob.owner == written.alice)
    );
    assert!(!applied.released.is_empty());
}

#[db::test]
async fn a_secondary_on_sqlite_ends_up_with_the_primary_rows(db: Db) {
    let (secondary, _dir) = sqlite_db().await;
    replicate(&db, &secondary).await;
}

#[db::test]
async fn a_primary_on_sqlite_replicates_to_this_backend(db: Db) {
    let (primary, _dir) = sqlite_db().await;
    replicate(&primary, &db).await;
}

#[db::test]
async fn a_standalone_server_captures_nothing(db: Db) {
    write_some(&db).await;
    assert_eq!(db.log_position().await.expect("position"), None);
    assert!(db.log_entries(0, 100).await.expect("log").is_empty());
}

#[db::test]
async fn a_batch_never_ends_inside_a_transaction(db: Db) {
    init(&db).await;
    let alice = db
        .create_user(TenantId::DEFAULT, "alice", "hash")
        .await
        .expect("alice")
        .id;
    let after = db
        .log_position()
        .await
        .expect("head")
        .expect("position")
        .seq;
    let mut tx = db.transaction(alice).await.expect("tx");
    for name in ["a", "b", "c"] {
        tx.insert_folder(None, name).await.expect("folder");
    }
    tx.commit().await.expect("commit");

    let batch = db.log_entries(after, 1).await.expect("log");

    let folders = batch
        .iter()
        .filter(|entry| entry.table == "nodes" && entry.op == LogOp::Upsert)
        .count();
    assert_eq!(folders, 3);
    assert!(batch.windows(2).all(|pair| pair[0].seq + 1 == pair[1].seq));
    assert!(batch.iter().all(|entry| entry.tx_id == batch[0].tx_id));
}

#[db::test]
async fn leaving_the_cluster_stops_capturing(db: Db) {
    init(&db).await;
    db.leave_cluster().await.expect("leave");
    write_some(&db).await;
    assert_eq!(db.cluster_state().await.expect("state"), None);
    assert!(db.log_entries(0, 100).await.expect("log").is_empty());
}

#[db::test]
async fn every_table_is_replicated_or_local(db: Db) {
    let names = super::schema::table_names(db.backend.reader())
        .await
        .expect("tables");
    let unlisted = names
        .iter()
        .filter(|name| !REPLICATED.contains(&name.as_str()) && !is_local(name))
        .collect::<Vec<_>>();
    assert!(
        unlisted.is_empty(),
        "add these tables to REPLICATED or LOCAL in replication/tables.rs: {unlisted:?}"
    );
    let schema = db.replication_schema().await.expect("schema");
    assert_eq!(schema.0.tables.len(), REPLICATED.len());
    let users = schema.0.tables.iter().position(|t| t.name == "users");
    let nodes = schema.0.tables.iter().position(|t| t.name == "nodes");
    assert!(users < nodes, "parents come first");
}

#[db::test]
async fn concurrent_transactions_get_gapless_seqs_one_after_the_other(db: Db) {
    init(&db).await;
    let alice = db
        .create_user(TenantId::DEFAULT, "alice", "hash")
        .await
        .expect("alice")
        .id;
    let after = db
        .log_position()
        .await
        .expect("head")
        .expect("position")
        .seq;
    let writers = (0..8)
        .map(|writer| {
            let db = db.clone();
            tokio::spawn(async move {
                let mut tx = db.transaction(alice).await.expect("tx");
                for n in 0..5 {
                    tx.insert_folder(None, &format!("{writer}-{n}"))
                        .await
                        .expect("folder");
                }
                tx.commit().await.expect("commit");
            })
        })
        .collect::<Vec<_>>();
    for writer in writers {
        writer.await.expect("writer");
    }

    let entries = db.log_entries(after, 10_000).await.expect("log");
    let seqs = entries.iter().map(|entry| entry.seq).collect::<Vec<_>>();
    assert_eq!(seqs, (after + 1..=after + 80).collect::<Vec<_>>());
    let mut seen = Vec::new();
    for entry in &entries {
        if seen.last() != Some(&entry.tx_id) {
            assert!(
                !seen.contains(&entry.tx_id),
                "a transaction's entries are together"
            );
            seen.push(entry.tx_id);
        }
    }
    assert_eq!(seen.len(), 8);
}

async fn head(db: &Db) -> i64 {
    db.log_position()
        .await
        .expect("head")
        .expect("position")
        .seq
}

async fn join(secondary: &Db) {
    secondary
        .join_as_secondary(NewSecondary {
            name: "pi",
            url: "https://pi.lan",
            primary_url: "https://n100.lan",
            token: TOKEN,
            member_id: Uuid::now_v7(),
        })
        .await
        .expect("join");
}

#[db::test]
async fn a_fenced_primary_commits_nothing_until_it_is_unfenced(db: Db) {
    init(&db).await;
    let alice = db
        .create_user(TenantId::DEFAULT, "alice", "hash")
        .await
        .expect("alice")
        .id;
    let fenced_at = db.fence().await.expect("fence");
    assert_eq!(fenced_at, head(&db).await);
    assert!(
        db.cluster_state()
            .await
            .expect("state")
            .expect("set")
            .fenced
    );

    let mut tx = db.transaction(alice).await.expect("tx");
    let refused = match tx.insert_folder(None, "late").await {
        Ok(_) => tx.commit().await.is_err(),
        Err(_) => {
            drop(tx);
            true
        }
    };
    assert!(refused, "a fenced primary refuses the write");
    assert!(
        db.create_user(TenantId::DEFAULT, "bob", "hash")
            .await
            .is_err()
    );
    assert_eq!(head(&db).await, fenced_at);

    db.unfence().await.expect("unfence");
    db.create_user(TenantId::DEFAULT, "bob", "hash")
        .await
        .expect("bob");
    assert!(head(&db).await > fenced_at);
}

#[db::test]
async fn a_promoted_secondary_continues_the_log_and_the_old_primary_follows_it(db: Db) {
    let (secondary, _dir) = sqlite_db().await;
    init(&db).await;
    let written = write_some(&db).await;
    join(&secondary).await;
    let from = copy_snapshot(&db, &secondary).await;
    let schema = secondary.replication_schema().await.expect("schema");
    let entries = db.log_entries(from, 10_000).await.expect("log");
    secondary.apply_log(&schema, &entries).await.expect("apply");
    let handed_over = db.fence().await.expect("fence");

    let promoted = secondary.promote().await.expect("promote");
    assert_eq!((promoted.role, promoted.epoch), (Role::Primary, 2));
    assert!(promoted.writes());
    let epochs = secondary.epochs().await.expect("epochs");
    assert_eq!(
        epochs
            .iter()
            .map(|e| (e.epoch, e.first_seq))
            .collect::<Vec<_>>(),
        [(1, 1), (2, handed_over + 1)]
    );
    write_more(&secondary, &written).await;
    let new_log = secondary
        .log_entries(handed_over, 10_000)
        .await
        .expect("log");
    assert_eq!(new_log[0].seq, handed_over + 1);
    assert_eq!(new_log[0].table, "cluster_epochs");
    assert!(new_log.iter().all(|entry| entry.epoch == 2));

    let demoted = db
        .become_secondary("https://pi.lan", TOKEN, Some(handed_over), 2)
        .await
        .expect("follow");
    assert_eq!((demoted.role, demoted.fenced), (Role::Secondary, false));
    assert!(db.log_entries(0, 10).await.expect("log").is_empty());
    let schema = db.replication_schema().await.expect("schema");
    db.apply_log(&schema, &new_log).await.expect("apply");
    assert_eq!(dump(&db).await, dump(&secondary).await);
    assert!(
        db.log_entries(0, 10).await.expect("log").is_empty(),
        "a secondary captures nothing"
    );
}

#[db::test]
async fn a_promotion_refuses_a_secondary_without_a_snapshot(db: Db) {
    join(&db).await;
    assert!(matches!(db.promote().await, Err(crate::DbError::Invalid)));
}

#[db::test]
async fn the_files_written_since_a_seq_are_found_in_the_log(db: Db) {
    init(&db).await;
    let alice = db
        .create_user(TenantId::DEFAULT, "alice", "hash")
        .await
        .expect("alice")
        .id;
    let mut tx = db.transaction(alice).await.expect("tx");
    tx.insert_file(None, "old.txt", &content(1))
        .await
        .expect("old");
    tx.commit().await.expect("commit");
    let from = head(&db).await + 1;
    let mut tx = db.transaction(alice).await.expect("tx");
    tx.insert_folder(None, "docs").await.expect("folder");
    let new = tx
        .insert_file(None, "new.txt", &content(2))
        .await
        .expect("new");
    tx.commit().await.expect("commit");

    let files = db.files_written_since(from).await.expect("files");
    assert_eq!(
        files,
        [super::WrittenFile {
            owner: alice,
            id: new.id
        }]
    );
}
