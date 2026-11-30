use sqlx::SqlitePool;

use crate::{
    DbError, NodeId, UserId,
    params::DbTime,
    search::{IndexedContent, PrefixQuery, RankedNode},
};

const NAME_WEIGHT: f64 = 10.0;
const CONTENT_WEIGHT: f64 = 1.0;

pub(super) async fn upsert_name_entry(
    pool: &SqlitePool,
    owner: UserId,
    id: NodeId,
    terms: &str,
) -> Result<(), DbError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let entry = sqlx::query_scalar::<_, i64>(concat!(
        "INSERT INTO search_entries (node_id, owner_id) \
         SELECT n.id, n.owner_id FROM nodes n WHERE n.id = $1 AND n.owner_id = $2 AND ",
        searchable!(sqlite),
        " ON CONFLICT (node_id) DO UPDATE SET indexed_at = $3 RETURNING id"
    ))
    .bind(id)
    .bind(owner)
    .bind(DbTime::now())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(entry) = entry {
        sqlx::query(
            "INSERT OR REPLACE INTO search_fts (rowid, name, content) \
             VALUES ($1, $2, (SELECT content FROM search_fts WHERE rowid = $1))",
        )
        .bind(entry)
        .bind(terms)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn set_content_entry(
    pool: &SqlitePool,
    owner: UserId,
    id: NodeId,
    content: IndexedContent<'_>,
) -> Result<(), DbError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let entry = sqlx::query_scalar::<_, i64>(
        "UPDATE search_entries \
         SET content_provider = $3, content_sha256 = $4, indexed_at = $5 \
         WHERE node_id = $1 AND owner_id = $2 RETURNING id",
    )
    .bind(id)
    .bind(owner)
    .bind(content.provider)
    .bind(content.sha256)
    .bind(DbTime::now())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(DbError::NotFound)?;
    sqlx::query("UPDATE search_fts SET content = $2 WHERE rowid = $1")
        .bind(entry)
        .bind(content.terms)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn search_nodes(
    pool: &SqlitePool,
    owner: UserId,
    query: &PrefixQuery,
    limit: i64,
) -> Result<Vec<RankedNode>, DbError> {
    let hits = sqlx::query_as::<_, RankedNode>(concat!(
        "SELECT ",
        prefixed_node_columns!(),
        ", -bm25(search_fts, $4, $5) AS rank \
         FROM search_fts \
         JOIN search_entries e ON e.id = search_fts.rowid \
         JOIN nodes n ON n.id = e.node_id \
         WHERE search_fts MATCH $2 AND e.owner_id = $1 AND n.owner_id = $1 AND ",
        searchable!(sqlite),
        " ORDER BY rank DESC, n.kind, ",
        name_order!("n.name"),
        " LIMIT $3"
    ))
    .bind(owner)
    .bind(query.to_fts5())
    .bind(limit)
    .bind(NAME_WEIGHT)
    .bind(CONTENT_WEIGHT)
    .fetch_all(pool)
    .await?;
    Ok(hits)
}

pub(super) async fn clear_search_entries(pool: &SqlitePool) -> Result<(), DbError> {
    sqlx::raw_sql("DELETE FROM search_entries; DELETE FROM search_fts;")
        .execute(pool)
        .await?;
    Ok(())
}
