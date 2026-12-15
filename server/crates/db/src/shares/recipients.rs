use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::types::{ShareGroup, ShareRecipient};
use crate::{Db, DbError, GroupId, UserId, backend::Conn, params::IdList};

pub(super) async fn add_recipients(
    mut conn: Conn<'_>,
    owner: UserId,
    id: Uuid,
    users: &[UserId],
) -> Result<(), DbError> {
    let mut unique = users.to_vec();
    unique.sort_unstable_by_key(|user| user.0);
    unique.dedup();
    let unique_ids = unique.iter().map(|user| user.0).collect::<IdList>();
    let found = on_backend!(
        conn.reborrow(),
        postgres: same_tenant_recipients!(postgres),
        sqlite: same_tenant_recipients!(sqlite),
        |conn, sql| sqlx::query_scalar::<_, i64>(sql)
            .bind(owner)
            .bind(&unique_ids)
            .fetch_one(conn)
            .await
    )?;
    if usize::try_from(found).ok() != Some(unique.len()) {
        return Err(DbError::NotFound);
    }
    on_backend!(
        conn,
        postgres: add_share_users!(postgres),
        sqlite: add_share_users!(sqlite),
        |conn, sql| sqlx::query(sql)
            .bind(id)
            .bind(&unique_ids)
            .execute(conn)
            .await
            .map(drop)
    )?;
    Ok(())
}

pub(super) async fn add_groups(
    mut conn: Conn<'_>,
    owner: UserId,
    id: Uuid,
    groups: &[GroupId],
) -> Result<(), DbError> {
    let unique: HashSet<Uuid> = groups.iter().map(|group| group.0).collect();
    let unique_ids = unique.iter().copied().collect::<IdList>();
    let found = on_backend!(
        conn.reborrow(),
        postgres: same_tenant_groups!(postgres),
        sqlite: same_tenant_groups!(sqlite),
        |conn, sql| sqlx::query_scalar::<_, i64>(sql)
            .bind(owner)
            .bind(&unique_ids)
            .fetch_one(conn)
            .await
    )?;
    if usize::try_from(found).ok() != Some(unique.len()) {
        return Err(DbError::NotFound);
    }
    on_backend!(
        conn,
        postgres: add_share_groups!(postgres),
        sqlite: add_share_groups!(sqlite),
        |conn, sql| sqlx::query(sql)
            .bind(id)
            .bind(&unique_ids)
            .execute(conn)
            .await
            .map(drop)
    )?;
    Ok(())
}

pub(super) async fn replace_groups(
    mut conn: Conn<'_>,
    owner: UserId,
    id: Uuid,
    groups: &[GroupId],
) -> Result<(), DbError> {
    let keep = groups.iter().map(|group| group.0).collect::<IdList>();
    on_backend!(
        conn.reborrow(),
        postgres: remove_other_share_groups!(postgres),
        sqlite: remove_other_share_groups!(sqlite),
        |conn, sql| sqlx::query(sql)
            .bind(id)
            .bind(&keep)
            .execute(conn)
            .await
            .map(drop)
    )?;
    add_groups(conn, owner, id, groups).await
}

pub(super) async fn replace_recipients(
    mut conn: Conn<'_>,
    owner: UserId,
    id: Uuid,
    recipients: &[UserId],
) -> Result<(), DbError> {
    let keep = recipients.iter().map(|user| user.0).collect::<IdList>();
    on_backend!(
        conn.reborrow(),
        postgres: remove_other_share_users!(postgres),
        sqlite: remove_other_share_users!(sqlite),
        |conn, sql| sqlx::query(sql)
            .bind(id)
            .bind(&keep)
            .execute(conn)
            .await
            .map(drop)
    )?;
    add_recipients(conn, owner, id, recipients).await
}

impl Db {
    pub async fn share_recipients(
        &self,
        share_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<ShareRecipient>>, DbError> {
        let ids = share_ids.iter().copied().collect::<IdList>();
        let rows = on_backend!(
            self.backend.reader(),
            postgres: share_recipients!(postgres),
            sqlite: share_recipients!(sqlite),
            |pool, sql| sqlx::query_as::<_, ShareRecipient>(sql)
                .bind(&ids)
                .fetch_all(pool)
                .await
        )?;
        Ok(rows
            .into_iter()
            .fold(HashMap::new(), |mut recipients, row| {
                recipients
                    .entry(row.share_id)
                    .or_insert_with(Vec::new)
                    .push(row);
                recipients
            }))
    }

    pub async fn share_groups(
        &self,
        share_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<ShareGroup>>, DbError> {
        let ids = share_ids.iter().copied().collect::<IdList>();
        let rows = on_backend!(
            self.backend.reader(),
            postgres: share_groups!(postgres),
            sqlite: share_groups!(sqlite),
            |pool, sql| sqlx::query_as::<_, ShareGroup>(sql)
                .bind(&ids)
                .fetch_all(pool)
                .await
        )?;
        Ok(rows.into_iter().fold(HashMap::new(), |mut groups, row| {
            groups
                .entry(row.share_id)
                .or_insert_with(Vec::new)
                .push(row);
            groups
        }))
    }
}
