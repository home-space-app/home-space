use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    GroupId, GroupRef, Node, NodeId, NodeKind, Patch, UserId, UserRef,
    redact::{Redacted, redacted},
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateShare {
    pub node_ids: Vec<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub expires_at: Option<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipients: Vec<UserId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<GroupId>,
}

impl fmt::Debug for CreateShare {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateShare")
            .field("node_ids", &self.node_ids)
            .field("password", &redacted(self.password.as_ref()))
            .field("expires_at", &self.expires_at)
            .field("recipients", &self.recipients)
            .field("groups", &self.groups)
            .finish()
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateShare {
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub password: Patch<String>,
    #[serde(
        default,
        skip_serializing_if = "Patch::is_keep",
        with = "crate::patch::rfc3339"
    )]
    pub expires_at: Patch<OffsetDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipients: Option<Vec<UserId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<GroupId>>,
}

impl fmt::Debug for UpdateShare {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let password = match self.password {
            Patch::Keep => Patch::Keep,
            Patch::Clear => Patch::Clear,
            Patch::Set(_) => Patch::Set(Redacted),
        };
        f.debug_struct("UpdateShare")
            .field("password", &password)
            .field("expires_at", &self.expires_at)
            .field("recipients", &self.recipients)
            .field("groups", &self.groups)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharesQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
#[serde(rename_all = "lowercase")]
pub enum SharePermission {
    #[default]
    Read,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareRecipient {
    pub user: UserRef,
    #[serde(default)]
    pub permission: SharePermission,
    #[serde(with = "time::serde::rfc3339")]
    pub added_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareGroup {
    pub group: GroupRef,
    #[serde(default)]
    pub permission: SharePermission,
    #[serde(with = "time::serde::rfc3339")]
    pub added_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    pub items: Vec<Node>,
    pub has_password: bool,
    #[serde(default)]
    pub permission: SharePermission,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipients: Vec<ShareRecipient>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<ShareGroup>,
}

impl Share {
    pub fn is_link(&self) -> bool {
        self.token.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedNode {
    pub id: NodeId,
    pub kind: NodeKind,
    pub name: String,
    pub size: i64,
    pub mime: String,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicShare {
    pub owner: String,
    pub item_count: u32,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
    pub needs_password: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<SharedNode>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivedShare {
    pub id: Uuid,
    pub owner: UserRef,
    pub items: Vec<SharedNode>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339")]
    pub shared_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyShared {
    pub node_ids: Vec<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<NodeId>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnlockShare {
    pub password: String,
}

impl fmt::Debug for UnlockShare {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnlockShare")
            .field("password", &Redacted)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareAccess {
    pub access: String,
    pub expires_in: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFolderQuery {
    pub parent_id: NodeId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareArchiveQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<NodeId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareAccessQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_tells_a_missing_expiry_from_a_removed_one() {
        let missing: UpdateShare = serde_json::from_str("{}").expect("json");
        assert_eq!(missing.expires_at, Patch::Keep);
        let removed: UpdateShare = serde_json::from_str(r#"{"expires_at":null}"#).expect("json");
        assert_eq!(removed.expires_at, Patch::Clear);
    }

    #[test]
    fn an_update_reads_a_new_expiry() {
        let update: UpdateShare =
            serde_json::from_str(r#"{"expires_at":"2026-11-19T14:30:00Z"}"#).expect("json");
        let expected = OffsetDateTime::from_unix_timestamp(1_795_098_600).expect("time");
        assert_eq!(update.expires_at, Patch::Set(expected));
    }

    #[test]
    fn an_update_round_trips() {
        let update = UpdateShare {
            password: Patch::Clear,
            expires_at: Patch::Clear,
            recipients: None,
            groups: None,
        };
        let json = serde_json::to_string(&update).expect("json");
        assert_eq!(json, r#"{"password":null,"expires_at":null}"#);
        assert_eq!(
            serde_json::from_str::<UpdateShare>(&json).expect("back"),
            update
        );
    }
}
