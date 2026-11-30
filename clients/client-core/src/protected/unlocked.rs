use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use protocol::NodeId;
use vault_core::{FolderKeys, Recipient};

use super::ProtectedError;

pub const AUTO_LOCK_AFTER: Duration = Duration::from_secs(15 * 60);

#[derive(Debug)]
pub struct UnlockedFolders {
    idle_limit: Duration,
    folders: HashMap<NodeId, Unlocked>,
}

#[derive(Debug)]
struct Unlocked {
    keys: Arc<FolderKeys>,
    recipient: Recipient,
    last_active: Duration,
}

impl Default for UnlockedFolders {
    fn default() -> Self {
        Self::new(AUTO_LOCK_AFTER)
    }
}

impl UnlockedFolders {
    pub fn new(idle_limit: Duration) -> Self {
        Self {
            idle_limit,
            folders: HashMap::new(),
        }
    }

    pub fn unlock(
        &mut self,
        folder: NodeId,
        keys: impl Into<Arc<FolderKeys>>,
        listed_recipient: &str,
        now: Duration,
    ) -> Result<(), ProtectedError> {
        let keys = keys.into();
        let recipient = keys.check_recipient(listed_recipient)?;
        self.folders.insert(
            folder,
            Unlocked {
                keys,
                recipient,
                last_active: now,
            },
        );
        Ok(())
    }

    pub fn is_unlocked(&self, folder: NodeId, now: Duration) -> bool {
        self.folders
            .get(&folder)
            .is_some_and(|unlocked| !self.is_idle(unlocked, now))
    }

    pub fn use_keys(&mut self, folder: NodeId, now: Duration) -> Option<&FolderKeys> {
        if !self.is_unlocked(folder, now) {
            self.folders.remove(&folder);
            return None;
        }
        self.folders.get_mut(&folder).map(|unlocked| {
            unlocked.last_active = now;
            &*unlocked.keys
        })
    }

    pub fn shared_keys(&mut self, folder: NodeId, now: Duration) -> Option<Arc<FolderKeys>> {
        self.use_keys(folder, now)?;
        self.folders
            .get(&folder)
            .map(|unlocked| Arc::clone(&unlocked.keys))
    }

    pub fn recipient(&mut self, folder: NodeId, now: Duration) -> Option<Recipient> {
        self.use_keys(folder, now)?;
        self.folders
            .get(&folder)
            .map(|unlocked| unlocked.recipient.clone())
    }

    pub fn lock(&mut self, folder: NodeId) -> bool {
        self.folders.remove(&folder).is_some()
    }

    pub fn lock_all(&mut self) -> Vec<NodeId> {
        self.folders.drain().map(|(folder, _)| folder).collect()
    }

    pub fn lock_idle(&mut self, now: Duration) -> Vec<NodeId> {
        let idle: Vec<NodeId> = self
            .folders
            .iter()
            .filter(|(_, unlocked)| self.is_idle(unlocked, now))
            .map(|(folder, _)| *folder)
            .collect();
        idle.iter().for_each(|folder| {
            self.folders.remove(folder);
        });
        idle
    }

    pub fn next_lock_in(&self, now: Duration) -> Option<Duration> {
        self.folders
            .values()
            .map(|unlocked| (unlocked.last_active + self.idle_limit).saturating_sub(now))
            .min()
    }

    pub fn folders(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.folders.keys().copied()
    }

    fn is_idle(&self, unlocked: &Unlocked, now: Duration) -> bool {
        now.saturating_sub(unlocked.last_active) >= self.idle_limit
    }
}
