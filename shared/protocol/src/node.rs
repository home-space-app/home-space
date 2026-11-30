use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{NodeId, Patch};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "server",
    derive(sqlx::Type),
    sqlx(type_name = "text", rename_all = "lowercase")
)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Folder,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub parent_id: Option<NodeId>,
    pub kind: NodeKind,
    pub name: String,
    pub size: i64,
    pub sha256: Option<String>,
    pub mime: String,
    pub version: i32,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_on: Option<Uuid>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeProperties {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_device: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileVersion {
    pub version: i32,
    pub size: i64,
    pub sha256: String,
    pub mime: String,
    #[serde(with = "time::serde::rfc3339")]
    pub modified_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub archived_at: OffsetDateTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_on: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnConflict {
    #[default]
    Abort,
    Override,
    Skip,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub source: Node,
    pub path: String,
    pub existing: Option<Node>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveRequest {
    pub ids: Vec<NodeId>,
    pub parent_id: Option<NodeId>,
    #[serde(default)]
    pub on_conflict: OnConflict,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveResponse {
    pub moved: Vec<Node>,
    pub skipped: Vec<NodeId>,
    pub conflicts: Vec<Conflict>,
    pub target: Option<Node>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<NodeId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateFolderRequest {
    pub parent_id: Option<NodeId>,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<NodeId>,
    pub name: String,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub modified_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentQuery {
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub modified_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Patch::is_keep")]
    pub parent_id: Patch<NodeId>,
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    #[test]
    fn on_conflict_uses_snake_case_and_defaults_to_abort() {
        assert_eq!(
            serde_json::to_string(&OnConflict::Override).expect("json"),
            r#""override""#
        );
        assert_eq!(OnConflict::default(), OnConflict::Abort);
    }

    #[test]
    fn move_request_defaults_to_abort_and_takes_a_null_parent() {
        let id = Uuid::nil();
        let request: MoveRequest =
            serde_json::from_str(&format!(r#"{{"ids":["{id}"],"parent_id":null}}"#))
                .expect("request");
        assert_eq!(request.on_conflict, OnConflict::Abort);
        assert_eq!(request.parent_id, None);
    }

    #[test]
    fn update_distinguishes_absent_null_and_value() {
        let absent: UpdateRequest = serde_json::from_str(r#"{"name":"a"}"#).expect("absent");
        let null: UpdateRequest = serde_json::from_str(r#"{"parent_id":null}"#).expect("null");
        let id = Uuid::nil();
        let value: UpdateRequest =
            serde_json::from_str(&format!(r#"{{"parent_id":"{id}"}}"#)).expect("value");
        assert_eq!(absent.parent_id, Patch::Keep);
        assert_eq!(null.parent_id, Patch::Clear);
        assert_eq!(value.parent_id, Patch::Set(NodeId(id)));
    }

    #[test]
    fn update_serialization_round_trips_move_to_root() {
        let request = UpdateRequest {
            name: None,
            parent_id: Patch::Clear,
        };
        let json = serde_json::to_string(&request).expect("json");
        assert_eq!(json, r#"{"parent_id":null}"#);
        assert_eq!(
            serde_json::from_str::<UpdateRequest>(&json).expect("back"),
            request
        );
    }

    #[test]
    fn node_json_uses_rfc3339_and_lowercase_kind() {
        let node = Node {
            id: NodeId(Uuid::nil()),
            parent_id: None,
            kind: NodeKind::File,
            name: "a.txt".to_owned(),
            size: 1,
            sha256: Some("0aff".to_owned()),
            mime: "text/plain".to_owned(),
            version: 1,
            created_at: OffsetDateTime::UNIX_EPOCH,
            updated_at: OffsetDateTime::UNIX_EPOCH,
            edited_on: None,
        };
        let json = serde_json::to_value(&node).expect("json");
        assert_eq!(json["kind"], "file");
        assert_eq!(json["created_at"], "1970-01-01T00:00:00Z");
        assert_eq!(serde_json::from_value::<Node>(json).expect("back"), node);
    }
}
