use sqlx::FromRow;
use time::OffsetDateTime;

use crate::{Db, DbError, GroupId, TenantId, UserId};

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct StoredGroup {
    pub id: GroupId,
    pub name: String,
    pub created_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct GroupMember {
    pub group_id: GroupId,
    pub user_id: UserId,
    pub username: String,
}

macro_rules! members_select {
    () => {
        "SELECT m.group_id, u.id AS user_id, u.username FROM group_members m \
         JOIN users u ON u.id = m.user_id"
    };
}

impl Db {
    pub async fn groups(&self, tenant: TenantId) -> Result<Vec<StoredGroup>, DbError> {
        let groups = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, StoredGroup>(concat!(
                "SELECT id, name, created_at FROM groups WHERE tenant_id = $1 ORDER BY ",
                name_order!("name")
            ))
            .bind(tenant)
            .fetch_all(pool)
            .await
        })?;
        Ok(groups)
    }

    pub async fn group(&self, tenant: TenantId, id: GroupId) -> Result<StoredGroup, DbError> {
        on_backend!(self.backend.writer(), |pool| {
            sqlx::query_as::<_, StoredGroup>(
                "SELECT id, name, created_at FROM groups WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tenant)
            .fetch_optional(pool)
            .await
        })?
        .ok_or(DbError::NotFound)
    }

    pub async fn members_of_groups(&self, tenant: TenantId) -> Result<Vec<GroupMember>, DbError> {
        let members = on_backend!(self.backend.reader(), |pool| {
            sqlx::query_as::<_, GroupMember>(concat!(
                members_select!(),
                " WHERE m.tenant_id = $1 ORDER BY ",
                name_order!("u.username")
            ))
            .bind(tenant)
            .fetch_all(pool)
            .await
        })?;
        Ok(members)
    }

    pub async fn members_of_group(&self, group: GroupId) -> Result<Vec<GroupMember>, DbError> {
        let members = on_backend!(self.backend.writer(), |pool| {
            sqlx::query_as::<_, GroupMember>(concat!(
                members_select!(),
                " WHERE m.group_id = $1 ORDER BY ",
                name_order!("u.username")
            ))
            .bind(group)
            .fetch_all(pool)
            .await
        })?;
        Ok(members)
    }

    pub async fn create_group(&self, tenant: TenantId, name: &str) -> Result<StoredGroup, DbError> {
        let group = on_backend!(self.backend.writer(), |pool| {
            sqlx::query_as::<_, StoredGroup>(
                "INSERT INTO groups (id, tenant_id, name) VALUES ($1, $2, $3) \
             RETURNING id, name, created_at",
            )
            .bind(GroupId::new())
            .bind(tenant)
            .bind(name)
            .fetch_one(pool)
            .await
        })?;
        Ok(group)
    }

    pub async fn delete_group(
        &self,
        tenant: TenantId,
        id: GroupId,
    ) -> Result<Vec<UserId>, DbError> {
        let mut tx = self.begin().await?;
        let members_and_device_owners =
            on_backend!(tx.conn(), |conn| sqlx::query_scalar::<_, UserId>(
                "SELECT user_id FROM group_members WHERE group_id = $1 \
                 UNION SELECT owner_id FROM device_viewer_groups WHERE group_id = $1",
            )
            .bind(id)
            .fetch_all(conn)
            .await)?;
        let deleted = on_backend!(tx.conn(), |conn| sqlx::query(
            "DELETE FROM groups WHERE id = $1 AND tenant_id = $2"
        )
        .bind(id)
        .bind(tenant)
        .execute(conn)
        .await
        .map(|done| done.rows_affected()))?;
        if deleted == 0 {
            return Err(DbError::NotFound);
        }
        tx.commit().await?;
        Ok(members_and_device_owners)
    }

    pub async fn add_group_member(
        &self,
        tenant: TenantId,
        group: GroupId,
        user: UserId,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "INSERT INTO group_members (tenant_id, group_id, user_id) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING"
        )
        .bind(tenant)
        .bind(group)
        .bind(user)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }

    pub async fn remove_group_member(
        &self,
        tenant: TenantId,
        group: GroupId,
        user: UserId,
    ) -> Result<(), DbError> {
        on_backend!(self.backend.writer(), |pool| sqlx::query(
            "DELETE FROM group_members WHERE tenant_id = $1 AND group_id = $2 AND user_id = $3"
        )
        .bind(tenant)
        .bind(group)
        .bind(user)
        .execute(pool)
        .await
        .map(drop))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::*;

    #[db::test]
    async fn a_deleted_user_leaves_their_groups(db: Db) {
        let tenant = TenantId::DEFAULT;
        let user = db
            .create_user(tenant, "doomed", "hash")
            .await
            .expect("user");
        let group = db.create_group(tenant, "Family").await.expect("group");
        db.add_group_member(tenant, group.id, user.id)
            .await
            .expect("member");

        let earlier = OffsetDateTime::now_utc() - Duration::seconds(1);
        db.mark_for_deletion(user.id, earlier).await.expect("mark");
        assert!(db.delete_due_user(user.id).await.expect("delete"));

        assert!(
            db.members_of_group(group.id)
                .await
                .expect("members")
                .is_empty()
        );
        assert_eq!(db.groups(tenant).await.expect("groups"), vec![group]);
    }

    #[db::test]
    async fn a_member_must_belong_to_the_groups_tenant(db: Db) {
        let other = crate::testing::add_tenant(&db, "Other")
            .await
            .expect("tenant");
        let outsider = db.create_user(other, "bob", "hash").await.expect("user");
        let group = db
            .create_group(TenantId::DEFAULT, "Family")
            .await
            .expect("group");

        let refused = db.add_group_member(other, group.id, outsider.id).await;
        assert!(matches!(refused, Err(DbError::NotFound)));
        let refused = db
            .add_group_member(TenantId::DEFAULT, group.id, outsider.id)
            .await;
        assert!(matches!(refused, Err(DbError::NotFound)));
    }
}
