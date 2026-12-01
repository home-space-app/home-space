use uuid::Uuid;

use crate::{Db, DbError, FileVersion, NodeId, UserId};

macro_rules! version_columns {
    () => {
        "id, node_id, owner_id, version, size, sha256, mime, modified_at, archived_at, edited_on, blob_id"
    };
}

impl Db {
    pub async fn list_versions(
        &self,
        owner: UserId,
        node: NodeId,
    ) -> Result<Vec<FileVersion>, DbError> {
        self.get_node(owner, node).await?;
        let versions = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, FileVersion>(concat!(
                "SELECT ",
                version_columns!(),
                " FROM file_versions \
             WHERE owner_id = $1 AND node_id = $2 ORDER BY version DESC"
            ))
            .bind(owner)
            .bind(node)
            .fetch_all(pool)
            .await
        })?;
        Ok(versions)
    }

    pub async fn get_version(
        &self,
        owner: UserId,
        node: NodeId,
        version: i32,
    ) -> Result<FileVersion, DbError> {
        let version = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, FileVersion>(concat!(
                "SELECT ",
                version_columns!(),
                " FROM file_versions \
             WHERE owner_id = $1 AND node_id = $2 AND version = $3"
            ))
            .bind(owner)
            .bind(node)
            .bind(version)
            .fetch_one(pool)
            .await
        })?;
        Ok(version)
    }

    /// Deletes a version and returns the blob it pointed at.
    pub async fn delete_version(
        &self,
        owner: UserId,
        node: NodeId,
        version: i32,
    ) -> Result<Uuid, DbError> {
        let id = on_backend!(self.backend.writer(), |pool| sqlx::query_scalar::<_, Uuid>(
            concat!(
                "DELETE FROM file_versions AS fv \
             WHERE fv.owner_id = $1 AND fv.node_id = $2 AND fv.version = $3 \
             AND EXISTS (SELECT 1 FROM nodes n WHERE n.id = fv.node_id AND ",
                visible!("n"),
                ") RETURNING blob_id"
            )
        )
        .bind(owner)
        .bind(node)
        .bind(version)
        .fetch_one(pool)
        .await)?;
        Ok(id)
    }
}
