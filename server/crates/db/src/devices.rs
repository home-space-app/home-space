use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use protocol::{DeviceVisibility, UserRef};

use crate::{
    Db, DbError, UserId,
    params::{DbTime, IdList, TextList},
};

macro_rules! visibility_for_update {
    (postgres) => {
        concat!(visibility_for_update!(sqlite), " FOR UPDATE")
    };
    (sqlite) => {
        "SELECT visibility FROM devices WHERE user_id = $1 AND id = $2"
    };
}

macro_rules! add_device_viewers {
    ($backend:ident) => {
        concat!(
            "INSERT INTO device_viewers (owner_id, device_id, viewer_id) \
             SELECT $1, $2, u.id FROM users u JOIN users o ON o.tenant_id = u.tenant_id \
             WHERE o.id = $1 AND u.id ",
            in_ids!($backend, "$3")
        )
    };
}

#[derive(Clone, Copy, Debug)]
pub struct NewDevice<'a> {
    pub id: Uuid,
    pub name: &'a str,
    pub platform: &'a str,
    pub version: Option<&'a str>,
    pub requires: &'a [String],
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct Device {
    pub id: Uuid,
    pub name: String,
    pub platform: String,
    pub created_at: OffsetDateTime,
    pub last_seen_at: OffsetDateTime,
    pub signed_in: bool,
    pub uploads: i64,
    pub visibility: DeviceVisibility,
    pub client_version: Option<String>,
    #[sqlx(try_from = "TextList")]
    pub client_requires: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct TargetDevice {
    pub owner_id: UserId,
    pub owner_name: String,
    pub id: Uuid,
    pub name: String,
    pub platform: String,
    pub signed_in: bool,
}

macro_rules! can_see_device {
    ($viewer:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM users o JOIN users vw ON vw.tenant_id = o.tenant_id \
                 WHERE o.id = d.user_id AND vw.id = ",
            $viewer,
            " AND o.disabled_at IS NULL) \
             AND ((d.user_id = ",
            $viewer,
            " AND d.visibility <> 'hidden') OR d.visibility = 'everyone' \
             OR (d.visibility = 'users' AND EXISTS (SELECT 1 FROM device_viewers v \
                 WHERE v.owner_id = d.user_id AND v.device_id = d.id AND v.viewer_id = ",
            $viewer,
            ")))"
        )
    };
}

impl Db {
    pub async fn register_device(
        &self,
        user: UserId,
        device: NewDevice<'_>,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO devices (user_id, id, name, platform, client_version, client_requires) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             ON CONFLICT (user_id, id) DO UPDATE \
             SET platform = EXCLUDED.platform, client_version = EXCLUDED.client_version, \
             client_requires = EXCLUDED.client_requires, last_seen_at = $7",
        )
        .bind(user)
        .bind(device.id)
        .bind(device.name)
        .bind(device.platform)
        .bind(device.version)
        .bind(TextList::from(device.requires.to_vec()))
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn set_device_client(
        &self,
        user: UserId,
        id: Uuid,
        version: Option<&str>,
        requires: &[String],
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE devices SET client_version = $3, client_requires = $4 \
             WHERE user_id = $1 AND id = $2",
        )
        .bind(user)
        .bind(id)
        .bind(version)
        .bind(TextList::from(requires.to_vec()))
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn devices(&self, user: UserId) -> Result<Vec<Device>, DbError> {
        let devices = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, Device>(
            "SELECT d.id, d.name, d.platform, d.created_at, d.last_seen_at, \
             EXISTS (SELECT 1 FROM sessions s WHERE s.user_id = d.user_id \
                     AND s.device_id = d.id AND s.expires_at > $2) AS signed_in, \
             (SELECT count(*) FROM uploads u WHERE u.owner_id = d.user_id \
              AND u.device_id = d.id) AS uploads, d.visibility, d.client_version, \
             d.client_requires \
             FROM devices d WHERE d.user_id = $1 ORDER BY d.last_seen_at DESC, d.id",
        )
        .bind(user)
        .bind(DbTime::now())
        .fetch_all(pool)
        .await)?;
        Ok(devices)
    }

    pub async fn device_viewers(&self, user: UserId) -> Result<Vec<(Uuid, UserRef)>, DbError> {
        let rows = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            (Uuid, UserId, String),
        >(concat!(
            "SELECT v.device_id, u.id, u.username FROM device_viewers v \
             JOIN users u ON u.id = v.viewer_id WHERE v.owner_id = $1 ORDER BY ",
            name_order!("u.username")
        ))
        .bind(user)
        .fetch_all(pool)
        .await)?;
        Ok(rows
            .into_iter()
            .map(|(device, id, username)| (device, UserRef { id, username }))
            .collect())
    }

    pub async fn set_device_visibility(
        &self,
        user: UserId,
        id: Uuid,
        visibility: DeviceVisibility,
        viewers: &[UserId],
    ) -> Result<Vec<UserId>, DbError> {
        let mut tx = self.begin().await?;
        let before = on_backend!(
            tx.conn(),
            postgres: visibility_for_update!(postgres),
            sqlite: visibility_for_update!(sqlite),
            |conn, sql| sqlx::query_scalar::<_, DeviceVisibility>(sql)
                .bind(user)
                .bind(id)
                .fetch_one(conn)
                .await
        )?;
        let mut affected = on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, UserId>(
            "DELETE FROM device_viewers WHERE owner_id = $1 AND device_id = $2 \
             RETURNING viewer_id",
        )
        .bind(user)
        .bind(id)
        .fetch_all(conn)
        .await)?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE devices SET visibility = $3 WHERE user_id = $1 AND id = $2"
        )
        .bind(user)
        .bind(id)
        .bind(visibility)
        .execute(conn)
        .await
        .map(drop))?;
        if visibility == DeviceVisibility::Users {
            if viewers.contains(&user) {
                return Err(DbError::Invalid);
            }
            let mut unique = viewers.iter().map(|viewer| viewer.0).collect::<Vec<_>>();
            unique.sort_unstable();
            unique.dedup();
            let ids = viewers.iter().map(|viewer| viewer.0).collect::<IdList>();
            let inserted = on_backend!(
                tx.conn(),
                postgres: add_device_viewers!(postgres),
                sqlite: add_device_viewers!(sqlite),
                |conn, sql| sqlx::query(sql)
                    .bind(user)
                    .bind(id)
                    .bind(&ids)
                    .execute(conn)
                    .await
                    .map(|done| done.rows_affected())
            )?;
            if usize::try_from(inserted).ok() != Some(unique.len()) {
                return Err(DbError::Invalid);
            }
            affected.extend(viewers.iter().copied());
        }
        if before == DeviceVisibility::Everyone || visibility == DeviceVisibility::Everyone {
            affected.extend(on_backend!(tx.conn(), |conn| sqlx::query_scalar::<
                _,
                UserId,
            >(
                "SELECT u.id FROM users u JOIN users o ON o.tenant_id = u.tenant_id \
                     WHERE o.id = $1 AND u.id <> $1",
            )
            .bind(user)
            .fetch_all(conn)
            .await)?);
        }
        tx.commit().await?;
        affected.sort_unstable_by_key(|viewer| viewer.0);
        affected.dedup();
        Ok(affected)
    }

    pub async fn transfer_targets(&self, viewer: UserId) -> Result<Vec<TargetDevice>, DbError> {
        let devices = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            TargetDevice,
        >(concat!(
            "SELECT d.user_id AS owner_id, u.username AS owner_name, d.id, d.name, d.platform, \
             EXISTS (SELECT 1 FROM sessions s WHERE s.user_id = d.user_id \
                     AND s.device_id = d.id AND s.expires_at > $2) AS signed_in \
             FROM devices d JOIN users u ON u.id = d.user_id WHERE ",
            can_see_device!("$1"),
            " ORDER BY d.user_id <> $1, ",
            name_order!("u.username"),
            ", signed_in DESC, d.last_seen_at DESC, d.id"
        ))
        .bind(viewer)
        .bind(DbTime::now())
        .fetch_all(pool)
        .await)?;
        Ok(devices)
    }

    pub async fn can_send_to(
        &self,
        viewer: UserId,
        owner: UserId,
        id: Uuid,
    ) -> Result<bool, DbError> {
        let visible = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_scalar::<_, bool>(concat!(
                "SELECT EXISTS (SELECT 1 FROM devices d WHERE d.user_id = $2 AND d.id = $3 AND ",
                can_see_device!("$1"),
                ")"
            ))
            .bind(viewer)
            .bind(owner)
            .bind(id)
            .fetch_one(pool)
            .await
        })?;
        Ok(visible)
    }

    pub async fn rename_device(&self, user: UserId, id: Uuid, name: &str) -> Result<(), DbError> {
        let renamed = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE devices SET name = $3 WHERE user_id = $1 AND id = $2"
        )
        .bind(user)
        .bind(id)
        .bind(name)
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        if renamed == 0 {
            Err(DbError::NotFound)
        } else {
            Ok(())
        }
    }

    pub async fn touch_device(&self, user: UserId, id: Uuid) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE devices SET last_seen_at = $3 WHERE user_id = $1 AND id = $2"
        )
        .bind(user)
        .bind(id)
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn prune_devices(&self, seen_before: OffsetDateTime) -> Result<u64, DbError> {
        let pruned = on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM devices WHERE last_seen_at < $1 \
             AND NOT EXISTS (SELECT 1 FROM sessions s WHERE s.user_id = devices.user_id \
                             AND s.device_id = devices.id AND s.expires_at > $2)",
        )
        .bind(DbTime(seen_before))
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(|done| done.rows_affected()))?;
        Ok(pruned)
    }

    pub async fn sign_out_device(&self, user: UserId, id: Uuid) -> Result<(), DbError> {
        let mut tx = self.begin().await?;
        on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, i32>(
            "SELECT 1 FROM devices WHERE user_id = $1 AND id = $2"
        )
        .bind(user)
        .bind(id)
        .fetch_one(conn)
        .await)?;
        on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM sessions WHERE user_id = $1 AND device_id = $2"
        )
        .bind(user)
        .bind(id)
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn remove_device(&self, user: UserId, id: Uuid) -> Result<Vec<UserId>, DbError> {
        let mut tx = self.begin().await?;
        let visibility = on_backend!(
            tx.conn(),
            postgres: visibility_for_update!(postgres),
            sqlite: visibility_for_update!(sqlite),
            |conn, sql| sqlx::query_scalar::<_, DeviceVisibility>(sql)
                .bind(user)
                .bind(id)
                .fetch_one(conn)
                .await
        )?;
        let affected = if visibility == DeviceVisibility::Everyone {
            on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, UserId>(
                "SELECT u.id FROM users u JOIN users o ON o.tenant_id = u.tenant_id \
                 WHERE o.id = $1 AND u.id <> $1",
            )
            .bind(user)
            .fetch_all(conn)
            .await)?
        } else {
            on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, UserId>(
                "SELECT viewer_id FROM device_viewers WHERE owner_id = $1 AND device_id = $2",
            )
            .bind(user)
            .bind(id)
            .fetch_all(conn)
            .await)?
        };
        on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM devices WHERE user_id = $1 AND id = $2"
        )
        .bind(user)
        .bind(id)
        .execute(conn)
        .await
        .map(drop))?;
        tx.commit().await?;
        Ok(affected)
    }
}

#[cfg(test)]
mod tests;
