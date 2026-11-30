use crate::{DbError, Node, NodeId, NodeKind, Tx, params::IdList};

macro_rules! for_update {
    (postgres) => {
        " FOR UPDATE"
    };
    (sqlite) => {
        ""
    };
}

macro_rules! lock_node {
    ($backend:ident) => {
        concat!(
            "SELECT ",
            node_columns!(),
            " FROM nodes WHERE id = $1 AND owner_id = $2 AND ",
            visible!("nodes"),
            for_update!($backend)
        )
    };
}

macro_rules! lock_nodes {
    ($backend:ident) => {
        concat!(
            "SELECT ",
            node_columns!(),
            " FROM nodes WHERE id ",
            in_ids!($backend, "$1"),
            " AND owner_id = $2 AND ",
            visible!("nodes"),
            " ORDER BY id",
            for_update!($backend)
        )
    };
}

macro_rules! nested_in {
    ($backend:ident) => {
        concat!(
            "WITH RECURSIVE chain AS ( \
                 SELECT id, parent_id FROM nodes WHERE id ",
            in_ids!($backend, "$1"),
            " AND owner_id = $2 \
                 UNION ALL \
                 SELECT c.id, n.parent_id FROM chain c JOIN nodes n ON n.id = c.parent_id \
             ) SELECT DISTINCT id FROM chain WHERE parent_id ",
            in_ids!($backend, "$1")
        )
    };
}

macro_rules! lock_children {
    ($backend:ident) => {
        concat!(
            "SELECT ",
            node_columns!(),
            " FROM nodes WHERE owner_id = $1 AND parent_id = $2 ORDER BY kind, name",
            for_update!($backend)
        )
    };
}

macro_rules! find_sibling {
    ($backend:ident) => {
        concat!(
            "SELECT ",
            node_columns!(),
            " FROM nodes \
             WHERE owner_id = $1 AND parent_id IS NOT DISTINCT FROM $2 AND kind = $3 \
             AND name = $4 AND id IS DISTINCT FROM $5 AND ",
            visible!("nodes"),
            for_update!($backend)
        )
    };
}

impl Tx {
    pub async fn lock_node(&mut self, id: NodeId) -> Result<Node, DbError> {
        let node = on_backend!(
            self.conn.conn(),
            postgres: lock_node!(postgres),
            sqlite: lock_node!(sqlite),
            |conn, sql| sqlx::query_as::<_, Node>(sql)
                .bind(id)
                .bind(self.owner)
                .fetch_one(conn)
                .await
        )?;
        Ok(node)
    }

    pub async fn lock_folder(&mut self, id: NodeId) -> Result<Node, DbError> {
        let node = self.lock_node(id).await?;
        if node.kind == NodeKind::Folder {
            Ok(node)
        } else {
            Err(DbError::NotFound)
        }
    }

    pub async fn lock_nodes(&mut self, ids: &[NodeId]) -> Result<Vec<Node>, DbError> {
        let found = on_backend!(
            self.conn.conn(),
            postgres: lock_nodes!(postgres),
            sqlite: lock_nodes!(sqlite),
            |conn, sql| sqlx::query_as::<_, Node>(sql)
                .bind(ids.iter().collect::<IdList>())
                .bind(self.owner)
                .fetch_all(conn)
                .await
        )?;
        if found.len() == ids.len() {
            Ok(found)
        } else {
            Err(DbError::NotFound)
        }
    }

    pub async fn nested_in(&mut self, ids: &[NodeId]) -> Result<Vec<NodeId>, DbError> {
        let nested = on_backend!(
            self.conn.conn(),
            postgres: nested_in!(postgres),
            sqlite: nested_in!(sqlite),
            |conn, sql| sqlx::query_scalar::<_, NodeId>(sql)
                .bind(ids.iter().collect::<IdList>())
                .bind(self.owner)
                .fetch_all(conn)
                .await
        )?;
        Ok(nested)
    }

    pub async fn lock_children(&mut self, parent: NodeId) -> Result<Vec<Node>, DbError> {
        let nodes = on_backend!(
            self.conn.conn(),
            postgres: lock_children!(postgres),
            sqlite: lock_children!(sqlite),
            |conn, sql| sqlx::query_as::<_, Node>(sql)
                .bind(self.owner)
                .bind(parent)
                .fetch_all(conn)
                .await
        )?;
        Ok(nodes)
    }

    pub async fn find_sibling(
        &mut self,
        parent: Option<NodeId>,
        kind: NodeKind,
        name: &str,
        exclude: Option<NodeId>,
    ) -> Result<Option<Node>, DbError> {
        let node = on_backend!(
            self.conn.conn(),
            postgres: find_sibling!(postgres),
            sqlite: find_sibling!(sqlite),
            |conn, sql| sqlx::query_as::<_, Node>(sql)
                .bind(self.owner)
                .bind(parent)
                .bind(kind)
                .bind(name)
                .bind(exclude)
                .fetch_optional(conn)
                .await
        )?;
        Ok(node)
    }

    pub async fn require_folder(&mut self, id: Option<NodeId>) -> Result<(), DbError> {
        super::require_folder(self.conn.conn(), self.owner, id).await
    }

    pub async fn is_within(
        &mut self,
        candidate: NodeId,
        ancestor: NodeId,
    ) -> Result<bool, DbError> {
        let within = on_backend!(self.conn.conn(), |conn| sqlx::query_scalar::<_, bool>(
            "WITH RECURSIVE subtree AS ( \
                 SELECT id FROM nodes WHERE id = $1 AND owner_id = $2 \
                 UNION ALL \
                 SELECT n.id FROM nodes n JOIN subtree s ON n.parent_id = s.id \
             ) SELECT EXISTS (SELECT 1 FROM subtree WHERE id = $3)",
        )
        .bind(ancestor)
        .bind(self.owner)
        .bind(candidate)
        .fetch_one(conn)
        .await)?;
        Ok(within)
    }
}
