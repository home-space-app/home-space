//! Primary and secondary instances (docs/todo/replication.md): a primary captures every change
//! of a replicated table into `replication_log` with triggers; a secondary loads a snapshot
//! once and then applies the log in order. Rows travel as JSON, so either backend can replicate
//! to either.

mod apply;
mod capture;
mod log;
mod members;
mod schema;
mod snapshot;
mod state;
mod tables;
mod value;

#[cfg(test)]
mod tests;

pub use apply::{Applied, BlobRef, SnapshotLoad};
pub use capture::FENCED;
pub use log::{LogEntry, LogOp, LogPosition};
pub use members::{Epoch, Member, WrittenFile};
pub use snapshot::SnapshotPart;
pub use state::{ClusterState, NewPrimary, NewSecondary, Role};

use uuid::Uuid;

use crate::{Db, DbError, UserId};

/// The replicated tables of this database, read once and reused for every batch.
#[derive(Clone, Debug)]
pub struct ReplicationSchema(schema::Schema);

/// A blob a file or version points at, with what its content must be.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct BlobContent {
    pub owner_id: UserId,
    pub size: i64,
    pub sha256: Vec<u8>,
}

const BLOB_CONTENT: &str = "SELECT owner_id, size, sha256 FROM nodes WHERE blob_id = $1 \
                            UNION ALL \
                            SELECT owner_id, size, sha256 FROM file_versions WHERE blob_id = $1";

impl Db {
    pub async fn replication_schema(&self) -> Result<ReplicationSchema, DbError> {
        schema::load(self.backend.reader())
            .await
            .map(ReplicationSchema)
    }

    /// Who owns a blob and what it holds, if a file or version still points at it.
    pub async fn blob_content(&self, blob_id: Uuid) -> Result<Option<BlobContent>, DbError> {
        let content = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, BlobContent>(BLOB_CONTENT)
                .bind(blob_id)
                .fetch_optional(pool)
                .await
        })?;
        Ok(content)
    }

    /// Every blob a file or version points at, for a secondary to find the ones it lacks.
    pub async fn referenced_blobs(&self) -> Result<Vec<BlobRef>, DbError> {
        let rows = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, (UserId, Uuid)>(
                "SELECT owner_id, blob_id FROM nodes WHERE blob_id IS NOT NULL \
                 UNION SELECT owner_id, blob_id FROM file_versions",
            )
            .fetch_all(pool)
            .await
        })?;
        Ok(rows
            .into_iter()
            .map(|(owner, blob_id)| BlobRef { owner, blob_id })
            .collect())
    }

    /// Whether the database holds any account yet: a secondary joins only an empty one.
    pub async fn has_users(&self) -> Result<bool, DbError> {
        let any = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM users)")
                .fetch_one(pool)
                .await
        })?;
        Ok(any)
    }
}
