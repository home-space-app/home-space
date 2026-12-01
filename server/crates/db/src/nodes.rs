use uuid::Uuid;

use crate::{Db, DbError, Node, NodeId, NodeKind, UserId, backend::Conn, params::IdList};

pub const FOLDER_MIME: &str = "inode/directory";

macro_rules! folder_exists {
    () => {
        concat!(
            "SELECT EXISTS (SELECT 1 FROM nodes \
             WHERE id = $1 AND owner_id = $2 AND kind = 'folder' AND ",
            visible!("nodes"),
            ")"
        )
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

mod locks;
#[cfg(test)]
mod tests;
mod types;
mod writes;
pub use types::{DeletedNodes, NewContent, NewNode, NodeProperties};
pub use writes::FileState;

impl Db {
    pub async fn create_node(&self, owner: UserId, new: NewNode) -> Result<Node, DbError> {
        let mut tx = self.begin().await?;
        require_folder(tx.conn(), owner, new.parent_id).await?;
        let node = on_backend!(tx.conn(), |conn| sqlx::query_as::<_, Node>(concat!(
            "INSERT INTO nodes (id, owner_id, parent_id, kind, name, size, sha256, mime, \
             edited_on, blob_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(new.id)
        .bind(owner)
        .bind(new.parent_id)
        .bind(new.kind)
        .bind(new.name)
        .bind(new.size)
        .bind(new.sha256)
        .bind(new.mime)
        .bind(self.device)
        .bind((new.kind == NodeKind::File).then_some(new.id.0))
        .fetch_one(conn)
        .await)?;
        tx.commit().await?;
        Ok(node)
    }

    pub async fn get_node(&self, owner: UserId, id: NodeId) -> Result<Node, DbError> {
        let node = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, Node>(
            concat!(
                "SELECT ",
                node_columns!(),
                " FROM nodes WHERE id = $1 AND owner_id = $2 AND ",
                visible!("nodes")
            )
        )
        .bind(id)
        .bind(owner)
        .fetch_one(pool)
        .await)?;
        Ok(node)
    }

    pub async fn list_children(
        &self,
        owner: UserId,
        parent_id: Option<NodeId>,
    ) -> Result<Vec<Node>, DbError> {
        self.require_folder(owner, parent_id).await?;
        let nodes = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, Node>(
            concat!(
                "SELECT ",
                node_columns!(),
                " FROM nodes \
                 WHERE owner_id = $1 AND parent_id IS NOT DISTINCT FROM $2 AND ",
                visible!("nodes"),
                " ORDER BY kind, ",
                name_order!("name")
            )
        )
        .bind(owner)
        .bind(parent_id)
        .fetch_all(pool)
        .await)?;
        Ok(nodes)
    }

    pub async fn list_ancestors(&self, owner: UserId, id: NodeId) -> Result<Vec<Node>, DbError> {
        let node = self.get_node(owner, id).await?;
        let ancestors = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, Node>(
            concat!(
                "WITH RECURSIVE chain AS ( \
                     SELECT ",
                node_columns!(),
                ", 1 AS depth FROM nodes WHERE id = $1 AND owner_id = $2 \
                     UNION ALL \
                     SELECT ",
                "n.id, n.owner_id, n.parent_id, n.kind, n.name, n.size, n.sha256, n.mime, \
                     n.version, n.created_at, n.updated_at, n.edited_on, n.blob_id, c.depth + 1 \
                     FROM nodes n JOIN chain c ON n.id = c.parent_id AND n.owner_id = $2 \
                 ) SELECT ",
                node_columns!(),
                " FROM chain ORDER BY depth DESC"
            )
        )
        .bind(node.parent_id)
        .bind(owner)
        .fetch_all(pool)
        .await)?;
        Ok(ancestors)
    }

    pub async fn node_properties(
        &self,
        owner: UserId,
        id: NodeId,
    ) -> Result<NodeProperties, DbError> {
        self.get_node(owner, id).await?;
        let properties = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            NodeProperties,
        >(
            "SELECT source_device FROM node_properties WHERE node_id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await)?;
        Ok(properties.unwrap_or_default())
    }

    pub async fn delete_node(&self, owner: UserId, id: NodeId) -> Result<DeletedNodes, DbError> {
        let mut tx = self.begin().await?;
        let files = on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, NodeId>(
            "WITH RECURSIVE subtree AS ( \
                 SELECT id, kind FROM nodes WHERE id = $1 AND owner_id = $2 \
                 UNION ALL \
                 SELECT n.id, n.kind FROM nodes n JOIN subtree s ON n.parent_id = s.id \
             ) SELECT id FROM subtree WHERE kind = 'file'",
        )
        .bind(id)
        .bind(owner)
        .fetch_all(conn)
        .await)?;
        let blobs = on_backend!(
            tx.conn(),
            postgres: blobs_of_files!(postgres),
            sqlite: blobs_of_files!(sqlite),
            |conn, sql| sqlx::query_scalar::<_, Uuid>(sql)
                .bind(owner)
                .bind(files.iter().collect::<IdList>())
                .fetch_all(conn)
                .await
        )?;
        let deleted = on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM nodes WHERE id = $1 AND owner_id = $2"
        )
        .bind(id)
        .bind(owner)
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        if deleted == 0 {
            return Err(DbError::NotFound);
        }
        tx.commit().await?;
        Ok(DeletedNodes { files, blobs })
    }

    async fn require_folder(&self, owner: UserId, id: Option<NodeId>) -> Result<(), DbError> {
        let Some(id) = id else {
            return Ok(());
        };
        let exists = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, bool>(
            folder_exists!()
        )
        .bind(id)
        .bind(owner)
        .fetch_one(pool)
        .await)?;
        found(exists)
    }
}

pub(crate) async fn require_folder(
    conn: Conn<'_>,
    owner: UserId,
    id: Option<NodeId>,
) -> Result<(), DbError> {
    let Some(id) = id else {
        return Ok(());
    };
    let exists = on_backend!(conn, |conn| sqlx::query_scalar::<_, bool>(folder_exists!())
        .bind(id)
        .bind(owner)
        .fetch_one(conn)
        .await)?;
    found(exists)
}

fn found(exists: bool) -> Result<(), DbError> {
    if exists {
        Ok(())
    } else {
        Err(DbError::NotFound)
    }
}
