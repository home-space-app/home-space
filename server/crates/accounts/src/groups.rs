use std::collections::HashMap;

use db::{Db, DbError, GroupId, GroupMember, StoredGroup, TenantId, UserId};
use protocol::{Group, GroupRef, UserRef};

use crate::AccountError;

#[derive(Clone, Debug)]
pub struct GroupService {
    db: Db,
    tenant: TenantId,
}

impl GroupService {
    pub fn new(db: Db, tenant: TenantId) -> Self {
        Self { db, tenant }
    }

    pub async fn groups(&self) -> Result<Vec<Group>, AccountError> {
        let groups = self.db.groups(self.tenant).await?;
        let mut members = members_by_group(self.db.members_of_groups(self.tenant).await?);
        Ok(groups
            .into_iter()
            .map(|group| {
                let members = members.remove(&group.id).unwrap_or_default();
                with_members(group, members)
            })
            .collect())
    }

    pub async fn group_refs(&self) -> Result<Vec<GroupRef>, AccountError> {
        let groups = self.db.groups(self.tenant).await?;
        Ok(groups
            .into_iter()
            .map(|group| GroupRef {
                id: group.id,
                name: group.name,
            })
            .collect())
    }

    pub async fn group(&self, id: GroupId) -> Result<Group, AccountError> {
        let group = self.db.group(self.tenant, id).await?;
        let members = self.db.members_of_group(id).await?;
        Ok(with_members(
            group,
            members.into_iter().map(user_ref).collect(),
        ))
    }

    pub async fn create(&self, name: &str) -> Result<Group, AccountError> {
        let created = self
            .db
            .create_group(self.tenant, name.trim())
            .await
            .map_err(|err| match err {
                DbError::Conflict => AccountError::GroupNameTaken,
                other => other.into(),
            })?;
        Ok(with_members(created, Vec::new()))
    }

    pub async fn delete(&self, id: GroupId) -> Result<(), AccountError> {
        Ok(self.db.delete_group(self.tenant, id).await?)
    }

    pub async fn add_member(&self, id: GroupId, user: UserId) -> Result<Group, AccountError> {
        self.db.add_group_member(self.tenant, id, user).await?;
        self.group(id).await
    }

    pub async fn remove_member(&self, id: GroupId, user: UserId) -> Result<Group, AccountError> {
        self.db.group(self.tenant, id).await?;
        self.db.remove_group_member(self.tenant, id, user).await?;
        self.group(id).await
    }
}

fn members_by_group(members: Vec<GroupMember>) -> HashMap<GroupId, Vec<UserRef>> {
    let mut grouped: HashMap<GroupId, Vec<UserRef>> = HashMap::new();
    for member in members {
        grouped
            .entry(member.group_id)
            .or_default()
            .push(user_ref(member));
    }
    grouped
}

fn user_ref(member: GroupMember) -> UserRef {
    UserRef {
        id: member.user_id,
        username: member.username,
    }
}

fn with_members(group: StoredGroup, members: Vec<UserRef>) -> Group {
    Group {
        id: group.id,
        name: group.name,
        created_at: group.created_at,
        members,
    }
}
