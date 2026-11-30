use sqlx::PgPool;

use crate::{
    DbError, NodeId, UserId,
    search::{IndexedContent, PrefixQuery, RankedNode},
};

pub(super) async fn upsert_name_entry(
    pool: &PgPool,
    owner: UserId,
    id: NodeId,
    terms: &str,
) -> Result<(), DbError> {
    sqlx::query(concat!(
        "INSERT INTO search_entries (node_id, owner_id, name_tsv) \
         SELECT n.id, n.owner_id, to_tsvector('simple', $3) \
         FROM nodes n WHERE n.id = $1 AND n.owner_id = $2 AND ",
        searchable!(postgres),
        " ON CONFLICT (node_id) DO UPDATE \
         SET name_tsv = EXCLUDED.name_tsv, indexed_at = now()"
    ))
    .bind(id)
    .bind(owner)
    .bind(terms)
    .execute(pool)
    .await?;
    Ok(())
}

pub(super) async fn set_content_entry(
    pool: &PgPool,
    owner: UserId,
    id: NodeId,
    content: IndexedContent<'_>,
) -> Result<(), DbError> {
    let updated = sqlx::query(
        "UPDATE search_entries \
         SET content_tsv = to_tsvector('simple', $3), content_provider = $4, \
             content_sha256 = $5, indexed_at = now() \
         WHERE node_id = $1 AND owner_id = $2",
    )
    .bind(id)
    .bind(owner)
    .bind(content.terms)
    .bind(content.provider)
    .bind(content.sha256)
    .execute(pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

pub(super) async fn search_nodes(
    pool: &PgPool,
    owner: UserId,
    query: &PrefixQuery,
    limit: i64,
) -> Result<Vec<RankedNode>, DbError> {
    let hits = sqlx::query_as::<_, RankedNode>(concat!(
        "SELECT ",
        prefixed_node_columns!(),
        ", ts_rank(e.tsv, q.query) AS rank \
         FROM search_entries e \
         JOIN nodes n ON n.id = e.node_id \
         CROSS JOIN to_tsquery('simple', $2) AS q(query) \
         WHERE e.owner_id = $1 AND n.owner_id = $1 AND e.tsv @@ q.query AND ",
        searchable!(postgres),
        " ORDER BY rank DESC, n.kind, ",
        name_order!("n.name"),
        " LIMIT $3"
    ))
    .bind(owner)
    .bind(query.to_tsquery())
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(hits)
}

pub(super) async fn clear_search_entries(pool: &PgPool) -> Result<(), DbError> {
    sqlx::query("TRUNCATE search_entries").execute(pool).await?;
    Ok(())
}
