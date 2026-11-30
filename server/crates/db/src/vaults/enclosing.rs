use crate::{Db, DbError, NodeId, Tx, UserId, params::IdList};

macro_rules! any_protected {
    ($backend:ident) => {
        concat!(
            "SELECT EXISTS (SELECT 1 FROM nodes n WHERE n.owner_id = $1 AND n.id ",
            in_ids!($backend, "$2"),
            " AND (",
            in_protected_folder!($backend, "n"),
            " OR EXISTS (SELECT 1 FROM protected_folders p WHERE p.node_id = n.id)))"
        )
    };
}

impl Db {
    pub async fn any_protected(&self, user: UserId, nodes: &[NodeId]) -> Result<bool, DbError> {
        let ids = nodes.iter().collect::<IdList>();
        let found = on_backend!(
            self.backend.reader(),
            postgres: any_protected!(postgres),
            sqlite: any_protected!(sqlite),
            |pool, sql| sqlx::query_scalar::<_, bool>(sql)
                .bind(user)
                .bind(&ids)
                .fetch_one(pool)
                .await
        )?;
        Ok(found)
    }
}

impl Tx {
    pub async fn protected_folder_of(
        &mut self,
        node: Option<NodeId>,
    ) -> Result<Option<NodeId>, DbError> {
        let Some(node) = node else {
            return Ok(None);
        };
        let found = on_backend!(self.conn.conn(), |conn| sqlx::query_scalar(
            "WITH RECURSIVE up AS ( \
                 SELECT id, parent_id FROM nodes WHERE id = $1 AND owner_id = $2 \
                 UNION ALL \
                 SELECT n.id, n.parent_id FROM nodes n JOIN up ON n.id = up.parent_id \
             ) SELECT p.node_id FROM protected_folders p JOIN up ON p.node_id = up.id LIMIT 1",
        )
        .bind(node)
        .bind(self.owner)
        .fetch_optional(conn)
        .await)?;
        Ok(found)
    }
}
