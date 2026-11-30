use time::OffsetDateTime;
use uuid::Uuid;

use crate::{DEVICE_SETTING, DbError, FOLDER_MIME, NewContent, Node, NodeId, Tx, params::DbTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileState {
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
        let node = on_backend!(self.conn.conn(), |conn| sqlx::query_as::<_, Node>(concat!(
            "INSERT INTO nodes (id, owner_id, parent_id, kind, name, size, sha256, mime, \
             created_at, updated_at, edited_on) \
             VALUES ($1, $2, $3, 'file', $4, $5, $6, $7, $8, COALESCE($9, $8), $10) RETURNING ",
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
        .fetch_one(conn)
        .await)?;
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
        let node = sqlx::query_as::<_, Node>(concat!(
            "UPDATE nodes SET created_at = $3, updated_at = $4 \
             WHERE id = $1 AND owner_id = $2 RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(id)
        .bind(self.owner)
        .bind(created_at)
        .bind(updated_at)
        .fetch_one(self.conn.postgres()?)
        .await?;
        Ok(node)
    }

    pub async fn archive_current(&mut self, file: &Node) -> Result<Uuid, DbError> {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO file_versions \
             (id, node_id, owner_id, version, size, sha256, mime, modified_at, edited_on) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(id)
        .bind(file.id)
        .bind(self.owner)
        .bind(file.version)
        .bind(file.size)
        .bind(file.sha256.clone().unwrap_or_default())
        .bind(&file.mime)
        .bind(file.updated_at)
        .bind(file.edited_on)
        .execute(self.conn.postgres()?)
        .await?;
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
        sqlx::query(
            "INSERT INTO file_versions \
             (id, node_id, owner_id, version, size, sha256, mime, modified_at, edited_on) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NULLIF(current_setting($9, true), '')::uuid)",
        )
        .bind(id)
        .bind(file)
        .bind(self.owner)
        .bind(version)
        .bind(content.size)
        .bind(&content.sha256)
        .bind(&content.mime)
        .bind(modified_at)
        .bind(DEVICE_SETTING)
        .execute(self.conn.postgres()?)
        .await?;
        Ok(id)
    }

    pub async fn bump_version(&mut self, file: NodeId) -> Result<Node, DbError> {
        let node = sqlx::query_as::<_, Node>(concat!(
            "UPDATE nodes SET version = version + 1 WHERE id = $1 AND owner_id = $2 RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(file)
        .bind(self.owner)
        .fetch_one(self.conn.postgres()?)
        .await?;
        Ok(node)
    }

    pub async fn set_content(
        &mut self,
        file: NodeId,
        content: &NewContent,
    ) -> Result<Node, DbError> {
        let node = sqlx::query_as::<_, Node>(concat!(
            "UPDATE nodes SET size = $3, sha256 = $4, mime = $5, version = version + 1, \
             updated_at = COALESCE($6, now()) WHERE id = $1 AND owner_id = $2 RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(file)
        .bind(self.owner)
        .bind(content.size)
        .bind(&content.sha256)
        .bind(&content.mime)
        .bind(content.modified_at)
        .fetch_one(self.conn.postgres()?)
        .await?;
        Ok(node)
    }

    pub async fn absorb(
        &mut self,
        source: NodeId,
        into: NodeId,
        version_offset: i32,
        state: &FileState,
    ) -> Result<Node, DbError> {
        sqlx::query(
            "UPDATE file_versions SET node_id = $3, version = version + $4 \
             WHERE node_id = $1 AND owner_id = $2",
        )
        .bind(source)
        .bind(self.owner)
        .bind(into)
        .bind(version_offset)
        .execute(self.conn.postgres()?)
        .await?;
        sqlx::query("DELETE FROM nodes WHERE id = $1 AND owner_id = $2")
            .bind(source)
            .bind(self.owner)
            .execute(self.conn.postgres()?)
            .await?;
        let node = sqlx::query_as::<_, Node>(concat!(
            "UPDATE nodes SET size = $3, sha256 = $4, mime = $5, version = $6, \
             created_at = $7, updated_at = $8 WHERE id = $1 AND owner_id = $2 RETURNING ",
            node_columns!(),
            ""
        ))
        .bind(into)
        .bind(self.owner)
        .bind(state.size)
        .bind(&state.sha256)
        .bind(&state.mime)
        .bind(state.version)
        .bind(state.created_at)
        .bind(state.updated_at)
        .fetch_one(self.conn.postgres()?)
        .await?;
        Ok(node)
    }

    pub async fn remove_if_empty(&mut self, folder: NodeId) -> Result<bool, DbError> {
        let removed = sqlx::query(
            "DELETE FROM nodes WHERE id = $1 AND owner_id = $2 \
             AND NOT EXISTS (SELECT 1 FROM nodes child WHERE child.parent_id = $1)",
        )
        .bind(folder)
        .bind(self.owner)
        .execute(self.conn.postgres()?)
        .await?;
        Ok(removed.rows_affected() > 0)
    }

    pub async fn record_source_device(&mut self, file: NodeId) -> Result<(), DbError> {
        sqlx::query(
            "INSERT INTO node_properties (node_id, source_device) \
             SELECT $1, name FROM devices \
             WHERE user_id = $2 AND id = NULLIF(current_setting($3, true), '')::uuid \
             ON CONFLICT (node_id) DO UPDATE SET source_device = EXCLUDED.source_device",
        )
        .bind(file)
        .bind(self.owner)
        .bind(DEVICE_SETTING)
        .execute(self.conn.postgres()?)
        .await?;
        Ok(())
    }
}
