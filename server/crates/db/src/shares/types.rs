use crate::{GroupId, Patch, SharePermission, UserId};
use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct ShareLink {
    pub id: Uuid,
    pub owner_id: UserId,
    pub owner_name: String,
    pub token: String,
    pub password_hash: Option<String>,
    pub password_version: i32,
    pub permission: SharePermission,
    pub expires_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub item_count: i64,
}

pub trait SharedAccess {
    fn root(&self) -> SharedRoot;

    fn expires_at(&self) -> Option<OffsetDateTime>;

    fn is_expired(&self, now: OffsetDateTime) -> bool {
        self.expires_at()
            .is_some_and(|expires_at| expires_at <= now)
    }
}

impl SharedAccess for ShareLink {
    fn root(&self) -> SharedRoot {
        SharedRoot {
            id: self.id,
            owner_id: self.owner_id,
        }
    }

    fn expires_at(&self) -> Option<OffsetDateTime> {
        self.expires_at
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedRoot {
    pub id: Uuid,
    pub owner_id: UserId,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct ReceivedShare {
    pub id: Uuid,
    pub owner_id: UserId,
    pub owner_name: String,
    pub expires_at: Option<OffsetDateTime>,
    pub shared_at: OffsetDateTime,
}

impl SharedAccess for ReceivedShare {
    fn root(&self) -> SharedRoot {
        SharedRoot {
            id: self.id,
            owner_id: self.owner_id,
        }
    }

    fn expires_at(&self) -> Option<OffsetDateTime> {
        self.expires_at
    }
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct OwnedShare {
    pub id: Uuid,
    pub token: Option<String>,
    pub has_password: bool,
    pub permission: SharePermission,
    pub expires_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

impl From<ShareLink> for OwnedShare {
    fn from(link: ShareLink) -> Self {
        Self {
            id: link.id,
            has_password: link.password_hash.is_some(),
            token: Some(link.token),
            permission: link.permission,
            expires_at: link.expires_at,
            created_at: link.created_at,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct ShareRecipient {
    pub share_id: Uuid,
    pub user_id: UserId,
    pub username: String,
    pub permission: SharePermission,
    pub created_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct ShareGroup {
    pub share_id: Uuid,
    pub group_id: GroupId,
    pub name: String,
    pub permission: SharePermission,
    pub created_at: OffsetDateTime,
}

#[derive(Clone, Copy, Debug)]
pub struct NewUserShare<'a> {
    pub id: Uuid,
    pub expires_at: Option<OffsetDateTime>,
    pub recipients: &'a [UserId],
    pub groups: &'a [GroupId],
}

#[derive(Clone, Copy, Debug)]
pub struct NewShareLink<'a> {
    pub id: Uuid,
    pub token: &'a str,
    pub password_hash: Option<&'a str>,
    pub permission: SharePermission,
    pub expires_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ShareUpdate<'a> {
    pub password_hash: Patch<&'a str>,
    pub expires_at: Patch<OffsetDateTime>,
    pub recipients: Option<&'a [UserId]>,
    pub groups: Option<&'a [GroupId]>,
}
