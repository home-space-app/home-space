use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    Db, DbError, Node, NodeId, UserId,
    backend::{DbTx, Either},
    params::{DbTime, IdList},
};

#[derive(Clone, Debug)]
pub struct NodeChange {
    pub seq: i64,
    pub id: NodeId,
    pub node: Option<Node>,
    pub device_id: Option<Uuid>,
}

#[derive(Clone, Debug)]
pub enum ChangesSince {
    Kept(ChangeBatch),
    Pruned,
}

#[derive(Clone, Debug)]
pub struct ChangeBatch {
    pub changes: Vec<NodeChange>,
    pub cursor: i64,
    pub more: bool,
}

macro_rules! latest_changes {
    (postgres) => {
        "SELECT node_id, seq, device_id FROM ( \
             SELECT DISTINCT ON (node_id) node_id, seq, device_id FROM node_changes c \
             WHERE owner_id = $1 AND seq > $2 AND NOT EXISTS \
             (SELECT 1 FROM user_folders uf WHERE uf.trash_id = c.node_id) \
             ORDER BY node_id, seq DESC \
         ) latest ORDER BY seq LIMIT $3"
    };
    (sqlite) => {
        "SELECT node_id, max(seq) AS seq, device_id FROM node_changes c \
         WHERE owner_id = $1 AND seq > $2 AND NOT EXISTS \
         (SELECT 1 FROM user_folders uf WHERE uf.trash_id = c.node_id) \
         GROUP BY node_id ORDER BY seq LIMIT $3"
    };
}

macro_rules! changed_nodes {
    ($backend:ident) => {
        concat!(
            "SELECT ",
            node_columns!(),
            " FROM nodes WHERE owner_id = $1 AND id ",
            in_ids!($backend, "$2"),
            " AND ",
            visible!("nodes")
        )
    };
}

impl Db {
    pub async fn changes(
        &self,
        owner: UserId,
        since: Option<i64>,
        limit: i64,
    ) -> Result<ChangesSince, DbError> {
        let pruned = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, i64>(
            "SELECT through FROM node_changes_pruned WHERE owner_id = $1",
        )
        .bind(owner)
        .fetch_optional(pool)
        .await)?
        .unwrap_or(0);
        let Some(since) = since else {
            let end = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<
                _,
                Option<i64>,
            >(
                "SELECT max(seq) FROM node_changes WHERE owner_id = $1",
            )
            .bind(owner)
            .fetch_one(pool)
            .await)?;
            return Ok(ChangesSince::Kept(ChangeBatch {
                changes: Vec::new(),
                cursor: end.unwrap_or(0).max(pruned),
                more: false,
            }));
        };
        if since < pruned {
            return Ok(ChangesSince::Pruned);
        }
        let mut latest = on_backend!(
            self.backend.reader(),
            postgres: latest_changes!(postgres),
            sqlite: latest_changes!(sqlite),
            |pool, sql| sqlx::query_as::<_, (NodeId, i64, Option<Uuid>)>(sql)
                .bind(owner)
                .bind(since)
                .bind(limit + 1)
                .fetch_all(pool)
                .await
        )?;
        let more = latest.len() > usize::try_from(limit).unwrap_or(usize::MAX);
        latest.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        let ids = latest.iter().map(|(id, _, _)| id).collect::<IdList>();
        let mut nodes = on_backend!(
            self.backend.reader(),
            postgres: changed_nodes!(postgres),
            sqlite: changed_nodes!(sqlite),
            |pool, sql| sqlx::query_as::<_, Node>(sql)
                .bind(owner)
                .bind(&ids)
                .fetch_all(pool)
                .await
        )?;
        let cursor = latest.last().map_or(since, |(_, seq, _)| *seq);
        let changes = latest
            .into_iter()
            .map(|(id, seq, device_id)| {
                let node = nodes
                    .iter()
                    .position(|node| node.id == id)
                    .map(|at| nodes.swap_remove(at));
                NodeChange {
                    seq,
                    id,
                    node,
                    device_id,
                }
            })
            .collect();
        Ok(ChangesSince::Kept(ChangeBatch {
            changes,
            cursor,
            more,
        }))
    }

    pub async fn compact_changes(&self) -> Result<u64, DbError> {
        let dropped = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM node_changes AS c WHERE EXISTS ( \
                 SELECT 1 FROM node_changes later \
                 WHERE later.owner_id = c.owner_id AND later.node_id = c.node_id \
                 AND later.seq > c.seq \
             )",
        )
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(dropped)
    }

    pub async fn prune_changes(&self, before: OffsetDateTime) -> Result<u64, DbError> {
        let mut tx = DbTx::begin(&self.backend, None).await?;
        let pruned = match tx.conn() {
            Either::Postgres(conn) => {
                let pruned = sqlx::query_scalar::<_, i64>(
                    "WITH dropped AS ( \
                         DELETE FROM node_changes WHERE changed_at < $1 RETURNING owner_id, seq \
                     ), marks AS ( \
                         INSERT INTO node_changes_pruned (owner_id, through) \
                         SELECT owner_id, max(seq) FROM dropped GROUP BY owner_id \
                         ON CONFLICT (owner_id) DO UPDATE \
                         SET through = GREATEST(node_changes_pruned.through, EXCLUDED.through) \
                     ) \
                     SELECT count(*) FROM dropped",
                )
                .bind(DbTime(before))
                .fetch_one(conn)
                .await?;
                u64::try_from(pruned).unwrap_or(0)
            }
            Either::Sqlite(conn) => prune_sqlite_changes(conn, DbTime(before)).await?,
        };
        tx.commit().await?;
        Ok(pruned)
    }
}

async fn prune_sqlite_changes(
    conn: &mut sqlx::SqliteConnection,
    before: DbTime,
) -> Result<u64, DbError> {
    sqlx::query(
        "INSERT INTO node_changes_pruned (owner_id, through) \
         SELECT owner_id, max(seq) FROM node_changes WHERE changed_at < $1 GROUP BY owner_id \
         ON CONFLICT (owner_id) DO UPDATE SET through = max(through, excluded.through)",
    )
    .bind(before)
    .execute(&mut *conn)
    .await?;
    let dropped = sqlx::query("DELETE FROM node_changes WHERE changed_at < $1")
        .bind(before)
        .execute(conn)
        .await?;
    Ok(dropped.rows_affected())
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use crate::{NewContent, NewNode, NodeKind};

    use super::*;

    async fn folder(db: &Db, owner: UserId, name: &str) -> Node {
        let new = NewNode {
            id: NodeId::new(),
            parent_id: None,
            kind: NodeKind::Folder,
            name: name.to_owned(),
            size: 0,
            sha256: None,
            mime: crate::FOLDER_MIME.to_owned(),
        };
        db.create_node(owner, new).await.expect("folder")
    }

    async fn file(db: &Db, owner: UserId, parent: Option<NodeId>, name: &str) -> Node {
        let content = NewContent {
            size: 1,
            sha256: vec![1],
            mime: "text/plain".to_owned(),
            modified_at: None,
        };
        let mut tx = db.transaction(owner).await.expect("tx");
        let file = tx.insert_file(parent, name, &content).await.expect("file");
        tx.commit().await.expect("commit");
        file
    }

    async fn rename(db: &Db, owner: UserId, node: &Node, name: &str) {
        let mut tx = db.transaction(owner).await.expect("tx");
        tx.relocate(node.id, node.parent_id, name, true)
            .await
            .expect("rename");
        tx.commit().await.expect("commit");
    }

    async fn read(db: &Db, owner: UserId, since: Option<i64>, limit: i64) -> ChangeBatch {
        match db.changes(owner, since, limit).await.expect("changes") {
            ChangesSince::Kept(batch) => batch,
            ChangesSince::Pruned => panic!("the changes were pruned"),
        }
    }

    async fn cursor(db: &Db, owner: UserId) -> i64 {
        read(db, owner, None, 100).await.cursor
    }

    fn ids(batch: &ChangeBatch) -> Vec<NodeId> {
        batch.changes.iter().map(|change| change.id).collect()
    }

    on_both_backends!(
        a_node_changed_twice_is_listed_once_with_its_current_state,
        changes_are_paged_and_scoped_to_their_owner,
        compacting_keeps_the_latest_entry_of_each_node,
        reading_from_before_a_prune_is_refused,
        a_change_names_the_device_that_made_it_last,
    );

    async fn a_node_changed_twice_is_listed_once_with_its_current_state(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let start = cursor(&db, alice).await;
        let node = file(&db, alice, None, "a.txt").await;
        rename(&db, alice, &node, "b.txt").await;
        let batch = read(&db, alice, Some(start), 100).await;
        assert_eq!(ids(&batch), [node.id]);
        let current = batch.changes[0].node.as_ref().expect("live");
        assert_eq!(current.name, "b.txt");
        assert!(!batch.more);
        assert_eq!(batch.cursor, batch.changes[0].seq);
        assert_eq!(cursor(&db, alice).await, batch.cursor);
    }

    #[sqlx::test(migrations = "../../migrations/postgres")]
    async fn binned_and_deleted_nodes_read_as_deleted(pool: PgPool) {
        let db = Db::from_pool(pool);
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let dir = folder(&db, alice, "dir").await;
        let inner = file(&db, alice, Some(dir.id), "a.txt").await;
        let start = cursor(&db, alice).await;
        let mut tx = db.transaction(alice).await.expect("tx");
        let trash = tx.special_folders().await.expect("folders").trash_id;
        tx.bin(&dir, trash).await.expect("bin");
        tx.commit().await.expect("commit");
        let batch = read(&db, alice, Some(start), 100).await;
        let changed = ids(&batch);
        assert_eq!(changed.len(), 2);
        assert!(changed.contains(&dir.id) && changed.contains(&inner.id));
        assert!(batch.changes.iter().all(|change| change.node.is_none()));
    }

    async fn changes_are_paged_and_scoped_to_their_owner(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let bob = db
            .create_user(crate::TenantId::DEFAULT, "bob", "x")
            .await
            .expect("bob")
            .id;
        let start = cursor(&db, alice).await;
        let first = file(&db, alice, None, "1.txt").await;
        file(&db, bob, None, "bob.txt").await;
        let second = file(&db, alice, None, "2.txt").await;
        let page = read(&db, alice, Some(start), 1).await;
        assert_eq!((ids(&page), page.more), (vec![first.id], true));
        let next = read(&db, alice, Some(page.cursor), 1).await;
        assert_eq!((ids(&next), next.more), (vec![second.id], false));
        let empty = read(&db, alice, Some(next.cursor), 1).await;
        assert_eq!((empty.changes.len(), empty.cursor), (0, next.cursor));
    }

    async fn compacting_keeps_the_latest_entry_of_each_node(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let start = cursor(&db, alice).await;
        let renamed = file(&db, alice, None, "a.txt").await;
        let kept = file(&db, alice, None, "b.txt").await;
        let middle = cursor(&db, alice).await;
        rename(&db, alice, &renamed, "c.txt").await;
        let before = read(&db, alice, Some(start), 100).await;
        let since_middle = read(&db, alice, Some(middle), 100).await;

        let dropped = db.compact_changes().await.expect("compact");

        assert!(dropped > 0);
        let after = read(&db, alice, Some(start), 100).await;
        assert_eq!(ids(&after), ids(&before));
        assert_eq!(after.cursor, before.cursor);
        assert_eq!(
            ids(&read(&db, alice, Some(middle), 100).await),
            ids(&since_middle)
        );
        assert!(ids(&after).contains(&kept.id));
        assert_eq!(db.compact_changes().await.expect("again"), 0);
    }

    async fn reading_from_before_a_prune_is_refused(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let start = cursor(&db, alice).await;
        file(&db, alice, None, "a.txt").await;
        let pruned = db
            .prune_changes(OffsetDateTime::now_utc() + time::Duration::seconds(1))
            .await
            .expect("prune");
        assert!(pruned > 0);
        assert!(matches!(
            db.changes(alice, Some(start), 100).await,
            Ok(ChangesSince::Pruned)
        ));
        let end = cursor(&db, alice).await;
        assert!(end > start);
        let batch = read(&db, alice, Some(end), 100).await;
        assert!(batch.changes.is_empty());
    }

    async fn a_change_names_the_device_that_made_it_last(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let start = cursor(&db, alice).await;
        let laptop = Uuid::now_v7();
        let first = folder(&db.on_device(Some(laptop)), alice, "a").await;
        let second = folder(&db.on_device(Some(laptop)), alice, "b").await;
        rename(&db, alice, &second, "c").await;

        let batch = read(&db, alice, Some(start), 100).await;

        let devices: Vec<(NodeId, Option<Uuid>)> = batch
            .changes
            .iter()
            .map(|change| (change.id, change.device_id))
            .collect();
        assert_eq!(devices, [(first.id, Some(laptop)), (second.id, None)]);
    }
}
