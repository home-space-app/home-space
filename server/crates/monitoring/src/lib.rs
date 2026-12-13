//! Watches the server's own health and tells its administrators: disk health from the host's
//! collector (docs/todo/disk-health.md), and the alerts it raises.

mod alerting;
mod drop_file;
mod error;
mod ingest;
mod notify;
mod overview;
mod stale;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use time::OffsetDateTime;

use db::Db;
use notifications::Hub;

pub use error::MonitorError;
pub use notify::{WebhookConfig, WebhookFormat};

/// Where the server reads disk health reports when nothing else is configured: the compose file
/// written by `homespace-ctl install` mounts the collector's directory here.
pub const DEFAULT_DROP_DIR: &str = "/run/homespace/health";

#[derive(Clone, Debug)]
pub struct MonitorConfig {
    pub drop_dir: PathBuf,
    pub webhook: Option<WebhookConfig>,
}

#[derive(Clone, Debug)]
pub struct Monitor {
    db: Db,
    hub: Hub,
    notifier: notify::Notifier,
    drop_dir: PathBuf,
    started_at: OffsetDateTime,
    last_read_report: Arc<Mutex<Option<SystemTime>>>,
}

impl Monitor {
    pub fn new(db: Db, hub: Hub, config: MonitorConfig) -> Self {
        Self {
            db,
            hub,
            notifier: notify::Notifier::new(config.webhook),
            drop_dir: config.drop_dir,
            started_at: OffsetDateTime::now_utc(),
            last_read_report: Arc::new(Mutex::new(None)),
        }
    }
}

#[cfg(test)]
mod tests;
