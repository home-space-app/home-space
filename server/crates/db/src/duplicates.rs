use sqlx::FromRow;
use time::OffsetDateTime;

use crate::{Db, DbError, Node, NodeId, UserId, params::IdList};

macro_rules! duplicate_columns {
    () => {
        "n.id, n.owner_id, n.parent_id, n.kind, n.name, n.size, n.sha256, n.mime, n.version, \
         n.created_at, n.updated_at, n.edited_on, n.blob_id"
    };
}

macro_rules! duplicate_nodes {
    ($backend:ident) => {
        concat!(
            "SELECT ",
            duplicate_columns!(),
            " FROM nodes n \
             WHERE n.owner_id = $1 AND n.kind = 'file' AND n.sha256 IS NOT NULL AND n.size > 0 \
             AND ",
            visible!("n"),
            " AND ",
            unprotected!($backend, "n"),
            " AND n.sha256 IN ( \
                 SELECT d.sha256 FROM nodes d \
                 WHERE d.owner_id = $1 AND d.kind = 'file' AND d.sha256 IS NOT NULL \
                 AND d.size > 0 AND ",
            visible!("d"),
            " AND ",
            unprotected!($backend, "d"),
            " GROUP BY d.sha256 HAVING count(*) > 1) \
             ORDER BY n.sha256, n.created_at, n.id"
        )
    };
}

macro_rules! outdated_candidates {
    ($backend:ident) => {
        concat!(
            "FROM nodes n \
             JOIN file_versions fv \
                 ON fv.owner_id = n.owner_id AND fv.sha256 = n.sha256 AND fv.node_id <> n.id \
             JOIN nodes src ON src.id = fv.node_id AND src.owner_id = n.owner_id \
             WHERE n.owner_id = $1 AND n.kind = 'file' AND n.size > 0 \
             AND src.sha256 IS DISTINCT FROM n.sha256 AND ",
            visible!("n"),
            " AND ",
            visible!("src"),
            " AND ",
            unprotected!($backend, "n"),
            " AND ",
            unprotected!($backend, "src")
        )
    };
}

macro_rules! outdated_matches {
    (postgres) => {
        concat!(
            "SELECT DISTINCT ON (n.id, src.id) \
                 n.id AS file_id, src.id AS source_id, fv.version, fv.archived_at ",
            outdated_candidates!(postgres),
            " ORDER BY n.id, src.id, fv.version DESC"
        )
    };
    (sqlite) => {
        concat!(
            "SELECT file_id, source_id, version, archived_at FROM ( \
                 SELECT n.id AS file_id, src.id AS source_id, fv.version, fv.archived_at, \
                 row_number() OVER (PARTITION BY n.id, src.id ORDER BY fv.version DESC) AS newest ",
            outdated_candidates!(sqlite),
            ") WHERE newest = 1 ORDER BY file_id, source_id"
        )
    };
}

macro_rules! nodes_by_ids {
    ($backend:ident) => {
        concat!(
            "SELECT ",
            duplicate_columns!(),
            " FROM nodes n WHERE n.owner_id = $1 AND n.id ",
            in_ids!($backend, "$2"),
            " AND ",
            visible!("n")
        )
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, FromRow)]
pub struct OutdatedRow {
    pub file_id: NodeId,
    pub source_id: NodeId,
    pub version: i32,
    pub archived_at: OffsetDateTime,
}

impl Db {
    pub async fn duplicate_nodes(&self, owner: UserId) -> Result<Vec<Node>, DbError> {
        let nodes = on_backend!(
            self.backend.reader(),
            postgres: duplicate_nodes!(postgres),
            sqlite: duplicate_nodes!(sqlite),
            |pool, sql| sqlx::query_as::<_, Node>(sql)
                .bind(owner)
                .fetch_all(pool)
                .await
        )?;
        Ok(nodes)
    }

    pub async fn outdated_matches(&self, owner: UserId) -> Result<Vec<OutdatedRow>, DbError> {
        let rows = on_backend!(
            self.backend.reader(),
            postgres: outdated_matches!(postgres),
            sqlite: outdated_matches!(sqlite),
            |pool, sql| sqlx::query_as::<_, OutdatedRow>(sql)
                .bind(owner)
                .fetch_all(pool)
                .await
        )?;
        Ok(rows)
    }

    pub async fn nodes_by_ids(&self, owner: UserId, ids: &[NodeId]) -> Result<Vec<Node>, DbError> {
        let ids = ids.iter().collect::<IdList>();
        let nodes = on_backend!(
            self.backend.reader(),
            postgres: nodes_by_ids!(postgres),
            sqlite: nodes_by_ids!(sqlite),
            |pool, sql| sqlx::query_as::<_, Node>(sql)
                .bind(owner)
                .bind(&ids)
                .fetch_all(pool)
                .await
        )?;
        Ok(nodes)
    }
}

#[cfg(test)]
mod tests;
