use sqlx::{FromRow, PgConnection, SqliteConnection};
use time::OffsetDateTime;

use crate::{
    Db, DbError, DeletedNodes, Node, NodeId, Tx, UserId,
    backend::{Conn, Either},
    params::{DbTime, IdList},
};

pub const LOST_AND_FOUND: &str = "Lost & Found";

macro_rules! prefixed_node_columns {
    () => {
        "n.id, n.owner_id, n.parent_id, n.kind, n.name, n.size, n.sha256, n.mime, n.version, \
         n.created_at, n.updated_at, n.edited_on, n.blob_id"
    };
}

macro_rules! subtree_with_paths {
    ($start:literal) => {
        concat!(
            "WITH RECURSIVE subtree AS ( \
                 SELECT id, kind, ",
            $start,
            " || '/' || name AS path FROM nodes \
                 WHERE id = $1 AND owner_id = $2 \
                 UNION ALL \
                 SELECT n.id, n.kind, s.path || '/' || n.name \
                 FROM nodes n JOIN subtree s ON n.parent_id = s.id \
             )"
        )
    };
}

macro_rules! known_nodes {
    ($backend:ident) => {
        concat!(
            "SELECT count(*) FROM nodes WHERE id ",
            in_ids!($backend, "$1"),
            " AND owner_id = $2 AND (trashed_at IS NOT NULL OR ",
            visible!("nodes"),
            ")"
        )
    };
}

macro_rules! binned_nodes {
    (postgres) => {
        concat!(binned_nodes!(postgres, ""), " FOR UPDATE OF n")
    };
    (sqlite) => {
        binned_nodes!(sqlite, "")
    };
    ($backend:ident, "") => {
        concat!(
            "SELECT ",
            prefixed_node_columns!(),
            ", t.original_path, n.trashed_at \
             FROM nodes n JOIN trash_entries t ON t.node_id = n.id \
             WHERE n.id ",
            in_ids!($backend, "$1"),
            " AND n.owner_id = $2 AND n.trashed_at IS NOT NULL \
             ORDER BY n.trashed_at, t.original_path, n.id"
        )
    };
}

macro_rules! forget_trash_entries {
    ($backend:ident) => {
        concat!(
            "DELETE FROM trash_entries WHERE node_id ",
            in_ids!($backend, "$1"),
            " AND EXISTS (SELECT 1 FROM nodes n \
                 WHERE n.id = trash_entries.node_id AND n.owner_id = $2)"
        )
    };
}

macro_rules! protected_files_below {
    ($backend:ident) => {
        concat!(
            "WITH RECURSIVE subtree AS ( \
                 SELECT id, kind FROM nodes WHERE id = $1 AND owner_id = $2 \
                 UNION ALL \
                 SELECT n.id, n.kind FROM nodes n JOIN subtree s ON n.parent_id = s.id \
             ) SELECT s.id FROM subtree s \
             WHERE s.kind = 'file' AND ",
            in_protected_folder!($backend, "s")
        )
    };
}

macro_rules! binned_files {
    (postgres) => {
        concat!(binned_files!(sqlite), " FOR UPDATE")
    };
    (sqlite) => {
        "SELECT id FROM nodes \
         WHERE owner_id = $1 AND trashed_at IS NOT NULL AND ($2 IS NULL OR id = $2)"
    };
}

macro_rules! blobs_of_files {
    ($backend:ident) => {
        concat!(
            "SELECT blob_id FROM file_versions WHERE owner_id = $1 AND node_id ",
            in_ids!($backend, "$2"),
            " UNION ALL SELECT blob_id FROM nodes WHERE owner_id = $1 AND blob_id IS NOT NULL \
             AND id ",
            in_ids!($backend, "$2")
        )
    };
}

macro_rules! delete_files {
    ($backend:ident) => {
        concat!(
            "DELETE FROM nodes WHERE owner_id = $1 AND id ",
            in_ids!($backend, "$2")
        )
    };
}

macro_rules! unindex_files {
    ($backend:ident) => {
        concat!(
            "DELETE FROM search_entries WHERE node_id ",
            in_ids!($backend, "$1")
        )
    };
}

macro_rules! move_files_to_trash {
    ($backend:ident) => {
        concat!(
            "UPDATE nodes SET parent_id = $3, trashed_at = $4 \
             WHERE owner_id = $1 AND id ",
            in_ids!($backend, "$2"),
            " RETURNING ",
            node_columns!()
        )
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, FromRow)]
pub struct SpecialFolders {
    pub trash_id: NodeId,
    pub lost_and_found_id: NodeId,
}

#[derive(Clone, Debug, FromRow)]
pub struct TrashedNode {
    #[sqlx(flatten)]
    pub node: Node,
    pub original_path: String,
    pub trashed_at: OffsetDateTime,
}

impl Db {
    pub async fn special_folders(&self, owner: UserId) -> Result<SpecialFolders, DbError> {
        let folders = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            SpecialFolders,
        >(SPECIAL_FOLDERS)
        .bind(owner)
        .fetch_one(pool)
        .await)?;
        Ok(folders)
    }

    pub async fn list_trash(&self, owner: UserId) -> Result<Vec<TrashedNode>, DbError> {
        let items = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, TrashedNode>(concat!(
                "SELECT ",
                prefixed_node_columns!(),
                ", t.original_path, n.trashed_at \
                 FROM nodes n JOIN trash_entries t ON t.node_id = n.id \
                 WHERE n.owner_id = $1 AND n.trashed_at IS NOT NULL \
                 ORDER BY n.trashed_at DESC, t.original_path, n.id"
            ))
            .bind(owner)
            .fetch_all(pool)
            .await
        })?;
        Ok(items)
    }

    pub async fn empty_trash(&self, owner: UserId) -> Result<DeletedNodes, DbError> {
        let mut tx = self.begin().await?;
        let deleted = delete_binned(tx.conn(), owner, None).await?;
        tx.commit().await?;
        Ok(deleted)
    }

    pub async fn purge_trashed(&self, owner: UserId, id: NodeId) -> Result<DeletedNodes, DbError> {
        let mut tx = self.begin().await?;
        let deleted = delete_binned(tx.conn(), owner, Some(id)).await?;
        if deleted.files.is_empty() {
            return Err(DbError::NotFound);
        }
        tx.commit().await?;
        Ok(deleted)
    }
}

const SPECIAL_FOLDERS: &str =
    "SELECT trash_id, lost_and_found_id FROM user_folders WHERE user_id = $1";

impl Tx {
    pub async fn special_folders(&mut self) -> Result<SpecialFolders, DbError> {
        let folders = on_backend!(self.conn.conn(), |conn| {
            sqlx::query_as::<_, SpecialFolders>(SPECIAL_FOLDERS)
                .bind(self.owner)
                .fetch_one(conn)
                .await
        })?;
        Ok(folders)
    }

    pub async fn bin(
        &mut self,
        node: &Node,
        trash_id: NodeId,
    ) -> Result<(Vec<Node>, DeletedNodes), DbError> {
        let purged = purge_protected_files(self.conn.conn(), self.owner, node.id).await?;
        let binned = bin_subtree(self.conn.conn(), self.owner, node, trash_id).await?;
        on_backend!(self.conn.conn(), |conn| sqlx::query(
            "DELETE FROM nodes WHERE id = $1 AND owner_id = $2 AND kind = 'folder'"
        )
        .bind(node.id)
        .bind(self.owner)
        .execute(conn)
        .await
        .map(drop))?;
        Ok((binned, purged))
    }

    pub async fn lock_binned(&mut self, ids: &[NodeId]) -> Result<Vec<TrashedNode>, DbError> {
        let mut unique = ids.to_vec();
        unique.sort_unstable_by_key(|id| id.0);
        unique.dedup();
        let unique_ids = unique.iter().collect::<IdList>();
        let known = on_backend!(
            self.conn.conn(),
            postgres: known_nodes!(postgres),
            sqlite: known_nodes!(sqlite),
            |conn, sql| sqlx::query_scalar::<_, i64>(sql)
                .bind(&unique_ids)
                .bind(self.owner)
                .fetch_one(conn)
                .await
        )?;
        if usize::try_from(known).ok() != Some(unique.len()) {
            return Err(DbError::NotFound);
        }
        let binned = on_backend!(
            self.conn.conn(),
            postgres: binned_nodes!(postgres),
            sqlite: binned_nodes!(sqlite),
            |conn, sql| sqlx::query_as::<_, TrashedNode>(sql)
                .bind(&unique_ids)
                .bind(self.owner)
                .fetch_all(conn)
                .await
        )?;
        Ok(binned)
    }

    pub async fn forget_trash_entries(&mut self, ids: &[NodeId]) -> Result<(), DbError> {
        let ids = ids.iter().collect::<IdList>();
        on_backend!(
            self.conn.conn(),
            postgres: forget_trash_entries!(postgres),
            sqlite: forget_trash_entries!(sqlite),
            |conn, sql| sqlx::query(sql)
                .bind(&ids)
                .bind(self.owner)
                .execute(conn)
                .await
                .map(drop)
        )?;
        Ok(())
    }
}

async fn bin_subtree(
    mut conn: Conn<'_>,
    owner: UserId,
    node: &Node,
    trash_id: NodeId,
) -> Result<Vec<Node>, DbError> {
    let directory = on_backend!(conn.reborrow(), |conn| sqlx::query_scalar::<_, String>(
        "WITH RECURSIVE chain AS ( \
             SELECT id, parent_id, name, 1 AS depth FROM nodes \
             WHERE id = $1 AND owner_id = $2 \
             UNION ALL \
             SELECT n.id, n.parent_id, n.name, c.depth + 1 \
             FROM nodes n JOIN chain c ON n.id = c.parent_id AND n.owner_id = $2 \
             ) SELECT name FROM chain ORDER BY depth DESC",
    )
    .bind(node.parent_id)
    .bind(owner)
    .fetch_all(conn)
    .await)?
    .iter()
    .fold(String::new(), |path, name| format!("{path}/{name}"));
    match conn {
        Either::Postgres(conn) => {
            bin_subtree_at_once(conn, owner, node, &directory, trash_id).await
        }
        Either::Sqlite(conn) => bin_subtree_in_steps(conn, owner, node, &directory, trash_id).await,
    }
}

async fn bin_subtree_at_once(
    conn: &mut PgConnection,
    owner: UserId,
    node: &Node,
    directory: &str,
    trash_id: NodeId,
) -> Result<Vec<Node>, DbError> {
    let trashed = sqlx::query_as::<_, Node>(concat!(
        subtree_with_paths!("$3::text"),
        ", files AS ( \
             SELECT id, path FROM subtree WHERE kind = 'file' \
             ), entries AS ( \
             INSERT INTO trash_entries (node_id, original_path) SELECT id, path FROM files \
             ), unindexed AS ( \
             DELETE FROM search_entries WHERE node_id IN (SELECT id FROM files) \
             ) \
             UPDATE nodes n SET parent_id = $4, trashed_at = now() \
             WHERE n.id IN (SELECT id FROM files) RETURNING ",
        prefixed_node_columns!(),
        ""
    ))
    .bind(node.id)
    .bind(owner)
    .bind(directory)
    .bind(trash_id)
    .fetch_all(conn)
    .await?;
    Ok(trashed)
}

async fn bin_subtree_in_steps(
    conn: &mut SqliteConnection,
    owner: UserId,
    node: &Node,
    directory: &str,
    trash_id: NodeId,
) -> Result<Vec<Node>, DbError> {
    let files = sqlx::query_scalar::<_, NodeId>(concat!(
        subtree_with_paths!("$3"),
        " SELECT id FROM subtree WHERE kind = 'file'"
    ))
    .bind(node.id)
    .bind(owner)
    .bind(directory)
    .fetch_all(&mut *conn)
    .await?;
    sqlx::query(concat!(
        subtree_with_paths!("$3"),
        " INSERT INTO trash_entries (node_id, original_path) \
         SELECT id, path FROM subtree WHERE kind = 'file'"
    ))
    .bind(node.id)
    .bind(owner)
    .bind(directory)
    .execute(&mut *conn)
    .await?;
    let ids = files.iter().collect::<IdList>();
    sqlx::query(unindex_files!(sqlite))
        .bind(&ids)
        .execute(&mut *conn)
        .await?;
    let trashed = sqlx::query_as::<_, Node>(move_files_to_trash!(sqlite))
        .bind(owner)
        .bind(&ids)
        .bind(trash_id)
        .bind(DbTime::now())
        .fetch_all(conn)
        .await?;
    Ok(trashed)
}

async fn purge_protected_files(
    mut conn: Conn<'_>,
    owner: UserId,
    node: NodeId,
) -> Result<DeletedNodes, DbError> {
    let files = on_backend!(
        conn.reborrow(),
        postgres: protected_files_below!(postgres),
        sqlite: protected_files_below!(sqlite),
        |conn, sql| sqlx::query_scalar::<_, NodeId>(sql)
            .bind(node)
            .bind(owner)
            .fetch_all(conn)
            .await
    )?;
    if files.is_empty() {
        return Ok(DeletedNodes::default());
    }
    delete_files(conn, owner, files).await
}

async fn delete_binned(
    mut conn: Conn<'_>,
    owner: UserId,
    only: Option<NodeId>,
) -> Result<DeletedNodes, DbError> {
    let files = on_backend!(
        conn.reborrow(),
        postgres: binned_files!(postgres),
        sqlite: binned_files!(sqlite),
        |conn, sql| sqlx::query_scalar::<_, NodeId>(sql)
            .bind(owner)
            .bind(only)
            .fetch_all(conn)
            .await
    )?;
    delete_files(conn, owner, files).await
}

async fn delete_files(
    mut conn: Conn<'_>,
    owner: UserId,
    files: Vec<NodeId>,
) -> Result<DeletedNodes, DbError> {
    let ids = files.iter().collect::<IdList>();
    let blobs = on_backend!(
        conn.reborrow(),
        postgres: blobs_of_files!(postgres),
        sqlite: blobs_of_files!(sqlite),
        |conn, sql| sqlx::query_scalar::<_, uuid::Uuid>(sql)
            .bind(owner)
            .bind(&ids)
            .fetch_all(conn)
            .await
    )?;
    on_backend!(
        conn,
        postgres: delete_files!(postgres),
        sqlite: delete_files!(sqlite),
        |conn, sql| sqlx::query(sql)
            .bind(owner)
            .bind(&ids)
            .execute(conn)
            .await
            .map(drop)
    )?;
    Ok(DeletedNodes { files, blobs })
}

#[cfg(test)]
mod tests {

    use crate::{
        NewNode, NodeKind, PrefixQuery,
        testing::{CountedTable, count_rows},
    };

    use super::*;

    fn a_query() -> PrefixQuery {
        ["a"].into_iter().collect()
    }

    async fn file(db: &Db, owner: UserId, parent: Option<NodeId>, name: &str) -> Node {
        let new = NewNode {
            id: NodeId::new(),
            parent_id: parent,
            kind: NodeKind::File,
            name: name.to_owned(),
            size: 0,
            sha256: None,
            mime: "text/plain".to_owned(),
        };
        db.create_node(owner, new).await.expect("file")
    }

    async fn bin(db: &Db, owner: UserId, node: &Node) {
        let mut tx = db.transaction(owner).await.expect("tx");
        let trash = tx.special_folders().await.expect("folders").trash_id;
        tx.bin(node, trash).await.expect("bin");
        tx.commit().await.expect("commit");
    }

    async fn restore(db: &Db, owner: UserId, node: &Node) {
        let mut tx = db.transaction(owner).await.expect("tx");
        let lost_and_found = tx
            .special_folders()
            .await
            .expect("folders")
            .lost_and_found_id;
        let binned = tx.lock_binned(&[node.id]).await.expect("binned");
        assert_eq!(binned.len(), 1);
        tx.relocate(node.id, Some(lost_and_found), &node.name, true)
            .await
            .expect("relocate");
        tx.forget_trash_entries(&[node.id]).await.expect("forget");
        tx.commit().await.expect("commit");
    }

    #[db::test]
    async fn users_get_a_hidden_trash_folder_named_after_its_id(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let folders = db.special_folders(alice).await.expect("folders");
        let name = on_backend!(db.backend.reader(), |pool| sqlx::query_scalar::<_, String>(
            "SELECT name FROM nodes WHERE id = $1"
        )
        .bind(folders.trash_id)
        .fetch_one(pool)
        .await)
        .expect("name");
        assert_eq!(name, format!(".recycle-bin-{}", folders.trash_id));
        let root = db.list_children(alice, None).await.expect("root");
        assert_eq!(
            root.iter().map(|node| node.id).collect::<Vec<_>>(),
            [folders.lost_and_found_id]
        );
    }

    #[db::test]
    async fn deleting_a_user_removes_their_nodes_and_special_folders(db: Db) {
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
        let binned = file(&db, alice, None, "binned.txt").await;
        file(&db, alice, None, "live.txt").await;
        file(&db, bob, None, "bobs.txt").await;
        bin(&db, alice, &binned).await;

        on_backend!(db.backend.writer(), |pool| sqlx::query(
            "DELETE FROM users WHERE id = $1"
        )
        .bind(alice)
        .execute(pool)
        .await
        .map(drop))
        .expect("delete user");

        let left = on_backend!(db.backend.reader(), |pool| sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM nodes WHERE owner_id = $1"
        )
        .bind(alice)
        .fetch_one(pool)
        .await)
        .expect("count");
        assert_eq!(left, 0);
        let entries = count_rows(&db, CountedTable::TrashEntries)
            .await
            .expect("count");
        assert_eq!(entries, 0);
        assert!(db.special_folders(bob).await.is_ok());
    }

    #[db::test]
    async fn trashing_removes_the_search_entries_and_restoring_allows_reindexing(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let node = file(&db, alice, None, "a.txt").await;
        db.upsert_name_entry(alice, node.id, "a txt")
            .await
            .expect("index");
        bin(&db, alice, &node).await;
        assert!(
            db.search_nodes(alice, &a_query(), 10)
                .await
                .expect("s")
                .is_empty()
        );
        assert!(
            db.nodes_missing_entries(10)
                .await
                .expect("m")
                .iter()
                .all(|n| n.id != node.id)
        );
        db.upsert_name_entry(alice, node.id, "a txt")
            .await
            .expect("index");
        assert!(
            db.search_nodes(alice, &a_query(), 10)
                .await
                .expect("s")
                .is_empty()
        );
        restore(&db, alice, &node).await;
        db.upsert_name_entry(alice, node.id, "a txt")
            .await
            .expect("index");
        assert_eq!(
            db.search_nodes(alice, &a_query(), 10)
                .await
                .expect("s")
                .len(),
            1
        );
    }
}
