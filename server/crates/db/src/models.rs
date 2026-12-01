use protocol::encoding::to_hex;
use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{NodeId, NodeKind, TenantId, UserId};

#[derive(Clone, Debug, FromRow)]
pub struct User {
    pub id: UserId,
    pub tenant_id: TenantId,
    pub username: String,
    pub password_hash: Option<String>,
    pub external: bool,
    pub created_at: OffsetDateTime,
    pub is_admin: bool,
    pub disabled_at: Option<OffsetDateTime>,
    pub quota_bytes: Option<i64>,
    pub delete_at: Option<OffsetDateTime>,
}

impl User {
    pub fn may_sign_in(&self) -> bool {
        self.disabled_at.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordSet {
    Replaced,
    MadeLocal,
}

#[derive(Clone, Debug, FromRow)]
pub struct RefreshToken {
    pub id: Uuid,
    pub user_id: UserId,
    pub family_id: Uuid,
    pub token_hash: Vec<u8>,
    pub expires_at: OffsetDateTime,
    pub revoked_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, PartialEq, FromRow)]
pub struct Node {
    pub id: NodeId,
    pub owner_id: UserId,
    pub parent_id: Option<NodeId>,
    pub kind: NodeKind,
    pub name: String,
    pub size: i64,
    pub sha256: Option<Vec<u8>>,
    pub mime: String,
    pub version: i32,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub edited_on: Option<Uuid>,
    pub blob_id: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, FromRow)]
pub struct FileVersion {
    pub id: Uuid,
    pub node_id: NodeId,
    pub owner_id: UserId,
    pub version: i32,
    pub size: i64,
    pub sha256: Vec<u8>,
    pub mime: String,
    pub modified_at: OffsetDateTime,
    pub archived_at: OffsetDateTime,
    pub edited_on: Option<Uuid>,
    pub blob_id: Uuid,
}

impl From<FileVersion> for protocol::FileVersion {
    fn from(version: FileVersion) -> Self {
        Self {
            version: version.version,
            size: version.size,
            sha256: to_hex(&version.sha256),
            mime: version.mime,
            modified_at: version.modified_at,
            archived_at: version.archived_at,
            edited_on: version.edited_on,
        }
    }
}

impl From<Node> for protocol::Node {
    fn from(node: Node) -> Self {
        Self {
            id: node.id,
            parent_id: node.parent_id,
            kind: node.kind,
            name: node.name,
            size: node.size,
            sha256: node.sha256.as_deref().map(to_hex),
            mime: node.mime,
            version: node.version,
            created_at: node.created_at,
            updated_at: node.updated_at,
            edited_on: node.edited_on,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(sha256: Option<Vec<u8>>) -> Node {
        let now = OffsetDateTime::UNIX_EPOCH;
        Node {
            id: NodeId::new(),
            owner_id: UserId::new(),
            parent_id: None,
            kind: NodeKind::File,
            name: "a.txt".to_owned(),
            size: 1,
            sha256,
            mime: "text/plain".to_owned(),
            version: 1,
            created_at: now,
            updated_at: now,
            edited_on: None,
            blob_id: None,
        }
    }

    #[test]
    fn sha256_serializes_as_lowercase_hex() {
        let wire = protocol::Node::from(node(Some(vec![0x0a, 0xff])));
        assert_eq!(wire.sha256.as_deref(), Some("0aff"));
    }

    #[test]
    fn missing_sha256_stays_none() {
        assert_eq!(protocol::Node::from(node(None)).sha256, None);
    }
}
