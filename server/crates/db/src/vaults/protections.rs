use protocol::ProtectionState;

use super::{
    NewPassword, NewProtection, ProtectError, ProtectRefusal, StoredProtection,
    unlockers::lock_vault,
};
use crate::{
    Db, DbError, NodeId, Tx, UserId,
    backend::{Conn, Either},
    params::TextList,
};

const PROTECTIONS_LOCK: i32 = 0x7072_6f74;

macro_rules! protection_columns {
    () => {
        "node_id, lock, wrapped_secret, epoch, recovery_wrapped_secret, kdf_salt, \
         kdf_memory_kib, kdf_iterations, kdf_parallelism, recipient, format, state, created_at"
    };
}

macro_rules! protection_select {
    () => {
        concat!("SELECT ", protection_columns!(), " FROM protected_folders")
    };
}

macro_rules! folder_for_update {
    (postgres) => {
        concat!(folder_for_update!(sqlite), " FOR UPDATE")
    };
    (sqlite) => {
        concat!(
            "SELECT id FROM nodes WHERE id = $1 AND owner_id = $2 AND kind = 'folder' AND ",
            visible!("nodes")
        )
    };
}

macro_rules! state_for_update {
    (postgres) => {
        concat!(state_for_update!(sqlite), " FOR UPDATE")
    };
    (sqlite) => {
        "SELECT state FROM protected_folders WHERE owner_id = $1 AND node_id = $2"
    };
}

macro_rules! remove_protection {
    ($backend:ident) => {
        concat!(
            "DELETE FROM protected_folders WHERE owner_id = $1 AND node_id = $2 AND state ",
            in_texts!($backend, "$3")
        )
    };
}

macro_rules! subtree {
    () => {
        "WITH RECURSIVE subtree AS ( \
             SELECT id FROM nodes WHERE id = $1 \
             UNION ALL \
             SELECT n.id FROM nodes n JOIN subtree s ON n.parent_id = s.id \
         ) "
    };
}

impl Db {
    pub async fn protected_folders(&self, user: UserId) -> Result<Vec<StoredProtection>, DbError> {
        let folders = on_backend!(self.backend.writer(), |pool| sqlx::query_as::<
            _,
            StoredProtection,
        >(concat!(
            protection_select!(),
            " WHERE owner_id = $1 ORDER BY created_at, node_id"
        ))
        .bind(user)
        .fetch_all(pool)
        .await)?;
        Ok(folders)
    }

    pub async fn protected_folder(
        &self,
        user: UserId,
        node: NodeId,
    ) -> Result<Option<StoredProtection>, DbError> {
        let folder = on_backend!(self.backend.writer(), |pool| sqlx::query_as::<
            _,
            StoredProtection,
        >(concat!(
            protection_select!(),
            " WHERE owner_id = $1 AND node_id = $2"
        ))
        .bind(user)
        .bind(node)
        .fetch_optional(pool)
        .await)?;
        Ok(folder)
    }

    pub async fn protect_folder(
        &self,
        user: UserId,
        node: NodeId,
        protection: NewProtection<'_>,
    ) -> Result<StoredProtection, ProtectError> {
        let mut tx = self.begin().await?;
        lock_protections(tx.conn(), user).await?;
        if let Some(refusal) = protection_refusal(tx.conn(), user, node).await? {
            return Err(refusal.into());
        }
        if let NewProtection::SecurityKey(lock) = protection
            && lock_vault(tx.conn(), user).await? != Some(lock.epoch)
        {
            return Err(ProtectRefusal::VaultChanged.into());
        }
        let empty = is_empty_folder(tx.conn(), node).await?;
        unshare_subtree(tx.conn(), user, node).await?;
        on_backend!(tx.conn(), |conn| sqlx::query(concat!(
            subtree!(),
            "DELETE FROM search_entries WHERE node_id IN (SELECT id FROM subtree)"
        ))
        .bind(node)
        .execute(conn)
        .await
        .map(drop))?;
        let state = if empty {
            ProtectionState::Protected
        } else {
            ProtectionState::Protecting
        };
        let stored = insert_protection(tx.conn(), user, node, protection, state).await?;
        tx.commit().await?;
        Ok(stored)
    }

    pub async fn set_folder_password(
        &self,
        user: UserId,
        node: NodeId,
        password: NewPassword<'_>,
    ) -> Result<StoredProtection, DbError> {
        let changed = on_backend!(self.backend.writer(), |pool| sqlx::query_as::<
            _,
            StoredProtection,
        >(concat!(
            "UPDATE protected_folders SET wrapped_secret = $3, kdf_salt = $4, \
             kdf_memory_kib = $5, kdf_iterations = $6, kdf_parallelism = $7, \
             recovery_wrapped_secret = COALESCE($8, recovery_wrapped_secret) \
             WHERE owner_id = $1 AND node_id = $2 AND lock = 'password' RETURNING ",
            protection_columns!()
        ))
        .bind(user)
        .bind(node)
        .bind(password.wrapped_secret)
        .bind(&password.kdf.salt)
        .bind(password.kdf.memory_kib)
        .bind(password.kdf.iterations)
        .bind(password.kdf.parallelism)
        .bind(password.recovery_wrapped_secret)
        .fetch_optional(pool)
        .await)?;
        changed.ok_or(DbError::NotFound)
    }

    pub async fn set_protection_state(
        &self,
        user: UserId,
        node: NodeId,
        from: &[ProtectionState],
        to: ProtectionState,
    ) -> Result<StoredProtection, DbError> {
        let mut tx = self.begin().await?;
        lock_protections(tx.conn(), user).await?;
        let state = on_backend!(
            tx.conn(),
            postgres: state_for_update!(postgres),
            sqlite: state_for_update!(sqlite),
            |conn, sql| sqlx::query_scalar::<_, ProtectionState>(sql)
                .bind(user)
                .bind(node)
                .fetch_optional(conn)
                .await
        )?
        .ok_or(DbError::NotFound)?;
        if !from.contains(&state) {
            return Err(DbError::Stale);
        }
        let changed = on_backend!(tx.conn(), |conn| sqlx::query_as::<_, StoredProtection>(
            concat!(
                "UPDATE protected_folders SET state = $3 WHERE owner_id = $1 AND node_id = $2 \
             RETURNING ",
                protection_columns!()
            )
        )
        .bind(user)
        .bind(node)
        .bind(to)
        .fetch_one(conn)
        .await)?;
        tx.commit().await?;
        Ok(changed)
    }

    pub async fn remove_protection(
        &self,
        user: UserId,
        node: NodeId,
        from: &[ProtectionState],
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        lock_protections(tx.conn(), user).await?;
        let states = from
            .iter()
            .map(|state| state.as_str())
            .collect::<TextList>();
        let removed = on_backend!(
            tx.conn(),
            postgres: remove_protection!(postgres),
            sqlite: remove_protection!(sqlite),
            |conn, sql| sqlx::query(sql)
                .bind(user)
                .bind(node)
                .bind(&states)
                .execute(conn)
                .await
                .map(|done| done.rows_affected())
        )?;
        tx.commit().await?;
        if removed == 1 {
            return Ok(());
        }
        match self.protected_folder(user, node).await? {
            Some(_) => Err(DbError::Stale),
            None => Err(DbError::NotFound),
        }
    }
}

impl Tx {
    pub async fn hold_protections(&mut self) -> Result<(), DbError> {
        if let Either::Postgres(conn) = self.conn.conn() {
            sqlx::query("SELECT pg_advisory_xact_lock_shared($1, hashtext($2::text))")
                .bind(PROTECTIONS_LOCK)
                .bind(self.owner)
                .execute(conn)
                .await?;
        }
        Ok(())
    }
}

async fn is_empty_folder(conn: Conn<'_>, node: NodeId) -> Result<bool, DbError> {
    let empty = on_backend!(conn, |conn| sqlx::query_scalar::<_, bool>(
        "SELECT NOT EXISTS (SELECT 1 FROM nodes WHERE parent_id = $1)"
    )
    .bind(node)
    .fetch_one(conn)
    .await)?;
    Ok(empty)
}

async fn insert_protection(
    mut conn: Conn<'_>,
    user: UserId,
    node: NodeId,
    protection: NewProtection<'_>,
    state: ProtectionState,
) -> Result<StoredProtection, DbError> {
    let stored = match protection {
        NewProtection::SecurityKey(lock) => on_backend!(conn.reborrow(), |conn| {
            sqlx::query_as::<_, StoredProtection>(concat!(
                "INSERT INTO protected_folders \
                 (node_id, owner_id, lock, wrapped_secret, epoch, recipient, state) \
                 VALUES ($1, $2, 'security_key', $3, $4, $5, $6) \
                 RETURNING ",
                protection_columns!()
            ))
            .bind(node)
            .bind(user)
            .bind(lock.wrapped_secret)
            .bind(lock.epoch)
            .bind(lock.recipient)
            .bind(state)
            .fetch_one(conn)
            .await
        })?,
        NewProtection::Password(lock) => on_backend!(conn.reborrow(), |conn| {
            sqlx::query_as::<_, StoredProtection>(concat!(
                "INSERT INTO protected_folders \
                 (node_id, owner_id, lock, wrapped_secret, recovery_wrapped_secret, kdf_salt, \
                  kdf_memory_kib, kdf_iterations, kdf_parallelism, recipient, state) \
                 VALUES ($1, $2, 'password', $3, $4, $5, $6, $7, $8, $9, $10) \
                 RETURNING ",
                protection_columns!()
            ))
            .bind(node)
            .bind(user)
            .bind(lock.wrapped_secret)
            .bind(lock.recovery_wrapped_secret)
            .bind(&lock.kdf.salt)
            .bind(lock.kdf.memory_kib)
            .bind(lock.kdf.iterations)
            .bind(lock.kdf.parallelism)
            .bind(lock.recipient)
            .bind(state)
            .fetch_one(conn)
            .await
        })?,
    };
    Ok(stored)
}

async fn lock_protections(conn: Conn<'_>, user: UserId) -> Result<(), DbError> {
    if let Either::Postgres(conn) = conn {
        sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::text))")
            .bind(PROTECTIONS_LOCK)
            .bind(user)
            .execute(conn)
            .await?;
    }
    Ok(())
}

async fn protection_refusal(
    mut conn: Conn<'_>,
    user: UserId,
    node: NodeId,
) -> Result<Option<ProtectRefusal>, DbError> {
    let found = on_backend!(
        conn.reborrow(),
        postgres: folder_for_update!(postgres),
        sqlite: folder_for_update!(sqlite),
        |conn, sql| sqlx::query_scalar::<_, NodeId>(sql)
            .bind(node)
            .bind(user)
            .fetch_optional(conn)
            .await
    )?;
    if found.is_none() {
        return Ok(Some(ProtectRefusal::NotFound));
    }
    if enclosing_protection(conn.reborrow(), user, node)
        .await?
        .is_some()
    {
        return Ok(Some(ProtectRefusal::Overlaps));
    }
    let special = on_backend!(conn.reborrow(), |conn| sqlx::query_scalar::<_, bool>(
        concat!(
            subtree!(),
            "SELECT EXISTS (SELECT 1 FROM user_folders uf, subtree s \
                 WHERE uf.user_id = $2 AND (uf.trash_id = s.id OR uf.lost_and_found_id = s.id))"
        )
    )
    .bind(node)
    .bind(user)
    .fetch_one(conn)
    .await)?;
    if special {
        return Ok(Some(ProtectRefusal::SpecialFolder));
    }
    if overlaps_protection(conn, node).await? {
        return Ok(Some(ProtectRefusal::Overlaps));
    }
    Ok(None)
}

async fn enclosing_protection(
    conn: Conn<'_>,
    user: UserId,
    node: NodeId,
) -> Result<Option<(NodeId, ProtectionState)>, DbError> {
    let found = on_backend!(conn, |conn| sqlx::query_as::<_, (NodeId, ProtectionState)>(
        "WITH RECURSIVE up AS ( \
             SELECT id, parent_id FROM nodes WHERE id = $1 AND owner_id = $2 \
             UNION ALL \
             SELECT n.id, n.parent_id FROM nodes n JOIN up ON n.id = up.parent_id \
         ) SELECT p.node_id, p.state FROM protected_folders p JOIN up ON p.node_id = up.id \
         LIMIT 1",
    )
    .bind(node)
    .bind(user)
    .fetch_optional(conn)
    .await)?;
    Ok(found)
}

async fn overlaps_protection(conn: Conn<'_>, node: NodeId) -> Result<bool, DbError> {
    let overlaps = on_backend!(conn, |conn| sqlx::query_scalar::<_, bool>(concat!(
        subtree!(),
        "SELECT EXISTS (SELECT 1 FROM protected_folders p JOIN subtree s ON p.node_id = s.id)"
    ))
    .bind(node)
    .fetch_one(conn)
    .await)?;
    Ok(overlaps)
}

async fn unshare_subtree(mut conn: Conn<'_>, user: UserId, node: NodeId) -> Result<(), DbError> {
    on_backend!(conn.reborrow(), |conn| sqlx::query(concat!(
        subtree!(),
        "DELETE FROM share_items WHERE node_id IN (SELECT id FROM subtree)"
    ))
    .bind(node)
    .execute(conn)
    .await
    .map(drop))?;
    on_backend!(conn, |conn| sqlx::query(
        "DELETE FROM shares WHERE owner_id = $1 \
         AND NOT EXISTS (SELECT 1 FROM share_items i WHERE i.share_id = shares.id)",
    )
    .bind(user)
    .execute(conn)
    .await
    .map(drop))?;
    Ok(())
}
