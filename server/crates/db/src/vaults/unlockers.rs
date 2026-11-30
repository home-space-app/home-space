use std::collections::HashSet;

use protocol::UnlockerKind;

use uuid::Uuid;

use super::{FolderKey, NewUnlocker, Rewrapped, StoredUnlocker, StoredVault, UnlockerSource};
use crate::{Db, DbError, NodeId, UserId, backend::Conn, params::IdList};

macro_rules! vault_for_update {
    (postgres) => {
        concat!(vault_for_update!(sqlite), " FOR UPDATE")
    };
    (sqlite) => {
        "SELECT epoch FROM vaults WHERE user_id = $1"
    };
}

macro_rules! remove_unlockers {
    ($backend:ident) => {
        concat!(
            "DELETE FROM vault_unlockers WHERE user_id = $1 AND id ",
            in_ids!($backend, "$2")
        )
    };
}

impl Db {
    pub async fn vault(&self, user: UserId, devices: bool) -> Result<Option<StoredVault>, DbError> {
        let epoch = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, i32>(
            "SELECT epoch FROM vaults WHERE user_id = $1"
        )
        .bind(user)
        .fetch_optional(pool)
        .await)?;
        let Some(epoch) = epoch else {
            return Ok(None);
        };
        let unlockers = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            StoredUnlocker,
        >(
            "SELECT id, kind, name, credential_id, rp_id, prf_salt, wrapped_vault_key, created_at \
             FROM vault_unlockers WHERE user_id = $1 AND ($2 OR kind <> 'device') \
             ORDER BY created_at, id",
        )
        .bind(user)
        .bind(devices)
        .fetch_all(pool)
        .await)?;
        Ok(Some(StoredVault { epoch, unlockers }))
    }

    pub async fn add_vault_unlocker(
        &self,
        user: UserId,
        new: NewUnlocker<'_>,
    ) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        match lock_vault(tx.conn(), user).await? {
            Some(epoch) if epoch == new.epoch => {}
            Some(_) => return Err(DbError::Stale),
            None if matches!(new.source, UnlockerSource::Device(_)) => {
                return Err(DbError::Invalid);
            }
            None if new.epoch == 1 => {
                on_backend!(tx.conn(), |conn| sqlx::query(
                    "INSERT INTO vaults (user_id) VALUES ($1)"
                )
                .bind(user)
                .execute(conn)
                .await
                .map(drop))?;
            }
            None => return Err(DbError::Stale),
        }
        let (kind, key) = match new.source {
            UnlockerSource::SecurityKey(key) => (UnlockerKind::SecurityKey, Some(key)),
            UnlockerSource::Device(key) => (
                UnlockerKind::Device,
                Some(FolderKey {
                    name: key.name,
                    credential_id: key.credential_id,
                    rp_id: "",
                    prf_salt: key.prf_salt,
                }),
            ),
            UnlockerSource::Recovery => {
                on_backend!(tx.conn(), |conn| sqlx::query(
                    "DELETE FROM vault_unlockers WHERE user_id = $1 AND kind = $2"
                )
                .bind(user)
                .bind(UnlockerKind::Recovery)
                .execute(conn)
                .await
                .map(drop))?;
                (UnlockerKind::Recovery, None)
            }
        };
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO vault_unlockers \
             (id, user_id, kind, name, credential_id, rp_id, prf_salt, wrapped_vault_key) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(new.id)
        .bind(user)
        .bind(kind)
        .bind(key.map(|key| key.name))
        .bind(key.map(|key| key.credential_id))
        .bind(key.map(|key| key.rp_id).filter(|rp_id| !rp_id.is_empty()))
        .bind(key.map(|key| key.prf_salt))
        .bind(new.wrapped_vault_key)
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn remove_vault_unlocker(&self, user: UserId, id: Uuid) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        if lock_vault(tx.conn(), user).await?.is_none() {
            return Err(DbError::NotFound);
        }
        let removed = on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM vault_unlockers WHERE user_id = $1 AND id = $2"
        )
        .bind(user)
        .bind(id)
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        if removed == 0 {
            return Err(DbError::NotFound);
        }
        drop_vault_if_unused(tx.conn(), user).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn rotate_vault(
        &self,
        user: UserId,
        epoch: i32,
        unlockers: &[Rewrapped],
        folders: &[Rewrapped],
        remove: &[Uuid],
    ) -> Result<i32, DbError> {
        let mut tx = self.begin().await?;
        match lock_vault(tx.conn(), user).await? {
            Some(current) if current == epoch => {}
            Some(_) => return Err(DbError::Stale),
            None => return Err(DbError::NotFound),
        }
        let (existing, removing) = leaving(tx.conn(), user, unlockers, remove).await?;
        let remove = removing.iter().copied().collect::<IdList>();
        let staying: HashSet<Uuid> = existing
            .into_iter()
            .filter(|id| !removing.contains(id))
            .collect();
        if !same_ids(unlockers, &staying) {
            return Err(DbError::Invalid);
        }
        let locked = security_key_folders(tx.conn(), user).await?;
        if !same_ids(folders, &locked) {
            return Err(DbError::Invalid);
        }
        if staying.is_empty() && !locked.is_empty() {
            return Err(DbError::Conflict);
        }
        let next = epoch + 1;
        rewrap(tx.conn(), user, &remove, unlockers, folders, next).await?;
        drop_vault_if_unused(tx.conn(), user).await?;
        tx.commit().await?;
        Ok(next)
    }
}

async fn security_key_folders(conn: Conn<'_>, user: UserId) -> Result<HashSet<Uuid>, DbError> {
    let folders = on_backend!(conn, |conn| sqlx::query_scalar::<_, NodeId>(
        "SELECT node_id FROM protected_folders WHERE owner_id = $1 AND lock = 'security_key'",
    )
    .bind(user)
    .fetch_all(conn)
    .await)?;
    Ok(folders.into_iter().map(|id| id.0).collect())
}

async fn rewrap(
    mut conn: Conn<'_>,
    user: UserId,
    remove: &IdList,
    unlockers: &[Rewrapped],
    folders: &[Rewrapped],
    next: i32,
) -> Result<(), DbError> {
    on_backend!(
        conn.reborrow(),
        postgres: remove_unlockers!(postgres),
        sqlite: remove_unlockers!(sqlite),
        |conn, sql| sqlx::query(sql)
            .bind(user)
            .bind(remove)
            .execute(conn)
            .await
            .map(drop)
    )?;
    for unlocker in unlockers {
        on_backend!(conn.reborrow(), |conn| sqlx::query(
            "UPDATE vault_unlockers SET wrapped_vault_key = $3, \
             prf_salt = COALESCE($4, prf_salt) WHERE user_id = $1 AND id = $2",
        )
        .bind(user)
        .bind(unlocker.id)
        .bind(&unlocker.wrapped)
        .bind(unlocker.prf_salt.as_deref())
        .execute(conn)
        .await
        .map(drop))?;
    }
    for folder in folders {
        on_backend!(conn.reborrow(), |conn| sqlx::query(
            "UPDATE protected_folders SET wrapped_secret = $3, epoch = $4 \
             WHERE owner_id = $1 AND node_id = $2",
        )
        .bind(user)
        .bind(folder.id)
        .bind(&folder.wrapped)
        .bind(next)
        .execute(conn)
        .await
        .map(drop))?;
    }
    on_backend!(conn.reborrow(), |conn| sqlx::query(
        "UPDATE vaults SET epoch = $2 WHERE user_id = $1"
    )
    .bind(user)
    .bind(next)
    .execute(conn)
    .await
    .map(drop))?;
    Ok(())
}

async fn leaving(
    conn: Conn<'_>,
    user: UserId,
    unlockers: &[Rewrapped],
    remove: &[Uuid],
) -> Result<(Vec<Uuid>, HashSet<Uuid>), DbError> {
    let existing = on_backend!(conn, |conn| sqlx::query_as::<_, (Uuid, UnlockerKind)>(
        "SELECT id, kind FROM vault_unlockers WHERE user_id = $1"
    )
    .bind(user)
    .fetch_all(conn)
    .await)?;
    let mut removing: HashSet<Uuid> = remove.iter().copied().collect();
    if !removing
        .iter()
        .all(|id| existing.iter().any(|(known, _)| known == id))
    {
        return Err(DbError::NotFound);
    }
    removing.extend(existing.iter().filter_map(|(id, kind)| {
        (*kind == UnlockerKind::Device && !unlockers.iter().any(|given| given.id == *id))
            .then_some(*id)
    }));
    Ok((existing.into_iter().map(|(id, _)| id).collect(), removing))
}

pub(super) async fn lock_vault(conn: Conn<'_>, user: UserId) -> Result<Option<i32>, DbError> {
    let epoch = on_backend!(
        conn,
        postgres: vault_for_update!(postgres),
        sqlite: vault_for_update!(sqlite),
        |conn, sql| sqlx::query_scalar::<_, i32>(sql)
            .bind(user)
            .fetch_optional(conn)
            .await
    )?;
    Ok(epoch)
}

async fn drop_vault_if_unused(mut conn: Conn<'_>, user: UserId) -> Result<(), DbError> {
    let (unlockers, needing) = on_backend!(conn.reborrow(), |conn| {
        sqlx::query_as::<
        _,
        (i64, i64),
    >(
        "SELECT (SELECT COUNT(*) FROM vault_unlockers WHERE user_id = $1 AND kind <> 'device'), \
         (SELECT COUNT(*) FROM protected_folders WHERE owner_id = $1 AND lock = 'security_key') \
         + (SELECT COUNT(*) FROM vault_unlockers WHERE user_id = $1 AND kind = 'device')",
    )
    .bind(user)
    .fetch_one(conn)
    .await
    })?;
    match (unlockers, needing) {
        (0, 0) => {
            on_backend!(conn, |conn| sqlx::query(
                "DELETE FROM vaults WHERE user_id = $1"
            )
            .bind(user)
            .execute(conn)
            .await
            .map(drop))?;
            Ok(())
        }
        (0, _) => Err(DbError::Conflict),
        _ => Ok(()),
    }
}

fn same_ids(items: &[Rewrapped], ids: &HashSet<Uuid>) -> bool {
    let given: HashSet<Uuid> = items.iter().map(|item| item.id).collect();
    given.len() == items.len() && &given == ids
}
