//! What a primary and its secondaries send each other under `/internal/cluster`.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use db::replication::LogEntry;

pub const PREFIX: &str = "/internal/cluster";
pub const HELLO: &str = "/internal/cluster/hello";
pub const LOG: &str = "/internal/cluster/log";
pub const SNAPSHOT: &str = "/internal/cluster/snapshot";
pub const BLOBS: &str = "/internal/cluster/blobs";

/// Both instances must run the same version: the schema has to match for rows to apply.
pub const VERSION_HEADER: &str = "x-homespace-version";

/// How long a log request waits for new entries before it answers with none.
pub const MAX_WAIT_SECS: u64 = 30;

/// The primary's answer to a secondary that signs in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub version: String,
    pub name: String,
    pub instance_id: Uuid,
    pub epoch: i64,
    pub head: i64,
    /// The name the primary registered the secondary under.
    pub peer: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogBatch {
    pub entries: Vec<LogEntry>,
    /// The primary's newest seq when it answered.
    pub head: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LogQuery {
    pub after: i64,
    #[serde(default)]
    pub wait: u64,
    pub pending_blobs: Option<i64>,
}

/// One line of a snapshot: the position first, then every row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotLine {
    Start {
        seq: i64,
        epoch: i64,
    },
    Row {
        table: String,
        row: serde_json::Value,
    },
}
