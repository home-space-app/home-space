use std::time::Duration;

use tokio::sync::watch;

use db::{
    Db, DbError,
    replication::{ClusterState, Role},
};

/// How soon a role set with `homespace-ctl cluster` takes effect on a running server.
const REFRESH: Duration = Duration::from_secs(2);

/// What the request guard and the background jobs need of this instance's place in a cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub role: Role,
    pub fenced: bool,
}

impl Place {
    fn of(state: Option<ClusterState>) -> Option<Self> {
        state.map(|state| Self {
            role: state.role,
            fenced: state.fenced,
        })
    }
}

/// This instance's role, as the request guard and the background jobs see it. `None` means
/// standalone.
#[derive(Clone, Debug)]
pub struct ClusterRole {
    current: watch::Receiver<Option<Place>>,
}

impl ClusterRole {
    /// Reads the role and keeps it up to date from the database.
    pub async fn watch(db: Db) -> Result<Self, DbError> {
        let place = Place::of(db.cluster_state().await?);
        let (sender, current) = watch::channel(place);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(REFRESH).await;
                match db.cluster_state().await {
                    Ok(state) => {
                        let place = Place::of(state);
                        sender.send_if_modified(|current| {
                            let changed = *current != place;
                            if changed {
                                tracing::info!(?place, "cluster role changed");
                                *current = place;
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
        let place = role.map(|role| Place {
            role,
            fenced: false,
        });
        let (sender, current) = watch::channel(place);
        drop(sender);
        Self { current }
    }

    pub fn current(&self) -> Option<Role> {
        self.current.borrow().map(|place| place.role)
    }

    /// Whether this instance takes writes and runs the background jobs: a standalone server
    /// or a primary that is not fenced.
    pub fn writes(&self) -> bool {
        self.current
            .borrow()
            .is_none_or(|place| place.role == Role::Primary && !place.fenced)
    }

    /// Resolves once this instance stops taking writes; never while it keeps taking them.
    pub async fn stopped_writing(&self) {
        let mut role = self.clone();
        while role.writes() {
            if !role.changed().await {
                std::future::pending::<()>().await;
            }
        }
    }

    /// Waits until the role changes; `false` once it never will.
    pub async fn changed(&mut self) -> bool {
        self.current.changed().await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(place: Option<Place>) -> ClusterRole {
        let (_sender, current) = watch::channel(place);
        ClusterRole { current }
    }

    #[test]
    fn only_a_standalone_server_or_an_unfenced_primary_writes() {
        let place = |role, fenced| Some(Place { role, fenced });
        assert!(role(None).writes());
        assert!(role(place(Role::Primary, false)).writes());
        assert!(!role(place(Role::Primary, true)).writes());
        assert!(!role(place(Role::Secondary, false)).writes());
    }

    #[tokio::test]
    async fn stopped_writing_resolves_when_the_primary_is_fenced() {
        let primary = Place {
            role: Role::Primary,
            fenced: false,
        };
        let (sender, current) = watch::channel(Some(primary));
        let role = ClusterRole { current };
        let waiting = tokio::spawn({
            let role = role.clone();
            async move { role.stopped_writing().await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiting.is_finished());
        sender
            .send(Some(Place {
                fenced: true,
                ..primary
            }))
            .expect("send");
        tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .expect("resolved")
            .expect("joined");
        role.stopped_writing().await;
    }
}
