use time::OffsetDateTime;
use uuid::Uuid;

use crate::{DbError, FOLDER_MIME, NewContent, Node, NodeId, Tx, params::DbTime};

macro_rules! edited_on_new_content {
    ($sha256:literal, $device:literal) => {
        concat!(
            "edited_on = CASE WHEN sha256 IS DISTINCT FROM ",
            $sha256,
            " THEN ",
            $device,
            " ELSE edited_on END"
        )
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileState {
    pub blob_id: Option<Uuid>,
    pub size: i64,
    pub sha256: Option<Vec<u8>>,
    pub mime: String,
    pub version: i32,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

impl Tx {
    pub async fn insert_folder(
        &mut self,
        parent: Option<NodeId>,
        name: &str,
    ) -> Result<Node, DbError> {
        self.require_folder(parent).await?;
        let node = on_backend!(self.conn.conn(), |conn| sqlx::query_as::<_, Node>(concat!(
            "INSERT INTO nodes (id, owner_id, parent_id, kind, name, size, mime, edited_on) \
             VALUES ($1, $2, $3, 'folder', $4, 0, $5, $6) RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(NodeId::new())
        .bind(self.owner)
        .bind(parent)
        .bind(name)
        .bind(FOLDER_MIME)
        .bind(self.device)
        .fetch_one(conn)
        .await)?;
        Ok(node)
    }

    pub async fn insert_file(
        &mut self,
        parent: Option<NodeId>,
        name: &str,
        content: &NewContent,
    ) -> Result<Node, DbError> {
        let node = on_backend!(self.conn.conn(), |conn| {
            sqlx::query_as::<_, Node>(concat!(
            "INSERT INTO nodes (id, owner_id, parent_id, kind, name, size, sha256, mime, \
             created_at, updated_at, edited_on, blob_id) \
             VALUES ($1, $2, $3, 'file', $4, $5, $6, $7, $8, COALESCE($9, $8), $10, $11) RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(NodeId::new())
        .bind(self.owner)
        .bind(parent)
        .bind(name)
        .bind(content.size)
        .bind(&content.sha256)
        .bind(&content.mime)
        .bind(DbTime::now())
        .bind(content.modified_at.map(DbTime))
        .bind(self.device)
        .bind(content.blob_id)
        .fetch_one(conn)
        .await
        })?;
        Ok(node)
    }

    pub async fn relocate(
        &mut self,
        id: NodeId,
        parent: Option<NodeId>,
        name: &str,
        touch: bool,
    ) -> Result<Node, DbError> {
        let node = on_backend!(self.conn.conn(), |conn| sqlx::query_as::<_, Node>(concat!(
            "UPDATE nodes SET name = $3, parent_id = $4, trashed_at = NULL, \
             updated_at = CASE WHEN $5 THEN $6 ELSE updated_at END \
             WHERE id = $1 AND owner_id = $2 RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(id)
        .bind(self.owner)
        .bind(name)
        .bind(parent)
        .bind(touch)
        .bind(DbTime::now())
        .fetch_one(conn)
        .await)?;
        Ok(node)
    }

    pub async fn set_dates(
        &mut self,
        id: NodeId,
        created_at: OffsetDateTime,
        updated_at: OffsetDateTime,
    ) -> Result<Node, DbError> {
        let node = on_backend!(self.conn.conn(), |conn| sqlx::query_as::<_, Node>(concat!(
            "UPDATE nodes SET created_at = $3, updated_at = $4 \
             WHERE id = $1 AND owner_id = $2 RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(id)
        .bind(self.owner)
        .bind(DbTime(created_at))
        .bind(DbTime(updated_at))
        .fetch_one(conn)
        .await)?;
        Ok(node)
    }

    /// Turns the file's current content into a version: the version takes the file's blob.
    pub async fn archive_current(&mut self, file: &Node) -> Result<Uuid, DbError> {
        let id = Uuid::now_v7();
        let blob_id = file.blob_id.ok_or(DbError::Invalid)?;
        on_backend!(self.conn.conn(), |conn| sqlx::query(
            "INSERT INTO file_versions \
             (id, node_id, owner_id, version, size, sha256, mime, modified_at, edited_on, \
             blob_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(id)
        .bind(file.id)
        .bind(self.owner)
        .bind(file.version)
        .bind(file.size)
        .bind(file.sha256.clone().unwrap_or_default())
        .bind(&file.mime)
        .bind(DbTime(file.updated_at))
        .bind(file.edited_on)
        .bind(blob_id)
        .execute(conn)
        .await
        .map(drop))?;
        Ok(id)
    }

    pub async fn insert_version(
        &mut self,
        file: NodeId,
        version: i32,
        content: &NewContent,
        modified_at: OffsetDateTime,
    ) -> Result<Uuid, DbError> {
        let id = Uuid::now_v7();
        on_backend!(self.conn.conn(), |conn| sqlx::query(
            "INSERT INTO file_versions \
             (id, node_id, owner_id, version, size, sha256, mime, modified_at, edited_on, \
             blob_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(id)
        .bind(file)
        .bind(self.owner)
        .bind(version)
        .bind(content.size)
        .bind(&content.sha256)
        .bind(&content.mime)
        .bind(DbTime(modified_at))
        .bind(self.device)
        .bind(content.blob_id)
        .execute(conn)
        .await
        .map(drop))?;
        Ok(id)
    }

    pub async fn bump_version(&mut self, file: NodeId) -> Result<Node, DbError> {
        let node = on_backend!(self.conn.conn(), |conn| sqlx::query_as::<_, Node>(concat!(
            "UPDATE nodes SET version = version + 1 WHERE id = $1 AND owner_id = $2 RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(file)
        .bind(self.owner)
        .fetch_one(conn)
        .await)?;
        Ok(node)
    }

    /// Changes only a file's media type, e.g. when a rename or a repeated upload tells more
    /// about it than the type it was stored with. Its content and version stay as they are.
    pub async fn set_mime(&mut self, file: NodeId, mime: &str) -> Result<Node, DbError> {
        let node = on_backend!(self.conn.conn(), |conn| sqlx::query_as::<_, Node>(concat!(
            "UPDATE nodes SET mime = $3 WHERE id = $1 AND owner_id = $2 RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(file)
        .bind(self.owner)
        .bind(mime)
        .fetch_one(conn)
        .await)?;
        Ok(node)
    }

    pub async fn set_content(
        &mut self,
        file: NodeId,
        content: &NewContent,
    ) -> Result<Node, DbError> {
        let node = on_backend!(self.conn.conn(), |conn| sqlx::query_as::<_, Node>(concat!(
            "UPDATE nodes SET size = $3, sha256 = $4, mime = $5, version = version + 1, \
             updated_at = COALESCE($6, $7), blob_id = $9, ",
            edited_on_new_content!("$4", "$8"),
            " WHERE id = $1 AND owner_id = $2 RETURNING ",
            node_columns!()
        ))
        .bind(file)
        .bind(self.owner)
        .bind(content.size)
        .bind(&content.sha256)
        .bind(&content.mime)
        .bind(content.modified_at.map(DbTime))
        .bind(DbTime::now())
        .bind(self.device)
        .bind(content.blob_id)
        .fetch_one(conn)
        .await)?;
        Ok(node)
    }

    pub async fn absorb(
        &mut self,
        source: NodeId,
        into: NodeId,
        version_offset: i32,
        state: &FileState,
    ) -> Result<Node, DbError> {
        on_backend!(self.conn.conn(), |conn| sqlx::query(
            "UPDATE file_versions SET node_id = $3, version = version + $4 \
             WHERE node_id = $1 AND owner_id = $2",
        )
        .bind(source)
        .bind(self.owner)
        .bind(into)
        .bind(version_offset)
        .execute(conn)
        .await
        .map(drop))?;
        on_backend!(self.conn.conn(), |conn| sqlx::query(
            "DELETE FROM nodes WHERE id = $1 AND owner_id = $2"
        )
        .bind(source)
        .bind(self.owner)
        .execute(conn)
        .await
        .map(drop))?;
        let node = on_backend!(self.conn.conn(), |conn| sqlx::query_as::<_, Node>(concat!(
            "UPDATE nodes SET size = $3, sha256 = $4, mime = $5, version = $6, \
             created_at = $7, updated_at = $8, blob_id = $10, ",
            edited_on_new_content!("$4", "$9"),
            " WHERE id = $1 AND owner_id = $2 RETURNING ",
            node_columns!()
        ))
        .bind(into)
        .bind(self.owner)
        .bind(state.size)
        .bind(&state.sha256)
        .bind(&state.mime)
        .bind(state.version)
        .bind(DbTime(state.created_at))
        .bind(DbTime(state.updated_at))
        .bind(self.device)
        .bind(state.blob_id)
        .fetch_one(conn)
        .await)?;
        Ok(node)
    }

    pub async fn remove_if_empty(&mut self, folder: NodeId) -> Result<bool, DbError> {
        let removed = on_backend!(self.conn.conn(), |conn| sqlx::query(
            "DELETE FROM nodes WHERE id = $1 AND owner_id = $2 \
             AND NOT EXISTS (SELECT 1 FROM nodes child WHERE child.parent_id = $1)",
        )
        .bind(folder)
        .bind(self.owner)
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(removed > 0)
    }

    pub async fn record_source_device(&mut self, file: NodeId) -> Result<(), DbError> {
        on_backend!(self.conn.conn(), |conn| sqlx::query(
            "INSERT INTO node_properties (node_id, source_device) \
             SELECT $1, name FROM devices \
             WHERE user_id = $2 AND id = $3 \
             ON CONFLICT (node_id) DO UPDATE SET source_device = EXCLUDED.source_device",
        )
        .bind(file)
        .bind(self.owner)
        .bind(self.device)
        .execute(conn)
        .await
        .map(drop))?;
        Ok(())
    }
}
