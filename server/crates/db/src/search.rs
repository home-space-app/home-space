use std::collections::HashMap;

use sqlx::FromRow;

use crate::{Db, DbError, Node, NodeId, UserId, backend::Either, params::IdList};

macro_rules! prefixed_node_columns {
    () => {
        "n.id, n.owner_id, n.parent_id, n.kind, n.name, n.size, n.sha256, n.mime, \
         n.version, n.created_at, n.updated_at, n.edited_on, n.blob_id"
    };
}

macro_rules! searchable {
    ($backend:ident) => {
        concat!(visible!("n"), " AND ", unprotected!($backend, "n"))
    };
}

mod postgres;
mod sqlite;

#[derive(Clone, Debug, FromRow)]
pub struct RankedNode {
    #[sqlx(flatten)]
    pub node: Node,
    pub rank: f32,
}

#[derive(Clone, Debug, FromRow)]
pub struct ContentState {
    #[sqlx(flatten)]
    pub node: Node,
    pub content_provider: Option<String>,
    pub content_sha256: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexedContent<'a> {
    pub terms: Option<&'a str>,
    pub provider: Option<&'a str>,
    pub sha256: Option<&'a [u8]>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrefixQuery(Vec<String>);

impl PrefixQuery {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn to_tsquery(&self) -> String {
        self.0
            .iter()
            .map(|term| format!("'{}':*", term.replace('\\', "\\\\").replace('\'', "''")))
            .collect::<Vec<_>>()
            .join(" & ")
    }

    fn to_fts5(&self) -> String {
        self.0
            .iter()
            .map(|term| format!("\"{}\"*", term.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl<T: Into<String>> FromIterator<T> for PrefixQuery {
    fn from_iter<I: IntoIterator<Item = T>>(terms: I) -> Self {
        Self(terms.into_iter().map(Into::into).collect())
    }
}

macro_rules! list_locations {
    ($backend:ident) => {
        concat!(
            "WITH RECURSIVE chain AS ( \
                 SELECT n.id AS hit, p.parent_id, p.name, 1 AS depth \
                 FROM nodes n JOIN nodes p ON p.id = n.parent_id AND p.owner_id = $2 \
                 WHERE n.id ",
            in_ids!($backend, "$1"),
            " AND n.owner_id = $2 \
                 UNION ALL \
                 SELECT c.hit, p.parent_id, p.name, c.depth + 1 \
                 FROM chain c JOIN nodes p ON p.id = c.parent_id AND p.owner_id = $2 \
             ) SELECT hit, name FROM chain ORDER BY hit, depth DESC"
        )
    };
}

macro_rules! nodes_missing_entries {
    ($backend:ident) => {
        concat!(
            "SELECT ",
            prefixed_node_columns!(),
            " FROM nodes n \
             LEFT JOIN search_entries e ON e.node_id = n.id \
             WHERE e.node_id IS NULL AND ",
            searchable!($backend),
            " LIMIT $1"
        )
    };
}

macro_rules! list_content_states {
    ($backend:ident) => {
        concat!(
            "SELECT ",
            prefixed_node_columns!(),
            ", e.content_provider, e.content_sha256 \
             FROM nodes n \
             JOIN search_entries e ON e.node_id = n.id \
             WHERE n.kind = 'file' AND ($1 IS NULL OR n.id > $1) AND ",
            searchable!($backend),
            " ORDER BY n.id \
             LIMIT $2"
        )
    };
}

macro_rules! in_protected_folder_query {
    ($backend:ident) => {
        concat!(
            "SELECT ",
            in_protected_folder!($backend, "n"),
            " FROM nodes n WHERE n.id = $1 AND n.owner_id = $2"
        )
    };
}

impl Db {
    pub async fn upsert_name_entry(
        &self,
        owner: UserId,
        id: NodeId,
        terms: &str,
    ) -> Result<(), DbError> {
        match self.backend.writer() {
            Either::Postgres(pool) => postgres::upsert_name_entry(pool, owner, id, terms).await,
            Either::Sqlite(pool) => sqlite::upsert_name_entry(pool, owner, id, terms).await,
        }
    }

    pub async fn set_content_entry(
        &self,
        owner: UserId,
        id: NodeId,
        content: IndexedContent<'_>,
    ) -> Result<(), DbError> {
        match self.backend.writer() {
            Either::Postgres(pool) => postgres::set_content_entry(pool, owner, id, content).await,
            Either::Sqlite(pool) => sqlite::set_content_entry(pool, owner, id, content).await,
        }
    }

    pub async fn search_nodes(
        &self,
        owner: UserId,
        query: &PrefixQuery,
        limit: i64,
    ) -> Result<Vec<RankedNode>, DbError> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        match self.backend.reader() {
            Either::Postgres(pool) => postgres::search_nodes(pool, owner, query, limit).await,
            Either::Sqlite(pool) => sqlite::search_nodes(pool, owner, query, limit).await,
        }
    }

    pub async fn clear_search_entries(&self) -> Result<(), DbError> {
        match self.backend.writer() {
            Either::Postgres(pool) => postgres::clear_search_entries(pool).await,
            Either::Sqlite(pool) => sqlite::clear_search_entries(pool).await,
        }
    }

    pub async fn list_locations(
        &self,
        owner: UserId,
        ids: &[NodeId],
    ) -> Result<HashMap<NodeId, Vec<String>>, DbError> {
        let ids = ids.iter().collect::<IdList>();
        let rows = on_backend!(
            self.backend.reader(),
            postgres: list_locations!(postgres),
            sqlite: list_locations!(sqlite),
            |pool, sql| sqlx::query_as::<_, (NodeId, String)>(sql)
                .bind(&ids)
                .bind(owner)
                .fetch_all(pool)
                .await
        )?;
        Ok(rows
            .into_iter()
            .fold(HashMap::new(), |mut locations, (hit, name)| {
                locations.entry(hit).or_default().push(name);
                locations
            }))
    }

    pub async fn nodes_missing_entries(&self, limit: i64) -> Result<Vec<Node>, DbError> {
        let nodes = on_backend!(
            self.backend.reader(),
            postgres: nodes_missing_entries!(postgres),
            sqlite: nodes_missing_entries!(sqlite),
            |pool, sql| sqlx::query_as::<_, Node>(sql)
                .bind(limit)
                .fetch_all(pool)
                .await
        )?;
        Ok(nodes)
    }

    pub async fn list_content_states(
        &self,
        after: Option<NodeId>,
        limit: i64,
    ) -> Result<Vec<ContentState>, DbError> {
        let states = on_backend!(
            self.backend.reader(),
            postgres: list_content_states!(postgres),
            sqlite: list_content_states!(sqlite),
            |pool, sql| sqlx::query_as::<_, ContentState>(sql)
                .bind(after)
                .bind(limit)
                .fetch_all(pool)
                .await
        )?;
        Ok(states)
    }

    pub async fn in_protected_folder(&self, owner: UserId, id: NodeId) -> Result<bool, DbError> {
        let inside = on_backend!(
            self.backend.reader(),
            postgres: in_protected_folder_query!(postgres),
            sqlite: in_protected_folder_query!(sqlite),
            |pool, sql| sqlx::query_scalar::<_, bool>(sql)
                .bind(id)
                .bind(owner)
                .fetch_optional(pool)
                .await
        )?;
        Ok(inside.unwrap_or(false))
    }
}

#[cfg(test)]
mod tests {

    use crate::{NewNode, NodeKind};

    use super::*;

    fn query(term: &str) -> PrefixQuery {
        [term].into_iter().collect()
    }

    #[test]
    fn a_query_is_every_term_as_a_quoted_prefix() {
        let query = ["holi", "pho"].into_iter().collect::<PrefixQuery>();
        assert_eq!(query.to_tsquery(), "'holi':* & 'pho':*");
        assert_eq!(query.to_fts5(), r#""holi"* "pho"*"#);
    }

    #[test]
    fn quotes_in_a_term_stay_inside_it() {
        let query = ["it's", r#"say "hi""#].into_iter().collect::<PrefixQuery>();
        assert_eq!(query.to_tsquery(), r#"'it''s':* & 'say "hi"':*"#);
        assert_eq!(query.to_fts5(), r#""it's"* "say ""hi"""*"#);
    }

    async fn user(db: &Db, name: &str) -> UserId {
        db.create_user(crate::TenantId::DEFAULT, name, "x")
            .await
            .expect("user")
            .id
    }

    async fn add(db: &Db, owner: UserId, parent: Option<NodeId>, name: &str) -> Node {
        let new = NewNode {
            id: NodeId::new(),
            parent_id: parent,
            kind: NodeKind::File,
            name: name.to_owned(),
            size: 0,
            sha256: None,
            mime: "text/plain".to_owned(),
        };
        db.create_node(owner, new).await.expect("node")
    }

    #[db::test]
    async fn matches_prefixes_of_indexed_terms(db: Db) {
        let alice = user(&db, "alice").await;
        let node = add(&db, alice, None, "holiday.jpg").await;
        db.upsert_name_entry(alice, node.id, "holiday jpg")
            .await
            .expect("index");
        let hits = db
            .search_nodes(alice, &query("holi"), 10)
            .await
            .expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].node.id, node.id);
    }

    #[db::test]
    async fn other_users_nodes_are_never_returned(db: Db) {
        let alice = user(&db, "alice").await;
        let bob = user(&db, "bob").await;
        let node = add(&db, alice, None, "secret.txt").await;
        db.upsert_name_entry(alice, node.id, "secret txt")
            .await
            .expect("index");
        assert!(
            db.search_nodes(bob, &query("secret"), 10)
                .await
                .expect("search")
                .is_empty()
        );
    }

    #[db::test]
    async fn deleting_a_node_removes_its_entry(db: Db) {
        let alice = user(&db, "alice").await;
        let node = add(&db, alice, None, "a.txt").await;
        db.upsert_name_entry(alice, node.id, "a txt")
            .await
            .expect("index");
        db.delete_node(alice, node.id).await.expect("delete");
        assert!(
            db.search_nodes(alice, &query("a"), 10)
                .await
                .expect("search")
                .is_empty()
        );
    }

    #[db::test]
    async fn name_matches_rank_above_content_matches(db: Db) {
        let alice = user(&db, "alice").await;
        let named = add(&db, alice, None, "budget.txt").await;
        let mentioning = add(&db, alice, None, "notes.txt").await;
        db.upsert_name_entry(alice, named.id, "budget txt")
            .await
            .expect("index named");
        db.upsert_name_entry(alice, mentioning.id, "notes txt")
            .await
            .expect("index mentioning");
        db.set_content_entry(
            alice,
            mentioning.id,
            IndexedContent {
                terms: Some("budget"),
                provider: Some("test@1"),
                sha256: None,
            },
        )
        .await
        .expect("content");
        let hits = db
            .search_nodes(alice, &query("budget"), 10)
            .await
            .expect("search");
        let ids = hits.iter().map(|hit| hit.node.id).collect::<Vec<_>>();
        assert_eq!(ids, [named.id, mentioning.id]);
    }

    #[db::test]
    async fn locations_list_ancestors_root_first(db: Db) {
        let alice = user(&db, "alice").await;
        let new_folder = |parent, name: &str| NewNode {
            id: NodeId::new(),
            parent_id: parent,
            kind: NodeKind::Folder,
            name: name.to_owned(),
            size: 0,
            sha256: None,
            mime: "text/plain".to_owned(),
        };
        let a = db
            .create_node(alice, new_folder(None, "a"))
            .await
            .expect("a");
        let b = db
            .create_node(alice, new_folder(Some(a.id), "b"))
            .await
            .expect("b");
        let deep = add(&db, alice, Some(b.id), "f.txt").await;
        let top = add(&db, alice, None, "g.txt").await;
        let locations = db
            .list_locations(alice, &[deep.id, top.id])
            .await
            .expect("locations");
        assert_eq!(locations[&deep.id], ["a", "b"]);
        assert!(!locations.contains_key(&top.id));
    }

    #[db::test]
    async fn missing_entries_lists_only_unindexed_nodes(db: Db) {
        let alice = user(&db, "alice").await;
        let indexed = add(&db, alice, None, "a.txt").await;
        let pending = add(&db, alice, None, "b.txt").await;
        db.upsert_name_entry(alice, indexed.id, "a txt")
            .await
            .expect("index");
        let missing = db.nodes_missing_entries(10).await.expect("missing");
        let mut names = missing
            .iter()
            .map(|node| node.name.as_str())
            .collect::<Vec<_>>();
        names.sort_unstable();
        assert_eq!(names, ["Lost & Found", pending.name.as_str()]);
    }
}
