use uuid::Uuid;

use crate::{Db, DbError, params::IdList};

macro_rules! unreferenced_blobs {
    (postgres) => {
        "SELECT b FROM unnest($1::uuid[]) AS b \
         WHERE NOT EXISTS (SELECT 1 FROM nodes WHERE blob_id = b) \
         AND NOT EXISTS (SELECT 1 FROM file_versions WHERE blob_id = b)"
    };
    (sqlite) => {
        "SELECT b FROM (SELECT unhex(value) AS b FROM json_each($1)) \
         WHERE NOT EXISTS (SELECT 1 FROM nodes WHERE blob_id = b) \
         AND NOT EXISTS (SELECT 1 FROM file_versions WHERE blob_id = b)"
    };
}

impl Db {
    /// The blobs among `blobs` that no file or version points at any more, so their content can
    /// be removed.
    pub async fn unreferenced_blobs(&self, blobs: &[Uuid]) -> Result<Vec<Uuid>, DbError> {
        if blobs.is_empty() {
            return Ok(Vec::new());
        }
        let ids = blobs.iter().copied().collect::<IdList>();
        let unreferenced = on_backend!(
            self.backend.reader(),
            postgres: unreferenced_blobs!(postgres),
            sqlite: unreferenced_blobs!(sqlite),
            |pool, sql| sqlx::query_scalar::<_, Uuid>(sql).bind(&ids).fetch_all(pool).await
        )?;
        Ok(unreferenced)
    }
}

#[cfg(test)]
mod tests;
