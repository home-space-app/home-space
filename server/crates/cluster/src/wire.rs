//! What the instances of a cluster send each other under `/internal/cluster`.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use db::replication::LogEntry;

use crate::settings::SharedConfig;

pub const PREFIX: &str = "/internal/cluster";
pub const HELLO: &str = "/internal/cluster/hello";
pub const LOG: &str = "/internal/cluster/log";
pub const SNAPSHOT: &str = "/internal/cluster/snapshot";
pub const BLOBS: &str = "/internal/cluster/blobs";
pub const STATUS: &str = "/internal/cluster/status";
pub const HANDOVER: &str = "/internal/cluster/handover";
pub const RESUME: &str = "/internal/cluster/resume";
pub const RECOVERED: &str = "/internal/cluster/recovered";

/// Both instances must run the same version: the schema has to match for rows to apply.
pub const VERSION_HEADER: &str = "x-homespace-version";
/// The epoch the asking instance knows of. A primary that hears of a newer one fences itself.
pub const EPOCH_HEADER: &str = "x-homespace-epoch";

/// How long a log request waits for new entries before it answers with none.
pub const MAX_WAIT_SECS: u64 = 30;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HelloQuery {
    /// Where the other instances reach the secondary that signs in.
    pub url: Option<String>,
}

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
    /// The secondary's row in `cluster_members`.
    pub member_id: Uuid,
    /// The configuration the secondary must share, as fingerprints.
    #[serde(default)]
    pub config: SharedConfig,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogBatch {
    pub entries: Vec<LogEntry>,
    /// The primary's newest seq when it answered.
    pub head: i64,
    /// The primary's epoch: a secondary refuses a primary older than what it has seen.
    pub epoch: i64,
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

/// What any instance says about itself to the others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub member_id: Option<Uuid>,
    pub name: String,
    pub role: String,
    pub fenced: bool,
    pub epoch: i64,
    /// A primary's last seq, or how far a secondary applied (`None` before its snapshot).
    pub head: Option<i64>,
    pub url: Option<String>,
    pub primary_url: Option<String>,
    pub epochs: Vec<EpochStart>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpochStart {
    pub epoch: i64,
    pub first_seq: i64,
}

impl Status {
    pub fn is_primary(&self) -> bool {
        self.role == "primary"
    }

    /// Where the history went on without an instance that last knew `epoch`: the first seq of
    /// the next epoch.
    pub fn first_seq_after(&self, epoch: i64) -> Option<i64> {
        self.epochs
            .iter()
            .filter(|start| start.epoch > epoch)
            .map(|start| start.first_seq)
            .min()
    }
}

/// A primary's answer to a secondary that takes over: it is fenced, and this is its last seq.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handover {
    pub head: i64,
    pub epoch: i64,
}

/// A file an old primary wrote that the new one never got, for the owner's Lost & Found.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecoveredQuery {
    pub owner: Uuid,
    /// Folders under Lost & Found and the file name, separated by `/`.
    pub path: String,
    /// Unix seconds.
    pub modified_at: Option<i64>,
}
