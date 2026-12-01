//! Primary and secondary instances (docs/todo/replication.md). The database side, capturing and
//! applying rows, is in `db::replication`; this crate moves them between instances.

mod blobs;
mod client;
mod follower;
mod recover;
mod role;
mod sentinel;
mod serve;
mod settings;
mod token;
mod transitions;
pub mod wire;

#[cfg(test)]
mod tests;

pub use client::{LogReply, PeerClient};
pub use follower::Follower;
pub use recover::{RecoveryReport, recover_files};
pub use role::ClusterRole;
pub use sentinel::{Sentinel, Verdict, judge};
pub use serve::{ClusterServer, routes};
pub use settings::{
    Fixed, Settings, SettingsFuture, SharedConfig, SharedSettings, TenantChecks, TenantSecrets,
    Unchecked, differences,
};
pub use token::{new_token, token_hash};
pub use transitions::{Rejoined, rejoin, switchover};

use time::OffsetDateTime;
use uuid::Uuid;

use db::{Db, DbError};
use files::FilesError;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long a primary keeps log entries a secondary has not applied yet. A secondary further
/// behind loads a new snapshot.
pub const LOG_RETENTION: time::Duration = time::Duration::days(7);

#[derive(Debug, thiserror::Error)]
pub enum ClusterError {
    #[error("the other instance cannot be reached: {0}")]
    Http(#[from] reqwest::Error),
    #[error("the other instance does not know this one's token")]
    Unauthorized,
    #[error("the other instance refused ({status}): {detail}")]
    Refused { status: u16, detail: String },
    #[error("the primary at {url} is at epoch {epoch}, but epoch {known} began since")]
    OlderEpoch { url: String, epoch: i64, known: i64 },
    #[error("{0}")]
    Invalid(String),
    #[error("the primary does not have blob {0}")]
    BlobMissing(Uuid),
    #[error("blob {0} arrived with other content than its row says")]
    BlobMismatch(Uuid),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("storage error: {0}")]
    Files(#[from] FilesError),
    #[error("storage error: {0}")]
    Io(#[from] std::io::Error),
}

/// Drops the log entries every secondary has applied, and those older than `LOG_RETENTION`.
pub async fn prune_log(db: &Db) -> Result<u64, DbError> {
    let applied_by_all = db
        .members()
        .await?
        .iter()
        .filter_map(|member| member.applied_seq)
        .min();
    db.prune_log(applied_by_all, OffsetDateTime::now_utc() - LOG_RETENTION)
        .await
}
