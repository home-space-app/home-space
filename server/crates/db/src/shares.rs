use std::collections::HashMap;

use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    Db, DbError, Node, NodeId, NodeKind, TenantId, UserId,
    backend::Conn,
    params::{DbTime, IdList},
};

#[macro_use]
mod sql;
mod types;
pub use types::{
    NewShareLink, NewUserShare, OwnedShare, ReceivedShare, ShareLink, ShareRecipient, ShareUpdate,
    SharedAccess, SharedRoot,
};

const MAX_SHARE_DEPTH: i32 = 1024;

async fn add_recipients(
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

async fn insert_share(
    mut conn: Conn<'_>,
    owner: UserId,
    id: Uuid,
    expires_at: Option<OffsetDateTime>,
    node_ids: &[NodeId],
) -> Result<(), DbError> {
    let ids = node_ids.iter().collect::<IdList>();
    let found = on_backend!(
        conn.reborrow(),
        postgres: shareable_nodes!(postgres),
        sqlite: shareable_nodes!(sqlite),
        |conn, sql| sqlx::query_scalar::<_, i64>(sql)
            .bind(owner)
            .bind(&ids)
            .fetch_one(conn)
            .await
    )?;
    if usize::try_from(found).ok() != Some(node_ids.len()) {
        return Err(DbError::NotFound);
    }
    on_backend!(conn.reborrow(), |conn| sqlx::query(
        "INSERT INTO shares (id, owner_id, expires_at) VALUES ($1, $2, $3)"
    )
    .bind(id)
    .bind(owner)
    .bind(expires_at.map(DbTime))
    .execute(conn)
    .await
    .map(drop))?;
    on_backend!(
        conn,
        postgres: add_share_items!(postgres),
        sqlite: add_share_items!(sqlite),
        |conn, sql| sqlx::query(sql)
            .bind(id)
            .bind(&ids)
            .execute(conn)
            .await
            .map(drop)
    )?;
    Ok(())
}

#[derive(FromRow)]
struct ItemRow {
    share_id: Uuid,
    #[sqlx(flatten)]
    node: Node,
}

impl Db {
    pub async fn create_share_link(
        &self,
        owner: UserId,
        new: NewShareLink<'_>,
        node_ids: &[NodeId],
    ) -> Result<ShareLink, DbError> {
        let mut tx = self.begin().await?;
        insert_share(tx.conn(), owner, new.id, new.expires_at, node_ids).await?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO share_links (share_id, token, password_hash, permission) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(new.id)
        .bind(new.token)
        .bind(new.password_hash)
        .bind(new.permission)
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        self.share_link(owner, new.id).await
    }

    pub async fn create_user_share(
        &self,
        owner: UserId,
        new: NewUserShare,
        node_ids: &[NodeId],
        user_ids: &[UserId],
    ) -> Result<OwnedShare, DbError> {
        if user_ids.contains(&owner) {
            return Err(DbError::NotFound);
        }
        let mut tx = self.begin().await?;
        insert_share(tx.conn(), owner, new.id, new.expires_at, node_ids).await?;
        add_recipients(tx.conn(), owner, new.id, user_ids).await?;
        tx.commit().await?;
        self.owned_share(owner, new.id).await
    }

    pub async fn owned_share(&self, owner: UserId, id: Uuid) -> Result<OwnedShare, DbError> {
        let share = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, OwnedShare>(concat!(
                "SELECT ",
                owned_columns!(),
                " WHERE s.id = $1 AND s.owner_id = $2"
            ))
            .bind(id)
            .bind(owner)
            .fetch_one(pool)
            .await
        })?;
        Ok(share)
    }

    pub async fn owned_shares(
        &self,
        owner: UserId,
        node_id: Option<NodeId>,
    ) -> Result<Vec<OwnedShare>, DbError> {
        let shares = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, OwnedShare>(concat!(
                "SELECT ",
                owned_columns!(),
                " WHERE s.owner_id = $1 AND ($2 IS NULL OR EXISTS \
               (SELECT 1 FROM share_items si WHERE si.share_id = s.id AND si.node_id = $2)) \
             ORDER BY s.created_at DESC, s.id"
            ))
            .bind(owner)
            .bind(node_id)
            .fetch_all(pool)
            .await
        })?;
        Ok(shares)
    }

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

    pub async fn share_link(&self, owner: UserId, id: Uuid) -> Result<ShareLink, DbError> {
        let share = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, ShareLink>(concat!(
                "SELECT ",
                share_columns!(),
                " WHERE s.id = $1 AND s.owner_id = $2"
            ))
            .bind(id)
            .bind(owner)
            .fetch_one(pool)
            .await
        })?;
        Ok(share)
    }

    pub async fn share_items(
        &self,
        share_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<Node>>, DbError> {
        let ids = share_ids.iter().copied().collect::<IdList>();
        let rows = on_backend!(
            self.backend.reader(),
            postgres: share_items!(postgres),
            sqlite: share_items!(sqlite),
            |pool, sql| sqlx::query_as::<_, ItemRow>(sql)
                .bind(&ids)
                .fetch_all(pool)
                .await
        )?;
        Ok(rows.into_iter().fold(HashMap::new(), |mut items, row| {
            items
                .entry(row.share_id)
                .or_insert_with(Vec::new)
                .push(row.node);
            items
        }))
    }

    pub async fn update_share(
        &self,
        owner: UserId,
        id: Uuid,
        update: ShareUpdate<'_>,
    ) -> Result<OwnedShare, DbError> {
        if update
            .recipients
            .is_some_and(|recipients| recipients.contains(&owner))
        {
            return Err(DbError::NotFound);
        }
        let mut tx = self.begin().await?;
        let result = on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE shares SET \
               expires_at = CASE WHEN $3 THEN $4 ELSE expires_at END, \
               updated_at = $5 \
             WHERE id = $1 AND owner_id = $2",
        )
        .bind(id)
        .bind(owner)
        .bind(!update.expires_at.is_keep())
        .bind(update.expires_at.value().copied().map(DbTime))
        .bind(DbTime::now())
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        if result == 0 {
            return Err(DbError::NotFound);
        }
        if !update.password_hash.is_keep() {
            let password_hash = update.password_hash.value().copied();
            on_backend!(tx.conn(), |conn| sqlx::query(
                "UPDATE share_links SET password_hash = $2, \
                   password_version = password_version + 1 \
                 WHERE share_id = $1",
            )
            .bind(id)
            .bind(password_hash)
            .execute(conn)
            .await
            .map(drop))?;
        }
        if let Some(recipients) = update.recipients {
            let keep = recipients.iter().map(|user| user.0).collect::<IdList>();
            on_backend!(
                tx.conn(),
                postgres: remove_other_share_users!(postgres),
                sqlite: remove_other_share_users!(sqlite),
                |conn, sql| sqlx::query(sql)
                    .bind(id)
                    .bind(&keep)
                    .execute(conn)
                    .await
                    .map(drop)
            )?;
            add_recipients(tx.conn(), owner, id, recipients).await?;
        }
        tx.commit().await?;
        self.owned_share(owner, id).await
    }

    pub async fn delete_share(&self, owner: UserId, id: Uuid) -> Result<(), DbError> {
        let result = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM shares WHERE id = $1 AND owner_id = $2"
        )
        .bind(id)
        .bind(owner)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        if result == 0 {
            Err(DbError::NotFound)
        } else {
            Ok(())
        }
    }

    pub async fn share_by_token(
        &self,
        tenant: TenantId,
        token: &str,
    ) -> Result<ShareLink, DbError> {
        let share = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, ShareLink>(concat!(
                "SELECT ",
                share_columns!(),
                " WHERE l.token = $1 AND u.tenant_id = $2"
            ))
            .bind(token)
            .bind(tenant)
            .fetch_one(pool)
            .await
        })?;
        Ok(share)
    }

    pub async fn received_shares(
        &self,
        user: UserId,
        now: OffsetDateTime,
    ) -> Result<Vec<ReceivedShare>, DbError> {
        let shares = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            ReceivedShare,
        >(concat!(
            "SELECT ",
            received_columns!(),
            " WHERE su.user_id = $1 AND (s.expires_at IS NULL OR s.expires_at > $2) \
             ORDER BY su.created_at DESC, s.id"
        ))
        .bind(user)
        .bind(DbTime(now))
        .fetch_all(pool)
        .await)?;
        Ok(shares)
    }

    pub async fn received_share(&self, user: UserId, id: Uuid) -> Result<ReceivedShare, DbError> {
        let share = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            ReceivedShare,
        >(concat!(
            "SELECT ",
            received_columns!(),
            " WHERE su.user_id = $1 AND s.id = $2"
        ))
        .bind(user)
        .bind(id)
        .fetch_one(pool)
        .await)?;
        Ok(share)
    }

    pub async fn shared_node(&self, share: SharedRoot, id: NodeId) -> Result<Node, DbError> {
        let reachable = on_backend!(
            self.backend.reader(),
            postgres: reachable_in_share!(postgres),
            sqlite: reachable_in_share!(sqlite),
            |pool, sql| sqlx::query_scalar::<_, bool>(sql)
                .bind(share.id)
                .bind(id)
                .bind(share.owner_id)
                .bind(MAX_SHARE_DEPTH)
                .fetch_one(pool)
                .await
        )?;
        if reachable {
            self.get_node(share.owner_id, id).await
        } else {
            Err(DbError::NotFound)
        }
    }

    pub async fn shared_children(
        &self,
        share: SharedRoot,
        parent_id: NodeId,
    ) -> Result<Vec<Node>, DbError> {
        let parent = self.shared_node(share, parent_id).await?;
        if parent.kind == NodeKind::Folder {
            let protected = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<
                _,
                NodeId,
            >(
                "SELECT p.node_id FROM protected_folders p JOIN nodes n ON n.id = p.node_id \
                 WHERE n.parent_id = $1 AND n.owner_id = $2",
            )
            .bind(parent_id)
            .bind(share.owner_id)
            .fetch_all(pool)
            .await)?;
            let mut children = self.list_children(share.owner_id, Some(parent_id)).await?;
            children.retain(|child| !protected.contains(&child.id));
            Ok(children)
        } else {
            Err(DbError::NotFound)
        }
    }
}

#[cfg(test)]
mod tests;
