use time::OffsetDateTime;
use uuid::Uuid;

use protocol::TransferState;

use crate::{
    Db, DbError, NodeId, NodeKind, UserId, accounts::lock_active_users, backend::Either,
    params::DbTime,
};

mod types;
pub use types::{ExpiredTransfer, IncomingScope, NewTransfer, SubtreeNode, Transfer, TransferItem};

macro_rules! transfer_query {
    ($where:literal) => {
        concat!(
            "SELECT t.id, t.sender_id, s.username AS sender_name, t.sender_device, \
             sd.name AS sender_device_name, t.recipient_id, r.username AS recipient_name, \
             t.recipient_device, rd.name AS recipient_device_name, t.state, t.total_bytes, \
             t.item_count, t.message, t.created_at, t.ready_at, t.expires_at, t.finished_at, \
             (SELECT count(*) FROM transfer_items i \
              WHERE i.transfer_id = t.id AND i.kind = 'file') AS file_count, \
             (SELECT CASE WHEN count(*) = 1 THEN min(i.path) END FROM transfer_items i \
              WHERE i.transfer_id = t.id AND i.path NOT LIKE '%/%') AS name, \
             (SELECT i.mime FROM transfer_items i \
              WHERE i.transfer_id = t.id AND i.kind = 'file' AND t.item_count = 1) AS mime \
             FROM transfers t \
             JOIN users s ON s.id = t.sender_id \
             JOIN users r ON r.id = t.recipient_id \
             JOIN devices rd ON rd.user_id = t.recipient_id AND rd.id = t.recipient_device \
             LEFT JOIN devices sd ON sd.user_id = t.sender_id AND sd.id = t.sender_device \
             WHERE ",
            $where
        )
    };
}

macro_rules! subtree {
    ($backend:ident) => {
        concat!(
            "WITH RECURSIVE tree AS ( \
                 SELECT id, owner_id, parent_id, kind, name, size, sha256, mime, version, \
                 created_at, updated_at, edited_on, blob_id, CAST('' AS TEXT) AS rel FROM nodes \
                 WHERE id = $1 AND owner_id = $2 AND ",
            visible!("nodes"),
            " AND ",
            unprotected!($backend, "nodes"),
            " AND NOT EXISTS (SELECT 1 FROM protected_folders p WHERE p.node_id = nodes.id) \
                 UNION ALL \
                 SELECT n.id, n.owner_id, n.parent_id, n.kind, n.name, n.size, n.sha256, \
                 n.mime, n.version, n.created_at, n.updated_at, n.edited_on, n.blob_id, \
                 t.rel || '/' || n.name FROM nodes n \
                 JOIN tree t ON n.parent_id = t.id AND n.owner_id = $2 \
                 WHERE n.trashed_at IS NULL \
                 AND NOT EXISTS (SELECT 1 FROM protected_folders p WHERE p.node_id = n.id) \
             ) SELECT * FROM tree ORDER BY rel"
        )
    };
}

impl Db {
    pub async fn create_transfer(&self, new: NewTransfer) -> Result<Transfer, DbError> {
        let total_bytes = new
            .items
            .iter()
            .filter(|item| item.kind == NodeKind::File)
            .map(|item| item.size)
            .sum::<i64>();
        let ready = new
            .items
            .iter()
            .all(|item| item.kind == NodeKind::Folder || item.sha256.is_some());
        let state = if ready {
            TransferState::Ready
        } else {
            TransferState::Uploading
        };
        let mut tx = self.begin().await?;
        lock_active_users(tx.conn(), &[new.sender, new.recipient]).await?;
        let same_tenant = on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM users s JOIN users r ON r.tenant_id = s.tenant_id \
             WHERE s.id = $1 AND r.id = $2)",
        )
        .bind(new.sender)
        .bind(new.recipient)
        .fetch_one(conn)
        .await)?;
        if !same_tenant {
            return Err(DbError::NotFound);
        }
        on_backend!(tx.conn(), |conn| sqlx::query(
            "INSERT INTO transfers (id, sender_id, sender_device, recipient_id, \
             recipient_device, state, total_bytes, item_count, message, expires_at, ready_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, CASE WHEN $11 THEN $12 END)",
        )
        .bind(new.id)
        .bind(new.sender)
        .bind(new.sender_device)
        .bind(new.recipient)
        .bind(new.recipient_device)
        .bind(state)
        .bind(total_bytes)
        .bind(i32::try_from(new.items.len()).map_err(|_| DbError::Invalid)?)
        .bind(new.message)
        .bind(DbTime(new.expires_at))
        .bind(ready)
        .bind(DbTime::now())
        .execute(conn)
        .await
        .map(drop))?;
        for item in &new.items {
            on_backend!(tx.conn(), |conn| sqlx::query(
                "INSERT INTO transfer_items \
                 (id, transfer_id, path, kind, size, sha256, mime, modified_at, node_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(item.id)
            .bind(new.id)
            .bind(&item.path)
            .bind(item.kind)
            .bind(item.size)
            .bind(&item.sha256)
            .bind(&item.mime)
            .bind(item.modified_at.map(DbTime))
            .bind(item.node_id)
            .execute(conn)
            .await
            .map(drop))?;
        }
        let transfer = on_backend!(tx.conn(), |conn| sqlx::query_as::<_, Transfer>(
            transfer_query!("t.id = $1")
        )
        .bind(new.id)
        .fetch_one(conn)
        .await)?;
        tx.commit().await?;
        Ok(transfer)
    }

    pub async fn transfer(&self, caller: UserId, id: Uuid) -> Result<Transfer, DbError> {
        let transfer = on_backend!(self.backend.writer(), |pool| sqlx::query_as::<_, Transfer>(
            transfer_query!("t.id = $1 AND (t.sender_id = $2 OR t.recipient_id = $2)")
        )
        .bind(id)
        .bind(caller)
        .fetch_one(pool)
        .await)?;
        Ok(transfer)
    }

    pub async fn transfer_items(&self, id: Uuid) -> Result<Vec<TransferItem>, DbError> {
        let items = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            TransferItem,
        >(
            "SELECT id, transfer_id, path, kind, size, sha256, mime, modified_at, node_id \
             FROM transfer_items WHERE transfer_id = $1 ORDER BY path",
        )
        .bind(id)
        .fetch_all(pool)
        .await)?;
        Ok(items)
    }

    pub async fn sent_transfer_item(
        &self,
        sender: UserId,
        item: Uuid,
    ) -> Result<(Transfer, TransferItem), DbError> {
        let item = on_backend!(self.backend.reader(), |pool| sqlx::query_as::<
            _,
            TransferItem,
        >(
            "SELECT i.id, i.transfer_id, i.path, i.kind, i.size, i.sha256, i.mime, \
             i.modified_at, i.node_id FROM transfer_items i \
             JOIN transfers t ON t.id = i.transfer_id WHERE i.id = $1 AND t.sender_id = $2",
        )
        .bind(item)
        .bind(sender)
        .fetch_one(pool)
        .await)?;
        let transfer = self.transfer(sender, item.transfer_id).await?;
        Ok((transfer, item))
    }

    pub async fn incoming_transfers(
        &self,
        recipient: UserId,
        scope: IncomingScope,
    ) -> Result<Vec<Transfer>, DbError> {
        let (to_device, not_from_device) = match scope {
            IncomingScope::ToDevice(device) => (Some(device), None),
            IncomingScope::AllExceptFrom(device) => (None, device),
        };
        let transfers = on_backend!(self.backend.writer(), |pool| sqlx::query_as::<_, Transfer>(
            transfer_query!(
                "t.recipient_id = $1 AND t.state IN ('ready', 'declined') \
             AND ($2 IS NULL OR t.recipient_device = $2) \
             AND ($3 IS NULL OR t.sender_device IS DISTINCT FROM $3) \
             ORDER BY t.created_at DESC, t.id"
            )
        )
        .bind(recipient)
        .bind(to_device)
        .bind(not_from_device)
        .fetch_all(pool)
        .await)?;
        Ok(transfers)
    }

    pub async fn outgoing_transfers(
        &self,
        sender: UserId,
        device: Option<Uuid>,
    ) -> Result<Vec<Transfer>, DbError> {
        let transfers = on_backend!(self.backend.writer(), |pool| sqlx::query_as::<_, Transfer>(
            transfer_query!(
                "t.sender_id = $1 AND t.sender_device IS NOT DISTINCT FROM $2 \
             ORDER BY t.created_at DESC, t.id"
            )
        )
        .bind(sender)
        .bind(device)
        .fetch_all(pool)
        .await)?;
        Ok(transfers)
    }

    pub async fn store_transfer_item(
        &self,
        item: Uuid,
        sha256: &[u8],
    ) -> Result<Option<Transfer>, DbError> {
        let mut tx = self.begin().await?;
        let transfer_id = on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, Uuid>(
            "UPDATE transfer_items SET sha256 = $2 \
             WHERE id = $1 AND EXISTS (SELECT 1 FROM transfers t \
                 WHERE t.id = transfer_items.transfer_id AND t.state = 'uploading') \
             RETURNING transfer_id",
        )
        .bind(item)
        .bind(sha256)
        .fetch_one(conn)
        .await)?;
        let ready = on_backend!(tx.conn(), |conn| sqlx::query(
            "UPDATE transfers SET state = 'ready', ready_at = $2 \
             WHERE id = $1 AND state = 'uploading' AND NOT EXISTS ( \
                 SELECT 1 FROM transfer_items WHERE transfer_id = $1 \
                 AND kind = 'file' AND sha256 IS NULL)",
        )
        .bind(transfer_id)
        .bind(DbTime::now())
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        let transfer = if ready == 1 {
            Some(on_backend!(tx.conn(), |conn| {
                sqlx::query_as::<_, Transfer>(transfer_query!("t.id = $1"))
                    .bind(transfer_id)
                    .fetch_one(conn)
                    .await
            })?)
        } else {
            None
        };
        tx.commit().await?;
        Ok(transfer)
    }

    pub async fn finish_transfer(
        &self,
        id: Uuid,
        from: &[TransferState],
        to: TransferState,
    ) -> Result<bool, DbError> {
        let now = DbTime::now();
        let finished = match self.backend.writer() {
            Either::Postgres(pool) => sqlx::query(
                "UPDATE transfers SET state = $3, finished_at = $4 \
                 WHERE id = $1 AND state = ANY($2)",
            )
            .bind(id)
            .bind(from)
            .bind(to)
            .bind(now)
            .execute(pool)
            .await?
            .rows_affected(),
            Either::Sqlite(pool) => sqlx::query(
                "UPDATE transfers SET state = $3, finished_at = $4 \
                 WHERE id = $1 AND state IN (SELECT value FROM json_each($2))",
            )
            .bind(id)
            .bind(serde_json::to_string(from).map_err(|_| DbError::Invalid)?)
            .bind(to)
            .bind(now)
            .execute(pool)
            .await?
            .rows_affected(),
        };
        Ok(finished == 1)
    }

    pub async fn reopen_transfer(&self, id: Uuid) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "UPDATE transfers SET state = 'ready', finished_at = NULL \
             WHERE id = $1 AND state = 'saved'",
        )
        .bind(id)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn transfer_uploads(&self, id: Uuid) -> Result<Vec<Uuid>, DbError> {
        let uploads = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, Uuid>(
            "SELECT u.id FROM uploads u JOIN transfer_items i ON i.id = u.transfer_item_id \
             WHERE i.transfer_id = $1",
        )
        .bind(id)
        .fetch_all(pool)
        .await)?;
        Ok(uploads)
    }

    pub async fn expire_transfers(
        &self,
        now: OffsetDateTime,
    ) -> Result<(Vec<ExpiredTransfer>, Vec<Uuid>), DbError> {
        let mut tx = self.begin().await?;
        let uploads = on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, Uuid>(
            "DELETE FROM uploads WHERE transfer_item_id IN ( \
                 SELECT i.id FROM transfer_items i JOIN transfers t ON t.id = i.transfer_id \
                 WHERE t.expires_at < $1) \
             RETURNING id",
        )
        .bind(DbTime(now))
        .fetch_all(conn)
        .await)?;
        let expired = on_backend!(tx.conn(), |conn| {
            sqlx::query_as::<_, (Uuid, UserId, UserId)>(
                "DELETE FROM transfers WHERE expires_at < $1 \
             RETURNING id, sender_id, recipient_id",
            )
            .bind(DbTime(now))
            .fetch_all(conn)
            .await
        })?;
        tx.commit().await?;
        let expired = expired
            .into_iter()
            .map(|(id, sender_id, recipient_id)| ExpiredTransfer {
                id,
                sender_id,
                recipient_id,
            })
            .collect();
        Ok((expired, uploads))
    }

    pub async fn transfer_ids(&self) -> Result<Vec<Uuid>, DbError> {
        let ids = on_backend!(self.backend.reader(), |pool| sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM transfers"
        )
        .fetch_all(pool)
        .await)?;
        Ok(ids)
    }

    pub async fn subtree(&self, owner: UserId, id: NodeId) -> Result<Vec<SubtreeNode>, DbError> {
        let nodes = on_backend!(
            self.backend.reader(),
            postgres: subtree!(postgres),
            sqlite: subtree!(sqlite),
            |pool, sql| sqlx::query_as::<_, SubtreeNode>(sql)
                .bind(id)
                .bind(owner)
                .fetch_all(pool)
                .await
        )?;
        if nodes.is_empty() {
            return Err(DbError::NotFound);
        }
        Ok(nodes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewDevice;

    struct Fixture {
        db: Db,
        alice: UserId,
        bob: UserId,
        phone: Uuid,
    }

    async fn fixture(db: Db) -> Fixture {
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
        let phone = Uuid::now_v7();
        db.register_device(
            bob,
            NewDevice {
                id: phone,
                name: "Phone",
                platform: "android",
                version: None,
                requires: &[],
            },
        )
        .await
        .expect("phone");
        Fixture {
            db,
            alice,
            bob,
            phone,
        }
    }

    fn item(path: &str, kind: NodeKind, sha256: Option<Vec<u8>>) -> TransferItem {
        TransferItem {
            id: Uuid::now_v7(),
            transfer_id: Uuid::nil(),
            path: path.to_owned(),
            kind,
            size: 3,
            sha256,
            mime: None,
            modified_at: None,
            node_id: None,
        }
    }

    fn transfer(f: &Fixture, items: Vec<TransferItem>, expires_in: time::Duration) -> NewTransfer {
        NewTransfer {
            id: Uuid::now_v7(),
            sender: f.alice,
            sender_device: None,
            recipient: f.bob,
            recipient_device: f.phone,
            message: None,
            expires_at: OffsetDateTime::now_utc() + expires_in,
            items,
        }
    }

    #[db::test]
    async fn a_transfer_is_ready_once_every_file_is_in(db: Db) {
        let f = fixture(db).await;
        let a = item("a.txt", NodeKind::File, None);
        let b = item("b.txt", NodeKind::File, None);
        let new = transfer(
            &f,
            vec![item("dir", NodeKind::Folder, None), a.clone(), b.clone()],
            time::Duration::hours(1),
        );
        let created = f.db.create_transfer(new).await.expect("create");
        assert_eq!(created.state, TransferState::Uploading);
        assert_eq!(created.total_bytes, 6);
        assert_eq!(
            created.mime, None,
            "only a single file has a type of its own"
        );
        assert_eq!(created.recipient_device_name, "Phone");
        assert!(
            f.db.incoming_transfers(f.bob, IncomingScope::AllExceptFrom(None))
                .await
                .expect("incoming")
                .is_empty()
        );

        assert_eq!(
            f.db.store_transfer_item(a.id, b"aaa").await.expect("a"),
            None
        );
        let ready = f.db.store_transfer_item(b.id, b"bbb").await.expect("b");
        assert_eq!(ready.map(|t| t.state), Some(TransferState::Ready));
        assert_eq!(
            f.db.incoming_transfers(f.bob, IncomingScope::ToDevice(f.phone))
                .await
                .expect("incoming")
                .len(),
            1
        );
        assert!(
            f.db.incoming_transfers(f.bob, IncomingScope::ToDevice(Uuid::now_v7()))
                .await
                .expect("other device")
                .is_empty()
        );
    }

    #[db::test]
    async fn a_single_file_carries_its_type(db: Db) {
        let f = fixture(db).await;
        let link = TransferItem {
            mime: Some("text/uri-list".to_owned()),
            ..item("link.uris", NodeKind::File, None)
        };
        let created =
            f.db.create_transfer(transfer(&f, vec![link], time::Duration::hours(1)))
                .await
                .expect("create");
        assert_eq!(created.mime.as_deref(), Some("text/uri-list"));
    }

    #[db::test]
    async fn only_the_sender_and_the_recipient_see_a_transfer(db: Db) {
        let f = fixture(db).await;
        let carol =
            f.db.create_user(crate::TenantId::DEFAULT, "carol", "x")
                .await
                .expect("carol")
                .id;
        let new = transfer(
            &f,
            vec![item("a.txt", NodeKind::File, Some(vec![1]))],
            time::Duration::hours(1),
        );
        let id = f.db.create_transfer(new).await.expect("create").id;

        assert!(f.db.transfer(f.alice, id).await.is_ok());
        assert!(f.db.transfer(f.bob, id).await.is_ok());
        assert!(matches!(
            f.db.transfer(carol, id).await,
            Err(DbError::NotFound)
        ));
    }

    #[db::test]
    async fn a_finished_transfer_cannot_finish_again(db: Db) {
        let f = fixture(db).await;
        let new = transfer(
            &f,
            vec![item("a.txt", NodeKind::File, Some(vec![1]))],
            time::Duration::hours(1),
        );
        let id = f.db.create_transfer(new).await.expect("create").id;
        let ready = [TransferState::Ready];

        assert!(
            f.db.finish_transfer(id, &ready, TransferState::Declined)
                .await
                .expect("decline")
        );
        assert!(
            !f.db
                .finish_transfer(id, &ready, TransferState::Downloaded)
                .await
                .expect("download")
        );
    }

    #[db::test]
    async fn expired_transfers_are_removed(db: Db) {
        let f = fixture(db).await;
        let old = transfer(
            &f,
            vec![item("a.txt", NodeKind::File, None)],
            -time::Duration::minutes(1),
        );
        let fresh = transfer(
            &f,
            vec![item("a.txt", NodeKind::File, None)],
            time::Duration::hours(1),
        );
        let old = f.db.create_transfer(old).await.expect("old").id;
        let fresh = f.db.create_transfer(fresh).await.expect("fresh").id;

        let (expired, _) =
            f.db.expire_transfers(OffsetDateTime::now_utc())
                .await
                .expect("expire");

        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].id, old);
        assert_eq!(f.db.transfer_ids().await.expect("ids"), vec![fresh]);
    }
}
