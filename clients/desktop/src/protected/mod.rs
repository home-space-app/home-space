pub mod convert;
pub mod files;
pub mod security_key;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use api_client::{ApiError, Client};
use client_core::protected::{
    self as core, ProtectedError, UnlockedFolders, open_listing, open_name, open_path, seal_name,
    shown_mime,
};
use protocol::{Event, Node, NodeId, NodeKind, ProtectedFolder, ProtectionState};
use vault_core::{FolderKeys, Recipient};

pub const LOCK_CHECK: Duration = Duration::from_secs(15);
pub const KEY_CHECK: Duration = Duration::from_secs(2);
pub const LOCKED_MEANWHILE: &str = "The folder locked meanwhile; unlock it again.";

pub type Keys = Arc<FolderKeys>;

#[derive(Debug, Clone, Default)]
pub struct Listed {
    pub folders: Vec<ProtectedFolder>,
    pub ancestors: HashMap<NodeId, Vec<NodeId>>,
}

pub async fn fetch(client: Client) -> Result<Listed, ApiError> {
    if !client.supports(protocol::features::PROTECTED_FOLDERS) {
        return Ok(Listed::default());
    }
    let folders = client.protected_folders().await?;
    let mut ancestors = HashMap::new();
    for folder in &folders {
        let path = client.ancestors(folder.node_id).await?;
        ancestors.insert(
            folder.node_id,
            path.into_iter().map(|node| node.id).collect(),
        );
    }
    Ok(Listed { folders, ancestors })
}

#[derive(Debug)]
pub struct Protected {
    listed: Listed,
    unlocked: UnlockedFolders,
    unlocked_with: HashMap<NodeId, String>,
    plain_copies: HashSet<NodeId>,
    started: Instant,
}

impl Default for Protected {
    fn default() -> Self {
        Self {
            listed: Listed::default(),
            unlocked: UnlockedFolders::default(),
            unlocked_with: HashMap::new(),
            plain_copies: HashSet::new(),
            started: Instant::now(),
        }
    }
}

impl Protected {
    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn loaded(&mut self, listed: Listed) -> Vec<NodeId> {
        let gone: Vec<NodeId> = self
            .unlocked
            .folders()
            .filter(|id| !listed.folders.iter().any(|folder| folder.node_id == *id))
            .collect();
        for id in &gone {
            self.unlocked.lock(*id);
        }
        self.listed = listed;
        gone
    }

    pub fn get(&self, id: NodeId) -> Option<&ProtectedFolder> {
        self.listed
            .folders
            .iter()
            .find(|folder| folder.node_id == id)
    }

    pub fn enclosing(&self, path: &[Node]) -> Option<&ProtectedFolder> {
        core::enclosing(&self.listed.folders, path.iter().map(|node| node.id))
    }

    pub fn is_or_holds(&self, id: NodeId) -> bool {
        self.get(id).is_some()
            || self
                .listed
                .ancestors
                .values()
                .any(|ancestors| ancestors.contains(&id))
    }

    pub fn ids(&self) -> Vec<NodeId> {
        self.listed
            .folders
            .iter()
            .map(|folder| folder.node_id)
            .collect()
    }

    pub fn is_unlocked(&self, id: NodeId) -> bool {
        self.unlocked.is_unlocked(id, self.now())
    }

    pub fn any_unlocked(&self) -> bool {
        self.unlocked.folders().next().is_some()
    }

    pub fn unlocked_count(&self) -> usize {
        self.unlocked.folders().count()
    }

    pub fn lock_of(&self, id: NodeId) -> Option<bool> {
        self.get(id).map(|_| self.is_unlocked(id))
    }

    pub fn inside(&mut self, root: NodeId) -> Option<Inside> {
        let state = self.get(root)?.state;
        let now = self.now();
        let keys = self.unlocked.shared_keys(root, now)?;
        Some(Inside { root, state, keys })
    }

    pub fn unlock(&mut self, folder: &ProtectedFolder, keys: Keys) -> Result<(), ProtectedError> {
        self.plain_copies.remove(&folder.node_id);
        let now = self.now();
        self.unlocked
            .unlock(folder.node_id, keys, &folder.recipient, now)
    }

    pub fn unlocked_with_key(&mut self, id: NodeId, path: String) {
        self.unlocked_with.insert(id, path);
    }

    pub fn allow_plain_copies(&mut self, id: NodeId) {
        self.plain_copies.insert(id);
    }

    pub fn plain_copies_allowed(&self, id: NodeId) -> bool {
        self.plain_copies.contains(&id) && self.is_unlocked(id)
    }

    pub fn any_unlocked_with_key(&self) -> bool {
        self.unlocked_with.keys().any(|id| self.is_unlocked(*id))
    }

    pub fn lock_unplugged(&mut self, plugged: &[String]) -> Vec<NodeId> {
        let unplugged: Vec<NodeId> = self
            .unlocked_with
            .iter()
            .filter(|(_, path)| !plugged.contains(path))
            .map(|(id, _)| *id)
            .collect();
        unplugged.into_iter().filter(|id| self.lock(*id)).collect()
    }

    pub fn lock(&mut self, id: NodeId) -> bool {
        files::forget_opened(id);
        self.unlocked_with.remove(&id);
        self.plain_copies.remove(&id);
        self.unlocked.lock(id)
    }

    pub fn lock_all(&mut self) -> Vec<NodeId> {
        self.unlocked_with.clear();
        self.plain_copies.clear();
        let locked = self.unlocked.lock_all();
        locked.iter().copied().for_each(files::forget_opened);
        locked
    }

    pub fn lock_idle(&mut self) -> Vec<NodeId> {
        let now = self.now();
        let locked = self.unlocked.lock_idle(now);
        locked.iter().copied().for_each(files::forget_opened);
        for id in &locked {
            self.unlocked_with.remove(id);
            self.plain_copies.remove(id);
        }
        locked
    }

    pub fn remember(&mut self, folder: ProtectedFolder) {
        match self
            .listed
            .folders
            .iter_mut()
            .find(|known| known.node_id == folder.node_id)
        {
            Some(known) => *known = folder,
            None => self.listed.folders.push(folder),
        }
    }

    pub fn forget(&mut self, id: NodeId) {
        self.lock(id);
        self.listed.folders.retain(|folder| folder.node_id != id);
        self.listed.ancestors.remove(&id);
    }
}

#[derive(Clone)]
pub struct Inside {
    pub root: NodeId,
    pub state: ProtectionState,
    keys: Keys,
}

impl std::fmt::Debug for Inside {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inside")
            .field("root", &self.root)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl Inside {
    #[cfg(test)]
    pub fn new(root: NodeId, state: ProtectionState, keys: FolderKeys) -> Self {
        Self {
            root,
            state,
            keys: Arc::new(keys),
        }
    }

    pub fn keys(&self) -> &FolderKeys {
        &self.keys
    }

    pub fn recipient(&self) -> Recipient {
        self.keys.recipient()
    }

    pub fn open_listing(&self, nodes: Vec<Node>) -> Vec<Node> {
        open_listing(&self.keys, nodes, self.state)
    }

    pub fn open_path(&self, path: Vec<Node>) -> Vec<Node> {
        open_path(&self.keys, path, self.root, self.state)
    }

    pub fn open_node(&self, mut node: Node) -> Node {
        if let Some(name) = open_name(&self.keys, &node) {
            if node.kind == NodeKind::File {
                node.mime = shown_mime(&name).to_owned();
            }
            node.name = name;
        }
        node
    }

    pub fn name_of(&self, node: &Node) -> Option<String> {
        open_name(&self.keys, node)
    }

    pub fn open_event(&self, event: &Event) -> Event {
        match event {
            Event::NodeCreated { node } => Event::NodeCreated {
                node: self.open_node(node.clone()),
            },
            Event::NodeUpdated { node } => Event::NodeUpdated {
                node: self.open_node(node.clone()),
            },
            other => other.clone(),
        }
    }

    pub fn seal(
        &self,
        parent: Option<NodeId>,
        kind: NodeKind,
        name: &str,
    ) -> Result<String, String> {
        let parent = parent.ok_or_else(|| NOT_INSIDE.to_owned())?;
        seal_name(&self.keys, parent, kind, name).map_err(|err| err.to_string())
    }
}

const NOT_INSIDE: &str = "Only the folders inside a protected folder hold its names.";

#[derive(Debug, Clone, Default)]
pub enum Protection {
    #[default]
    None,
    Locked(ProtectedFolder),
    Unlocked(ProtectedFolder),
}

impl Protection {
    pub fn folder(&self) -> Option<&ProtectedFolder> {
        match self {
            Self::None => None,
            Self::Locked(folder) | Self::Unlocked(folder) => Some(folder),
        }
    }

    pub fn root(&self) -> Option<NodeId> {
        self.folder().map(|folder| folder.node_id)
    }

    pub fn is_locked(&self) -> bool {
        matches!(self, Self::Locked(_))
    }

    pub fn is_frozen(&self) -> bool {
        self.folder()
            .is_some_and(|folder| folder.state == ProtectionState::Unprotecting)
    }
}

#[cfg(test)]
mod tests;
