use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use time::OffsetDateTime;
use uuid::Uuid;

use protocol::{Node, NodeId, NodeKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteNode {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub kind: NodeKind,
    pub name: String,
    pub size: i64,
    pub sha256: Option<String>,
    pub updated_at: OffsetDateTime,
}

impl From<Node> for RemoteNode {
    fn from(node: Node) -> Self {
        Self {
            id: node.id,
            parent: node.parent_id,
            kind: node.kind,
            name: node.name,
            size: node.size,
            sha256: node.sha256,
            updated_at: node.updated_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    pub remote: Option<NodeId>,
    pub local: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEntry {
    pub kind: NodeKind,
    pub size: u64,
    pub mtime: i64,
    pub sha256: Option<String>,
    pub unhashed: bool,
}

impl LocalEntry {
    pub fn folder() -> Self {
        Self {
            kind: NodeKind::Folder,
            size: 0,
            mtime: 0,
            sha256: None,
            unhashed: false,
        }
    }

    pub fn is_unreadable(&self) -> bool {
        self.kind == NodeKind::File && self.sha256.is_none() && !self.unhashed
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    pub node: NodeId,
    pub path: PathBuf,
    pub kind: NodeKind,
    pub sha256: Option<String>,
    pub size: u64,
    pub mtime: i64,
}

impl Base {
    pub fn is_edited(&self) -> bool {
        self.kind == NodeKind::File
            && std::fs::metadata(&self.path).is_ok_and(|meta| {
                meta.len() != self.size || meta.modified().map(nanos).unwrap_or(0) != self.mtime
            })
    }

    pub fn new(node: NodeId, path: PathBuf, local: &LocalEntry) -> Self {
        Self {
            node,
            path,
            kind: local.kind,
            sha256: local.sha256.clone(),
            size: local.size,
            mtime: local.mtime,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedUpload {
    pub path: PathBuf,
    pub id: Uuid,
    pub node: Option<NodeId>,
    pub parent: Option<NodeId>,
    pub name: String,
    pub size: u64,
    pub mtime: i64,
    pub sha256: String,
}

impl SavedUpload {
    pub fn is_same(&self, other: &Self) -> bool {
        *self
            == Self {
                id: self.id,
                ..other.clone()
            }
    }
}

pub fn nanos(time: SystemTime) -> i64 {
    let nanos = OffsetDateTime::from(time).unix_timestamp_nanos();
    i64::try_from(nanos).unwrap_or(if nanos < 0 { i64::MIN } else { i64::MAX })
}

pub fn datetime(nanos: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(nanos))
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

pub fn rebased(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    path.strip_prefix(from).ok().map(|rest| {
        if rest.as_os_str().is_empty() {
            to.to_path_buf()
        } else {
            to.join(rest)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebased_moves_paths_under_the_old_prefix_only() {
        let (from, to) = (Path::new("/a/b"), Path::new("/c"));
        assert_eq!(
            rebased(Path::new("/a/b"), from, to),
            Some(PathBuf::from("/c"))
        );
        assert_eq!(
            rebased(Path::new("/a/b/x/y.txt"), from, to),
            Some(PathBuf::from("/c/x/y.txt"))
        );
        assert_eq!(rebased(Path::new("/a/bc"), from, to), None);
    }

    #[test]
    fn nanos_round_trip_through_datetime() {
        let at =
            SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(1_700_000_000_123_456_789);
        assert_eq!(nanos(at), 1_700_000_000_123_456_789);
        assert_eq!(datetime(nanos(at)), OffsetDateTime::from(at));
    }
}
