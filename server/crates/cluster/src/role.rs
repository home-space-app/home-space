use std::time::Duration;

use tokio::sync::watch;

use db::{Db, DbError, replication::Role};

/// How soon a role set with `homespace-ctl cluster` takes effect on a running server.
const REFRESH: Duration = Duration::from_secs(2);

/// This instance's role, as the request guard and the background jobs see it. `None` means
/// standalone.
#[derive(Clone, Debug)]
pub struct ClusterRole {
    current: watch::Receiver<Option<Role>>,
}

impl ClusterRole {
    /// Reads the role and keeps it up to date from the database.
    pub async fn watch(db: Db) -> Result<Self, DbError> {
        let role = db.cluster_state().await?.map(|state| state.role);
        let (sender, current) = watch::channel(role);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(REFRESH).await;
                match db.cluster_state().await {
                    Ok(state) => {
                        let role = state.map(|state| state.role);
                        sender.send_if_modified(|current| {
                            let changed = *current != role;
                            if changed {
                                tracing::info!(?role, "cluster role changed");
                                *current = role;
                            }
                            changed
                        });
                    }
                    Err(err) => tracing::warn!(error = %err, "reading the cluster role failed"),
                }
                if sender.is_closed() {
                    return;
                }
            }
        });
        Ok(Self { current })
    }

    /// A role that never changes, for tests and tools.
    pub fn fixed(role: Option<Role>) -> Self {
        let (sender, current) = watch::channel(role);
        drop(sender);
        Self { current }
    }

    pub fn current(&self) -> Option<Role> {
        *self.current.borrow()
    }

    pub fn is_secondary(&self) -> bool {
        self.current() == Some(Role::Secondary)
    }

    /// Whether this instance takes writes and runs the background jobs: a primary or a
    /// standalone server.
    pub fn writes(&self) -> bool {
        !self.is_secondary()
    }
}
