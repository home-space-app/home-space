use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{Db, DbError, NodeId, UserId, accounts::lock_active_users, params::DbTime};

#[derive(Clone, Debug, PartialEq, FromRow)]
pub struct Upload {
    pub id: Uuid,
    pub owner_id: UserId,
    pub parent_id: Option<NodeId>,
    pub node_id: Option<NodeId>,
    pub name: String,
    pub size: i64,
    pub mime: Option<String>,
    pub modified_at: Option<OffsetDateTime>,
    pub device_id: Option<Uuid>,
    pub keep_both: bool,
    pub version_of: Option<NodeId>,
    pub auto_upload: bool,
    pub transfer_item_id: Option<Uuid>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Clone, Debug)]
pub struct NewUpload {
    pub id: Uuid,
    pub parent_id: Option<NodeId>,
    pub node_id: Option<NodeId>,
    pub name: String,
    pub size: i64,
    pub mime: Option<String>,
    pub modified_at: Option<OffsetDateTime>,
    pub device_id: Option<Uuid>,
    pub keep_both: bool,
    pub version_of: Option<NodeId>,
    pub auto_upload: bool,
    pub transfer_item_id: Option<Uuid>,
}

macro_rules! upload_columns {
    () => {
        "id, owner_id, parent_id, node_id, name, size, mime, modified_at, device_id, keep_both, \
         version_of, auto_upload, transfer_item_id, created_at, updated_at"
    };
}

impl Db {
    pub async fn create_upload(&self, owner: UserId, new: NewUpload) -> Result<Upload, DbError> {
        let mut tx = self.begin().await?;
        let mut users = vec![owner];
        if let Some(item) = new.transfer_item_id {
            users.extend(on_backend!(tx.conn(), |conn| sqlx::query_scalar::<
                _,
                UserId,
            >(
                "SELECT t.recipient_id FROM transfer_items i \
                     JOIN transfers t ON t.id = i.transfer_id WHERE i.id = $1",
            )
            .bind(item)
            .fetch_optional(conn)
            .await)?);
        }
        lock_active_users(tx.conn(), &users).await?;
        let upload = on_backend!(tx.conn(), |conn| sqlx::query_as::<_, Upload>(concat!(
            "INSERT INTO uploads \
             (id, owner_id, parent_id, node_id, name, size, mime, modified_at, device_id, \
              keep_both, version_of, auto_upload, transfer_item_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING ",
            upload_columns!()
        ))
        .bind(new.id)
        .bind(owner)
        .bind(new.parent_id)
        .bind(new.node_id)
        .bind(new.name)
        .bind(new.size)
        .bind(new.mime)
        .bind(new.modified_at.map(DbTime))
        .bind(new.device_id)
        .bind(new.keep_both)
        .bind(new.version_of)
        .bind(new.auto_upload)
        .bind(new.transfer_item_id)
        .fetch_one(conn)
        .await)?;
        tx.commit().await?;
        Ok(upload)
    }

    pub async fn get_upload(&self, owner: UserId, id: Uuid) -> Result<Upload, DbError> {
        let upload = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, Upload>(
            concat!(
                "SELECT ",
                upload_columns!(),
                " FROM uploads WHERE id = $1 AND owner_id = $2"
            )
        )
        .bind(id)
        .bind(owner)
        .fetch_one(pool)
        .await)?;
        Ok(upload)
    }

    pub async fn uploads(
        &self,
        owner: UserId,
        device: Option<Uuid>,
    ) -> Result<Vec<Upload>, DbError> {
        let uploads = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<_, Upload>(
            concat!(
                "SELECT ",
                upload_columns!(),
                " FROM uploads WHERE owner_id = $1 AND ($2 IS NULL OR device_id = $2) \
             ORDER BY created_at, id"
            )
        )
        .bind(owner)
        .bind(device)
        .fetch_all(pool)
        .await)?;
        Ok(uploads)
    }

    pub async fn touch_upload(&self, id: Uuid) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE uploads SET updated_at = $2 WHERE id = $1"
        )
        .bind(id)
        .bind(DbTime::now())
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn delete_upload(&self, id: Uuid) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM uploads WHERE id = $1"
        )
        .bind(id)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn upload_ids(&self) -> Result<Vec<Uuid>, DbError> {
        let ids = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM uploads"
        )
        .fetch_all(pool)
        .await)?;
        Ok(ids)
    }

    pub async fn expire_uploads(&self, before: OffsetDateTime) -> Result<Vec<Uuid>, DbError> {
        let ids = on_backend!(self.backend.writer(), |pool| sqlx::query_scalar::<_, Uuid>(
            "DELETE FROM uploads WHERE updated_at < $1 RETURNING id"
        )
        .bind(DbTime(before))
        .fetch_all(pool)
        .await)?;
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_upload(name: &str) -> NewUpload {
        NewUpload {
            id: Uuid::now_v7(),
            parent_id: None,
            node_id: None,
            name: name.to_owned(),
            size: 10,
            mime: None,
            modified_at: None,
            device_id: None,
            keep_both: false,
            version_of: None,
            auto_upload: false,
            transfer_item_id: None,
        }
    }

    #[db::test]
    async fn uploads_are_scoped_to_their_owner(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let bob = db
            .create_user(crate::TenantId::DEFAULT, "bob", "x")
            .await
            .expect("bob")
            .id;
        let upload = db
            .create_upload(alice, new_upload("a.bin"))
            .await
            .expect("create");
        assert_eq!(db.get_upload(alice, upload.id).await.expect("get"), upload);
        assert!(matches!(
            db.get_upload(bob, upload.id).await,
            Err(DbError::NotFound)
        ));
    }

    #[db::test]
    async fn uploads_can_be_listed_by_device(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let bob = db
            .create_user(crate::TenantId::DEFAULT, "bob", "x")
            .await
            .expect("bob")
            .id;
        let laptop = Uuid::now_v7();
        let from_laptop = db
            .create_upload(
                alice,
                NewUpload {
                    device_id: Some(laptop),
                    ..new_upload("a.bin")
                },
            )
            .await
            .expect("laptop");
        let unnamed = db
            .create_upload(alice, new_upload("b.bin"))
            .await
            .expect("unnamed");
        db.create_upload(bob, new_upload("c.bin"))
            .await
            .expect("bob");

        let ids = |uploads: Vec<Upload>| uploads.into_iter().map(|u| u.id).collect::<Vec<_>>();
        assert_eq!(
            ids(db.uploads(alice, None).await.expect("all")),
            [from_laptop.id, unnamed.id]
        );
        assert_eq!(
            ids(db.uploads(alice, Some(laptop)).await.expect("laptop")),
            [from_laptop.id]
        );
    }

    #[db::test]
    async fn invalid_names_are_rejected(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        assert!(matches!(
            db.create_upload(alice, new_upload("a/b")).await,
            Err(DbError::Invalid)
        ));
    }

    #[db::test]
    async fn only_stale_uploads_expire(db: Db) {
        let alice = db
            .create_user(crate::TenantId::DEFAULT, "alice", "x")
            .await
            .expect("alice")
            .id;
        let upload = db
            .create_upload(alice, new_upload("a.bin"))
            .await
            .expect("create");
        let past = OffsetDateTime::now_utc() - time::Duration::hours(1);
        assert!(db.expire_uploads(past).await.expect("expire").is_empty());
        let future = OffsetDateTime::now_utc() + time::Duration::hours(1);
        assert_eq!(
            db.expire_uploads(future).await.expect("expire"),
            [upload.id]
        );
        assert!(db.upload_ids().await.expect("ids").is_empty());
    }
}
