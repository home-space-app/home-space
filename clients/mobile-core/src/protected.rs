//! Protected folders on the phone (`docs/todo/protected-folders.md`): which folders are
//! protected, the keys of the unlocked ones, the sealed names of their listings opened, their
//! files decrypted for the viewers, and protecting or unprotecting a folder, which replaces its
//! content with its encrypted or plain form. The cryptography is `vault-core`'s and the shared
//! rules `client_core::protected`'s.
//!
//! The keys stay in this process's memory only, each folder locking again after
//! [`AUTO_LOCK_AFTER`](client_core::protected::AUTO_LOCK_AFTER) without activity, when the app
//! locks it, or when it signs out.

use std::collections::{HashMap, HashSet};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use client_core::protected::{
    ENCRYPTED_MIME, PasswordProof, ProtectedError, UnlockedFolders, change_folder_password,
    folder_keys, open_listing, open_name, open_with_vault, protect_with_password,
    protect_with_vault, seal_name, shown_mime, unlock_password_folder,
};
use protocol::{
    CreateUpload, FolderLock, Node, NodeId, NodeKind, ProtectFolder, ProtectedFolder,
    ProtectionState, features,
};
use tokio::io::AsyncWriteExt;
use vault_core::{FolderKeys, Recipient, content};
use zeroize::Zeroizing;

use crate::files::storage;
use crate::vault::{Asked, SecurityKeys, VaultOpener, blocking, failed, open};
use crate::{CoreClient, CoreError, off_ui_thread, parse_id};

mod files;

pub use files::PickedUpload;
pub(crate) use files::adding_to;

const CODE: &str = "protected";
const LOCKED: &str = "This folder is locked. Unlock it first.";
const NOT_PROTECTED: &str = "This folder is not protected any more. Reload and try again.";
const NO_KEYS: &str = "You have no encryption key registered yet. Register one in Settings → \
     Account, then protect the folder with it.";
const NO_KEYS_LEFT: &str = "You have no encryption keys any more, so nothing opens this folder.";
const NO_WORK_DIR: &str = "This app keeps no files, so it cannot convert a folder.";
const DECRYPT_FAILED: &str =
    "The file could not be decrypted: it is damaged, or not encrypted for this folder.";
const PROTECTED_INSIDE: &str = "A protected folder cannot hold or be inside another one.";
const WORK_DIR: &str = ".protected-work";

/// What opens a protected folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LockKind {
    /// A password chosen for the folder, or the folder's recovery key.
    Password,
    /// One of the user's encryption keys, or their recovery key.
    SecurityKey,
}

/// Where a protected folder stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ProtectionStage {
    /// Its content is being replaced with the encrypted form; "Finish protecting" goes on.
    Protecting,
    Protected,
    /// Its content is being replaced with the plain form; nothing may change in it meanwhile.
    Unprotecting,
}

/// A protected folder of the user's.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProtectedInfo {
    /// The protected folder itself; what is below it is protected with it.
    pub id: String,
    pub lock: LockKind,
    pub stage: ProtectionStage,
    /// Whether its keys are open on this phone.
    pub unlocked: bool,
}

/// What is being done with one file while a folder is converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ConversionStep {
    Downloading,
    /// Encrypting or decrypting it on this phone.
    Converting,
    Uploading,
}

/// Hears how a folder's conversion goes. Called from the core's threads.
#[uniffi::export(with_foreign)]
pub trait ConversionListener: Send + Sync {
    /// What is left to do, counted before the first file: `files` files of `bytes` in all.
    fn planned(&self, files: u32, bytes: u64);
    /// It works on the file `name` (its plain name), the `index`th of the planned ones from 1.
    fn file(&self, name: String, index: u32, step: ConversionStep);
    /// The bytes downloaded and uploaded so far: each file counts twice, down and then up.
    fn moved(&self, bytes: u64);
    /// Whether the user asked to stop: the work ends before its next file or chunk.
    fn stopped(&self) -> bool;
}

/// [`CoreError::Cancelled`] once `listener` asks to stop.
fn not_stopped(listener: &dyn ConversionListener) -> Result<(), CoreError> {
    if listener.stopped() {
        Err(CoreError::Cancelled)
    } else {
        Ok(())
    }
}

/// A file deleted from a folder before it was protected: still plain in the recycle bin.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BinnedFile {
    /// Its id in the recycle bin, to delete it for good.
    pub id: String,
    /// Where it was, such as `/Documents/Taxes/2025.pdf`.
    pub path: String,
}

/// What a finished conversion leaves.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Converted {
    /// The folder, now protected, after protecting; `None` after unprotecting.
    pub folder: Option<ProtectedInfo>,
    /// After protecting: the folder's files in the recycle bin, still plain there.
    pub binned: Vec<BinnedFile>,
}

/// A folder's protection made on this phone, not sent to the server yet.
#[derive(uniffi::Object)]
pub struct PreparedProtection {
    request: ProtectFolder,
    keys: Arc<FolderKeys>,
    recovery_key: Option<Zeroizing<String>>,
}

impl std::fmt::Debug for PreparedProtection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedProtection")
            .field("node_id", &self.request.node_id)
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl PreparedProtection {
    /// A password folder's recovery key as the user writes it down; shown only once.
    pub fn recovery_key(&self) -> Option<String> {
        self.recovery_key.as_ref().map(|key| key.to_string())
    }
}

/// Why a folder password is not good enough, for the user; `None` when it is.
#[uniffi::export]
pub fn folder_password_problem(password: String, repeat: String) -> Option<String> {
    client_core::accounts::password_problem(&password, &repeat).map(str::to_owned)
}

/// The protected folders this client knows of and the keys of the unlocked ones.
#[derive(Debug)]
pub(crate) struct Protection {
    /// `None` until the server's list is loaded.
    folders: Option<Vec<ProtectedFolder>>,
    unlocked: UnlockedFolders,
    /// Where each folder seen is: in the protected folder it maps to, or outside every one.
    places: HashMap<NodeId, Option<NodeId>>,
    started: Instant,
}

impl Default for Protection {
    fn default() -> Self {
        Self {
            folders: None,
            unlocked: UnlockedFolders::default(),
            places: HashMap::new(),
            started: Instant::now(),
        }
    }
}

impl Protection {
    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    fn folder(&self, id: NodeId) -> Option<&ProtectedFolder> {
        self.folders
            .as_deref()?
            .iter()
            .find(|folder| folder.node_id == id)
    }

    /// The protected folder `folder` is in or is, `Some(None)` when it is in none; `None`
    /// when that is not known yet.
    fn place(&self, folder: NodeId) -> Option<Option<NodeId>> {
        let folders = self.folders.as_deref()?;
        if folders.iter().any(|known| known.node_id == folder) {
            return Some(Some(folder));
        }
        if folders.is_empty() {
            return Some(None);
        }
        self.places.get(&folder).copied()
    }

    fn info(&self, folder: &ProtectedFolder) -> ProtectedInfo {
        ProtectedInfo {
            id: folder.node_id.to_string(),
            lock: match folder.lock {
                FolderLock::Password => LockKind::Password,
                FolderLock::SecurityKey => LockKind::SecurityKey,
            },
            stage: match folder.state {
                ProtectionState::Protecting => ProtectionStage::Protecting,
                ProtectionState::Protected => ProtectionStage::Protected,
                ProtectionState::Unprotecting => ProtectionStage::Unprotecting,
            },
            unlocked: self.unlocked.is_unlocked(folder.node_id, self.now()),
        }
    }

    fn infos(&self) -> Vec<ProtectedInfo> {
        self.folders
            .iter()
            .flatten()
            .map(|folder| self.info(folder))
            .collect()
    }

    /// Takes in the server's list, locking the folders no longer in it.
    fn loaded(&mut self, folders: Vec<ProtectedFolder>) {
        let gone: Vec<NodeId> = self
            .unlocked
            .folders()
            .filter(|id| !folders.iter().any(|folder| folder.node_id == *id))
            .collect();
        for id in gone {
            self.unlocked.lock(id);
        }
        // Folders may have moved, or been protected elsewhere, since they were seen.
        self.places.clear();
        self.folders = Some(folders);
    }

    /// Takes in a protection the server answered with.
    fn remember(&mut self, folder: ProtectedFolder) {
        let folders = self.folders.get_or_insert_with(Vec::new);
        match folders
            .iter_mut()
            .find(|known| known.node_id == folder.node_id)
        {
            Some(known) => *known = folder,
            None => {
                folders.push(folder);
                self.places.clear();
            }
        }
    }

    fn forget(&mut self, id: NodeId) {
        self.unlocked.lock(id);
        if let Some(folders) = self.folders.as_mut() {
            folders.retain(|folder| folder.node_id != id);
        }
        self.places.clear();
    }

    /// What work inside the protected folder `root` needs, counting as activity in it;
    /// `None` when it is locked.
    fn inside(&mut self, root: NodeId) -> Option<Inside> {
        let state = self.folder(root)?.state;
        let now = self.now();
        let keys = self.unlocked.shared_keys(root, now)?;
        Some(Inside { root, state, keys })
    }

    fn keep(&mut self, folder: &ProtectedFolder, keys: Arc<FolderKeys>) -> Result<(), CoreError> {
        let now = self.now();
        self.unlocked
            .unlock(folder.node_id, keys, &folder.recipient, now)
            .map_err(refused)
    }
}

/// The keys of an unlocked protected folder, for work inside it, kept until the work ends.
#[derive(Clone)]
pub(crate) struct Inside {
    root: NodeId,
    state: ProtectionState,
    keys: Arc<FolderKeys>,
}

impl Inside {
    fn recipient(&self) -> Recipient {
        self.keys.recipient()
    }

    /// `node` with its name opened, and a file's type from it; as it is when it does not open.
    pub(crate) fn open_node(&self, mut node: Node) -> Node {
        if let Some(name) = open_name(&self.keys, &node) {
            if node.kind == NodeKind::File {
                node.mime = shown_mime(&name).to_owned();
            }
            node.name = name;
        }
        node
    }

    pub(crate) fn open_listing(&self, nodes: Vec<Node>) -> Vec<Node> {
        open_listing(&self.keys, nodes, self.state)
    }

    pub(crate) fn seal(
        &self,
        parent: NodeId,
        kind: NodeKind,
        name: &str,
    ) -> Result<String, CoreError> {
        seal_name(&self.keys, parent, kind, name).map_err(refused)
    }

    /// A whole file's content, decrypted.
    pub(crate) fn decrypt(&self, sealed: &[u8]) -> Result<Vec<u8>, CoreError> {
        let mut plain = Vec::with_capacity(sealed.len());
        content::decrypt(self.keys.identity(), sealed)
            .and_then(|mut reader| reader.read_to_end(&mut plain).map_err(Into::into))
            .map_err(|_| failed(CODE, DECRYPT_FAILED.to_owned()))?;
        Ok(plain)
    }

    /// A whole file's content, encrypted to the folder.
    pub(crate) fn encrypt(&self, plain: &[u8]) -> Result<Vec<u8>, CoreError> {
        content::encrypt_bytes(&self.recipient(), plain)
            .map_err(|err| failed(CODE, err.to_string()))
    }
}

pub(crate) type Shared = Arc<Mutex<Protection>>;

fn state(protection: &Shared) -> std::sync::MutexGuard<'_, Protection> {
    protection.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Loads the server's protected folders once; none on a server without them.
async fn load(inner: &api_client::Client, protection: &Shared) -> Result<(), CoreError> {
    if state(protection).folders.is_some() {
        return Ok(());
    }
    reload(inner, protection).await
}

async fn reload(inner: &api_client::Client, protection: &Shared) -> Result<(), CoreError> {
    let folders = if inner.supports(features::PROTECTED_FOLDERS) {
        inner.protected_folders().await?
    } else {
        Vec::new()
    };
    state(protection).loaded(folders);
    Ok(())
}

/// Whether the user has any protected folder, so that a node may be inside one.
pub(crate) async fn any(
    inner: &api_client::Client,
    protection: &Shared,
) -> Result<bool, CoreError> {
    load(inner, protection).await?;
    Ok(state(protection)
        .folders
        .as_ref()
        .is_some_and(|folders| !folders.is_empty()))
}

/// The protected folder that `folder` is in or is; `None` for one outside every one.
pub(crate) async fn enclosing(
    inner: &api_client::Client,
    protection: &Shared,
    folder: NodeId,
) -> Result<Option<ProtectedFolder>, CoreError> {
    load(inner, protection).await?;
    let known = state(protection).place(folder);
    let root = match known {
        Some(root) => root,
        None => {
            let path = inner.ancestors(folder).await?;
            let mut state = state(protection);
            let root = path
                .iter()
                .map(|node| node.id)
                .find(|id| state.folder(*id).is_some());
            state.places.insert(folder, root);
            root
        }
    };
    Ok(root.and_then(|root| state(protection).folder(root).cloned()))
}

/// What work on `node` needs when it is inside a protected folder: `Ok(None)` outside one,
/// [`LOCKED`] when that folder is locked.
pub(crate) async fn inside_of(
    inner: &api_client::Client,
    protection: &Shared,
    node: &Node,
) -> Result<Option<Inside>, CoreError> {
    let Some(parent) = node.parent_id else {
        return Ok(None);
    };
    match enclosing(inner, protection, parent).await? {
        None => Ok(None),
        Some(folder) => state(protection)
            .inside(folder.node_id)
            .map(Some)
            .ok_or_else(|| failed(CODE, LOCKED.to_owned())),
    }
}

/// The children of `parent` (Home when `None`) with their names opened when it is inside an
/// unlocked protected folder; as they are otherwise. Learns where its folders are.
pub(crate) async fn opened(
    inner: &api_client::Client,
    protection: &Shared,
    parent: Option<NodeId>,
    nodes: Vec<Node>,
) -> Result<Vec<Node>, CoreError> {
    let root = match parent {
        Some(parent) => enclosing(inner, protection, parent)
            .await?
            .map(|folder| folder.node_id),
        None => {
            load(inner, protection).await?;
            None
        }
    };
    let mut state = state(protection);
    for child in nodes.iter().filter(|node| node.kind == NodeKind::Folder) {
        state.places.insert(child.id, root);
    }
    Ok(match root.and_then(|root| state.inside(root)) {
        Some(inside) => inside.open_listing(nodes),
        None => nodes,
    })
}

/// The name to send for a new `kind` called `name` in `parent`: sealed inside a protected
/// folder, refused when that is locked.
pub(crate) async fn name_for(
    inner: &api_client::Client,
    protection: &Shared,
    parent: Option<NodeId>,
    kind: NodeKind,
    name: String,
) -> Result<String, CoreError> {
    let Some(parent) = parent else {
        return Ok(name);
    };
    match enclosing(inner, protection, parent).await? {
        None => Ok(name),
        Some(folder) => {
            let inside = state(protection)
                .inside(folder.node_id)
                .ok_or_else(|| failed(CODE, LOCKED.to_owned()))?;
            inside.seal(parent, kind, &name)
        }
    }
}

/// A node the server answered with, and the plain name the user gave it, which the server only
/// has sealed inside a protected folder.
pub(crate) struct Named(pub(crate) Node, pub(crate) String);

impl Named {
    /// The node with the user's name, and a file's type from it when the name was sealed.
    pub(crate) fn into_node(self) -> Node {
        let Self(mut node, name) = self;
        if node.name != name {
            if node.kind == NodeKind::File {
                node.mime = shown_mime(&name).to_owned();
            }
            node.name = name;
        }
        node
    }
}

/// Locks every folder and forgets what was learned: the user signed out.
pub(crate) fn sign_out(protection: &Shared) {
    *state(protection) = Protection::default();
}

#[uniffi::export]
impl CoreClient {
    /// The user's protected folders, as the server lists them now; none on a server without
    /// them. Folders no longer protected lock.
    pub async fn protected_folders(&self) -> Result<Vec<ProtectedInfo>, CoreError> {
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            reload(&inner, &protection).await?;
            Ok(state(&protection).infos())
        })
        .await
    }

    /// The protected folder that folder `id` is in or is; `None` when it is in none.
    pub async fn protection_of(&self, id: String) -> Result<Option<ProtectedInfo>, CoreError> {
        let id = parse_id(&id)?;
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let folder = enclosing(&inner, &protection, id).await?;
            Ok(folder.map(|folder| state(&protection).info(&folder)))
        })
        .await
    }

    /// Unlocks the password folder `id` with its password. Deriving the key takes a second.
    pub async fn unlock_with_password(
        &self,
        id: String,
        password: String,
    ) -> Result<(), CoreError> {
        self.unlock_password_folder(id, Zeroizing::new(password), false)
            .await
    }

    /// Unlocks the password folder `id` with its recovery key, as typed.
    pub async fn unlock_with_folder_recovery_key(
        &self,
        id: String,
        recovery_key: String,
    ) -> Result<(), CoreError> {
        self.unlock_password_folder(id, Zeroizing::new(recovery_key), true)
            .await
    }

    /// Unlocks the security-key folder `id`: `opener` opens the user's encryption keys, with
    /// `keys` asked for a key's secret.
    pub async fn unlock_with_keys(
        &self,
        id: String,
        opener: VaultOpener,
        keys: Arc<dyn SecurityKeys>,
    ) -> Result<(), CoreError> {
        let id = parse_id(&id)?;
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let folder = listed(&inner, &protection, id).await?;
            let vault = inner
                .vault()
                .await?
                .ok_or_else(|| failed(CODE, NO_KEYS_LEFT.to_owned()))?;
            let user = inner.me().await?.id;
            let opening = folder.clone();
            let keys = blocking(move || {
                let mut asked = Asked::new(keys);
                let existing = folder_keys(&vault);
                open(&vault, user, &opener, &existing, &mut asked, |vault_key| {
                    open_with_vault(&vault, vault_key, &opening)
                })
                .map_err(|error| asked.error(error))
            })
            .await?;
            state(&protection).keep(&folder, Arc::new(keys))
        })
        .await
    }

    /// Unlocks every security-key folder with one opening of the user's encryption keys, such
    /// as to unprotect them all: `opener` opens the keys, with `keys` asked for a key's secret
    /// once. How many folders it unlocked.
    pub async fn unlock_all_with_keys(
        &self,
        opener: VaultOpener,
        keys: Arc<dyn SecurityKeys>,
    ) -> Result<u32, CoreError> {
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            reload(&inner, &protection).await?;
            let folders: Vec<ProtectedFolder> = state(&protection)
                .folders
                .iter()
                .flatten()
                .filter(|folder| folder.lock == FolderLock::SecurityKey)
                .cloned()
                .collect();
            if folders.is_empty() {
                return Ok(0);
            }
            let vault = inner
                .vault()
                .await?
                .ok_or_else(|| failed(CODE, NO_KEYS_LEFT.to_owned()))?;
            let user = inner.me().await?.id;
            let opening = folders.clone();
            let opened = blocking(move || {
                let mut asked = Asked::new(keys);
                let existing = folder_keys(&vault);
                open(&vault, user, &opener, &existing, &mut asked, |vault_key| {
                    opening
                        .iter()
                        .map(|folder| open_with_vault(&vault, vault_key, folder))
                        .collect::<Result<Vec<_>, _>>()
                })
                .map_err(|error| asked.error(error))
            })
            .await?;
            let mut state = state(&protection);
            for (folder, keys) in folders.iter().zip(opened) {
                state.keep(folder, Arc::new(keys))?;
            }
            Ok(u32::try_from(folders.len()).unwrap_or(u32::MAX))
        })
        .await
    }

    /// Locks folder `id`, wiping its keys and its decrypted copies; whether it was unlocked.
    pub fn lock_folder(&self, id: String) -> Result<bool, CoreError> {
        let id = parse_id(&id)?;
        let locked = state(&self.protection).unlocked.lock(id);
        self.forget_opened(Some(id));
        Ok(locked)
    }

    /// Locks every folder, wiping the decrypted copies; how many were unlocked.
    pub fn lock_all_folders(&self) -> u32 {
        let locked = state(&self.protection).unlocked.lock_all();
        self.forget_opened(None);
        u32::try_from(locked.len()).unwrap_or(u32::MAX)
    }

    /// Locks the folders unused for longer than the auto-lock allows, wiping their decrypted
    /// copies; the ones it locked.
    pub fn lock_idle_folders(&self) -> Vec<String> {
        let locked = {
            let mut state = state(&self.protection);
            let now = state.now();
            state.unlocked.lock_idle(now)
        };
        locked
            .into_iter()
            .map(|id| {
                self.forget_opened(Some(id));
                id.to_string()
            })
            .collect()
    }

    /// Gives the password folder `id` the password `new_password`, proven with its current
    /// password or, `recovering`, with its recovery key as typed. Then the folder is unlocked.
    /// Returns the new recovery key when the old one was used, which it replaces, to show once.
    /// Takes two seconds. It may need the user to confirm it is them first
    /// ([`CoreError::ReauthenticationRequired`]); then call it again.
    pub async fn change_folder_password(
        &self,
        id: String,
        current: String,
        recovering: bool,
        new_password: String,
    ) -> Result<Option<String>, CoreError> {
        let id = parse_id(&id)?;
        let (current, new_password) = (Zeroizing::new(current), Zeroizing::new(new_password));
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let folder = listed(&inner, &protection, id).await?;
            let opening = folder.clone();
            let (keys, change) = blocking(move || {
                let proof = if recovering {
                    PasswordProof::RecoveryKey(&current)
                } else {
                    PasswordProof::Password(&current)
                };
                let keys = unlock_password_folder(&opening, proof).map_err(refused)?;
                let change =
                    change_folder_password(&opening, proof, &new_password).map_err(refused)?;
                Ok((keys, change))
            })
            .await?;
            let folder = inner.change_folder_password(id, &change.request).await?;
            let mut state = state(&protection);
            state.remember(folder.clone());
            state.keep(&folder, Arc::new(keys))?;
            Ok(change.recovery_key.map(|key| key.to_display().to_string()))
        })
        .await
    }

    /// Whether deleting `ids` deletes something for good, past the recycle bin: what is inside
    /// a protected folder, one itself, or a folder that holds one.
    pub async fn deletes_for_good(&self, ids: Vec<String>) -> Result<bool, CoreError> {
        let ids = ids
            .iter()
            .map(|id| parse_id(id))
            .collect::<Result<Vec<_>, _>>()?;
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            if !any(&inner, &protection).await? {
                return Ok(false);
            }
            let roots: Vec<NodeId> = state(&protection)
                .folders
                .iter()
                .flatten()
                .map(|folder| folder.node_id)
                .collect();
            if ids.iter().any(|id| roots.contains(id)) {
                return Ok(true);
            }
            for id in &ids {
                if inner
                    .ancestors(*id)
                    .await?
                    .iter()
                    .any(|node| roots.contains(&node.id))
                {
                    return Ok(true);
                }
            }
            for root in roots {
                if inner
                    .ancestors(root)
                    .await?
                    .iter()
                    .any(|node| ids.contains(&node.id))
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .await
    }

    /// Makes what protects folder `id` with `password`: a new folder secret wrapped by it,
    /// and a recovery key. Takes a second. Nothing is sent yet.
    pub async fn prepare_password_protection(
        &self,
        id: String,
        password: String,
    ) -> Result<Arc<PreparedProtection>, CoreError> {
        let id = parse_id(&id)?;
        let password = Zeroizing::new(password);
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            check_protectable(&inner, &protection, id).await?;
            blocking(move || {
                let new = protect_with_password(id, &password).map_err(refused)?;
                Ok(Arc::new(PreparedProtection {
                    request: new.request,
                    keys: Arc::new(new.keys),
                    recovery_key: Some(new.recovery_key.to_display()),
                }))
            })
            .await
        })
        .await
    }

    /// Makes what protects folder `id` with the user's encryption keys, which `opener` opens
    /// with `keys` asked for a key's secret. Nothing is sent yet.
    pub async fn prepare_key_protection(
        &self,
        id: String,
        opener: VaultOpener,
        keys: Arc<dyn SecurityKeys>,
    ) -> Result<Arc<PreparedProtection>, CoreError> {
        let id = parse_id(&id)?;
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            check_protectable(&inner, &protection, id).await?;
            let vault = inner
                .vault()
                .await?
                .filter(|vault| !folder_keys(vault).is_empty())
                .ok_or_else(|| failed(CODE, NO_KEYS.to_owned()))?;
            let user = inner.me().await?.id;
            blocking(move || {
                let mut asked = Asked::new(keys);
                let existing = folder_keys(&vault);
                let (request, keys) = open(&vault, user, &opener, &existing, &mut asked, |key| {
                    protect_with_vault(&vault, key, id)
                })
                .map_err(|error| asked.error(error))?;
                Ok(Arc::new(PreparedProtection {
                    request,
                    keys: Arc::new(keys),
                    recovery_key: None,
                }))
            })
            .await
        })
        .await
    }

    /// Sends a protection [`prepare_password_protection`](Self::prepare_password_protection) or
    /// [`prepare_key_protection`](Self::prepare_key_protection) made, and keeps the folder
    /// unlocked. An empty folder is protected at once; one with content is `Protecting` until
    /// [`finish_protecting`](Self::finish_protecting) converted it. It may need the user to
    /// confirm it is them first ([`CoreError::ReauthenticationRequired`]); then send it again.
    pub async fn send_protection(
        &self,
        prepared: Arc<PreparedProtection>,
    ) -> Result<ProtectedInfo, CoreError> {
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let folder = inner.protect_folder(&prepared.request).await?;
            let mut state = state(&protection);
            state.remember(folder.clone());
            state.keep(&folder, prepared.keys.clone())?;
            Ok(state.info(&folder))
        })
        .await
    }

    /// Replaces the content of the unlocked folder `id`, being protected, with its encrypted
    /// form, then marks it protected and locks it. Can stop at any point and run again: what is
    /// done stays.
    pub async fn finish_protecting(
        &self,
        id: String,
        listener: Arc<dyn ConversionListener>,
    ) -> Result<Converted, CoreError> {
        self.convert(id, Direction::Protect, listener).await
    }

    /// Starts unprotecting folder `id`: from now on nothing may change in it. It may need the
    /// user to confirm it is them first ([`CoreError::ReauthenticationRequired`]).
    pub async fn start_unprotecting(&self, id: String) -> Result<ProtectedInfo, CoreError> {
        let id = parse_id(&id)?;
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let folder = inner.unprotect_folder(id).await?;
            let mut state = state(&protection);
            state.remember(folder.clone());
            Ok(state.info(&folder))
        })
        .await
    }

    /// Replaces the content of the unlocked folder `id`, being unprotected, with its plain
    /// form, then removes its protection, which may need the user to confirm it is them
    /// ([`CoreError::ReauthenticationRequired`]): then call it again, which only does that.
    pub async fn finish_unprotecting(
        &self,
        id: String,
        listener: Arc<dyn ConversionListener>,
    ) -> Result<Converted, CoreError> {
        self.convert(id, Direction::Unprotect, listener).await
    }
}

impl CoreClient {
    async fn unlock_password_folder(
        &self,
        id: String,
        secret: Zeroizing<String>,
        recovery: bool,
    ) -> Result<(), CoreError> {
        let id = parse_id(&id)?;
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let folder = listed(&inner, &protection, id).await?;
            let opening = folder.clone();
            let keys = blocking(move || {
                let proof = if recovery {
                    PasswordProof::RecoveryKey(&secret)
                } else {
                    PasswordProof::Password(&secret)
                };
                unlock_password_folder(&opening, proof).map_err(refused)
            })
            .await?;
            state(&protection).keep(&folder, Arc::new(keys))
        })
        .await
    }

    async fn convert(
        &self,
        id: String,
        direction: Direction,
        listener: Arc<dyn ConversionListener>,
    ) -> Result<Converted, CoreError> {
        let id = parse_id(&id)?;
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        let work = self
            .files
            .work_dir(WORK_DIR)
            .ok_or_else(|| failed(CODE, NO_WORK_DIR.to_owned()))?;
        off_ui_thread(async move {
            listed(&inner, &protection, id).await?;
            let inside = state(&protection)
                .inside(id)
                .ok_or_else(|| failed(CODE, LOCKED.to_owned()))?;
            let conversion = Conversion {
                inner: &inner,
                inside: &inside,
                direction,
                work: &work,
                listener: listener.as_ref(),
            };
            let done = conversion.run().await;
            let _ = tokio::fs::remove_dir_all(&work).await;
            done?;
            match direction {
                Direction::Protect => {
                    let folder = inner.finish_protection(id).await?;
                    // Only an offer: the folder is protected whether or not the bin lists.
                    let binned = binned_from(&inner, id).await.unwrap_or_default();
                    let mut state = state(&protection);
                    state.remember(folder.clone());
                    // A newly protected folder ends locked, as on the desktop: its keys were
                    // only kept open for the encrypting.
                    state.unlocked.lock(id);
                    Ok(Converted {
                        folder: Some(state.info(&folder)),
                        binned,
                    })
                }
                Direction::Unprotect => {
                    inner.remove_protection(id).await?;
                    state(&protection).forget(id);
                    Ok(Converted {
                        folder: None,
                        binned: Vec::new(),
                    })
                }
            }
        })
        .await
    }
}

/// The protected folder `id` as the server lists it, loaded if it was not.
async fn listed(
    inner: &api_client::Client,
    protection: &Shared,
    id: NodeId,
) -> Result<ProtectedFolder, CoreError> {
    load(inner, protection).await?;
    if let Some(folder) = state(protection).folder(id).cloned() {
        return Ok(folder);
    }
    reload(inner, protection).await?;
    state(protection)
        .folder(id)
        .cloned()
        .ok_or_else(|| failed(CODE, NOT_PROTECTED.to_owned()))
}

/// Refuses to protect a folder inside a protected one, or one that holds one.
async fn check_protectable(
    inner: &api_client::Client,
    protection: &Shared,
    id: NodeId,
) -> Result<(), CoreError> {
    reload(inner, protection).await?;
    if enclosing(inner, protection, id).await?.is_some() {
        return Err(failed(CODE, PROTECTED_INSIDE.to_owned()));
    }
    let roots: Vec<NodeId> = state(protection)
        .folders
        .iter()
        .flatten()
        .map(|folder| folder.node_id)
        .collect();
    for root in roots {
        if inner
            .ancestors(root)
            .await?
            .iter()
            .any(|node| node.id == id)
        {
            return Err(failed(CODE, PROTECTED_INSIDE.to_owned()));
        }
    }
    Ok(())
}

fn refused(error: ProtectedError) -> CoreError {
    failed(CODE, error.to_string())
}

/// Which way a folder's content is converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Protect,
    Unprotect,
}

/// Replaces what a folder holds with its encrypted form, or its plain one. Each file is copied
/// and then its source deleted, so the work can stop at any point and run again: a name that
/// opens is done, and a file whose copy is there already only needs its source deleted. Inside
/// a protected folder the server deletes the sources for good.
struct Conversion<'a> {
    inner: &'a api_client::Client,
    inside: &'a Inside,
    direction: Direction,
    /// Where files pass through, deleted once done.
    work: &'a Path,
    listener: &'a dyn ConversionListener,
}

impl Conversion<'_> {
    async fn run(&self) -> Result<(), CoreError> {
        let (files, bytes) = self.plan().await?;
        self.listener
            .planned(u32::try_from(files).unwrap_or(u32::MAX), bytes);
        let moved = std::sync::atomic::AtomicU64::new(0);
        let mut index = 0;
        let mut pending = vec![self.inside.root];
        while let Some(folder) = pending.pop() {
            let children = self.inner.list(Some(folder)).await?;
            let names = taken(&children);
            for child in children {
                not_stopped(self.listener)?;
                match (child.kind, self.converted_name(folder, &child)?) {
                    (NodeKind::Folder, Some(name)) => {
                        self.inner.rename(child.id, &name).await?;
                        pending.push(child.id);
                    }
                    (NodeKind::Folder, None) => pending.push(child.id),
                    (NodeKind::File, Some(name)) => {
                        if !names.contains(&(NodeKind::File, name.clone())) {
                            index += 1;
                            self.copy(&child, folder, name, index, &moved).await?;
                        }
                        self.inner.delete(child.id).await?;
                    }
                    (NodeKind::File, None) => {}
                }
            }
        }
        Ok(())
    }

    /// The name `child` of `folder` gets: sealed when protecting a plain name, opened when
    /// unprotecting a sealed one; `None` when it has it already.
    fn converted_name(&self, folder: NodeId, child: &Node) -> Result<Option<String>, CoreError> {
        Ok(
            match (self.direction, open_name(&self.inside.keys, child)) {
                (Direction::Protect, Some(_)) | (Direction::Unprotect, None) => None,
                (Direction::Protect, None) => {
                    Some(self.inside.seal(folder, child.kind, &child.name)?)
                }
                (Direction::Unprotect, Some(name)) => Some(name),
            },
        )
    }

    /// Counts the files left to copy and their bytes: those whose copy is not there yet.
    async fn plan(&self) -> Result<(usize, u64), CoreError> {
        let (mut files, mut bytes) = (0, 0);
        let mut pending = vec![self.inside.root];
        while let Some(folder) = pending.pop() {
            let children = self.inner.list(Some(folder)).await?;
            let names = taken(&children);
            for child in &children {
                match child.kind {
                    NodeKind::Folder => pending.push(child.id),
                    NodeKind::File => {
                        if let Some(name) = self.converted_name(folder, child)?
                            && !names.contains(&(NodeKind::File, name))
                        {
                            files += 1;
                            bytes += u64::try_from(child.size).unwrap_or(0);
                        }
                    }
                }
            }
        }
        Ok((files, bytes))
    }

    /// Downloads `node`, converts it here and uploads the result into `folder` as `name`.
    async fn copy(
        &self,
        node: &Node,
        folder: NodeId,
        name: String,
        index: usize,
        moved: &std::sync::atomic::AtomicU64,
    ) -> Result<(), CoreError> {
        let shown = match self.direction {
            Direction::Protect => node.name.clone(),
            Direction::Unprotect => name.clone(),
        };
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        tokio::fs::create_dir_all(self.work)
            .await
            .map_err(storage)?;
        let source = self.work.join(uuid::Uuid::new_v4().to_string());
        let target = self.work.join(uuid::Uuid::new_v4().to_string());
        let add = |bytes: u64| {
            let total = moved.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed) + bytes;
            self.listener.moved(total);
        };
        let result = async {
            self.listener
                .file(shown.clone(), index, ConversionStep::Downloading);
            let mut response = self.inner.download(node.id).await?;
            let mut out = tokio::fs::File::create(&source).await.map_err(storage)?;
            while let Some(chunk) = response.chunk().await.map_err(crate::viewers::transport)? {
                not_stopped(self.listener)?;
                out.write_all(&chunk).await.map_err(storage)?;
                add(u64::try_from(chunk.len()).unwrap_or(0));
            }
            out.flush().await.map_err(storage)?;
            drop(out);
            self.listener
                .file(shown.clone(), index, ConversionStep::Converting);
            let size = convert_file(self.inside.clone(), self.direction, &source, &target).await?;
            self.listener
                .file(shown.clone(), index, ConversionStep::Uploading);
            let mime = match self.direction {
                Direction::Protect => Some(ENCRYPTED_MIME.to_owned()),
                Direction::Unprotect => None,
            };
            let request = CreateUpload {
                parent_id: Some(folder),
                name,
                size,
                modified_at: None,
                mime,
                node_id: None,
                keep_both: false,
                version_of: None,
                auto_upload: false,
                transfer_item_id: None,
            };
            let told = std::sync::atomic::AtomicU64::new(0);
            crate::provider::send_path(self.inner, &target, request, |done| {
                let before = told.swap(done, std::sync::atomic::Ordering::Relaxed);
                add(done.saturating_sub(before));
            })
            .await?;
            Ok(())
        }
        .await;
        let _ = tokio::fs::remove_file(&source).await;
        let _ = tokio::fs::remove_file(&target).await;
        result
    }
}

/// Encrypts or decrypts the file at `source` into `target`; returns the size written.
async fn convert_file(
    inside: Inside,
    direction: Direction,
    source: &Path,
    target: &Path,
) -> Result<u64, CoreError> {
    let (source, target): (PathBuf, PathBuf) = (source.to_owned(), target.to_owned());
    blocking(move || {
        let input = BufReader::new(std::fs::File::open(&source).map_err(storage)?);
        let mut output = BufWriter::new(std::fs::File::create(&target).map_err(storage)?);
        match direction {
            Direction::Protect => {
                content::encrypt(&inside.recipient(), input, &mut output)
                    .map_err(|err| failed(CODE, err.to_string()))?;
            }
            Direction::Unprotect => {
                let mut reader = content::decrypt(inside.keys.identity(), input)
                    .map_err(|_| failed(CODE, DECRYPT_FAILED.to_owned()))?;
                std::io::copy(&mut reader, &mut output)
                    .map_err(|_| failed(CODE, DECRYPT_FAILED.to_owned()))?;
            }
        }
        output.flush().map_err(storage)?;
        drop(output);
        std::fs::metadata(&target)
            .map(|metadata| metadata.len())
            .map_err(storage)
    })
    .await
}

/// The names in a listing, by kind: the server allows a file and a folder of the same name.
fn taken(children: &[Node]) -> HashSet<(NodeKind, String)> {
    children
        .iter()
        .map(|child| (child.kind, child.name.clone()))
        .collect()
}

/// The files in the recycle bin that were inside folder `id` when they were deleted.
async fn binned_from(
    inner: &api_client::Client,
    id: NodeId,
) -> Result<Vec<BinnedFile>, api_client::ApiError> {
    let (ancestors, folder) = tokio::try_join!(inner.ancestors(id), inner.get(id))?;
    let path: String = ancestors
        .iter()
        .chain(std::iter::once(&folder))
        .map(|node| format!("/{}", node.name))
        .collect();
    let below = format!("{path}/");
    Ok(inner
        .trash()
        .await?
        .into_iter()
        .filter(|item| item.original_path.starts_with(&below))
        .map(|item| BinnedFile {
            id: item.node.id.to_string(),
            path: item.original_path,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use client_core::protected::NewPasswordFolder;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::tests::{node, signed_in};

    pub(super) const ROOT: &str = "00000000-0000-0000-0000-0000000000c1";
    pub(super) const FILE: &str = "00000000-0000-0000-0000-0000000000c2";
    pub(super) const PASSWORD: &str = "a long folder password";

    pub(super) fn root() -> NodeId {
        ROOT.parse().unwrap()
    }

    /// A server that has protected folders, with folder `ROOT` protected by `PASSWORD`.
    pub(super) async fn protected_server() -> (MockServer, NewPasswordFolder) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(protocol::paths::CAPABILITIES))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "upload_chunk_bytes": 1_048_576,
                "features": [features::PROTECTED_FOLDERS],
            })))
            .mount(&server)
            .await;
        let new = protect_with_password(root(), PASSWORD).unwrap();
        let folder = listed_folder(&new);
        Mock::given(method("GET"))
            .and(path(protocol::paths::PROTECTED))
            .respond_with(ResponseTemplate::new(200).set_body_json(vec![folder]))
            .mount(&server)
            .await;
        (server, new)
    }

    /// `ROOT` as the server lists it, protected as `new` says.
    fn listed_folder(new: &NewPasswordFolder) -> ProtectedFolder {
        ProtectedFolder {
            node_id: root(),
            lock: FolderLock::Password,
            wrapped_secret: new.request.wrapped_secret.clone(),
            epoch: None,
            kdf: new.request.kdf.clone(),
            recovery_wrapped_secret: new.request.recovery_wrapped_secret.clone(),
            recipient: new.request.recipient.clone(),
            format: 1,
            state: ProtectionState::Protected,
            created_at: time::OffsetDateTime::UNIX_EPOCH,
        }
    }

    /// A child of `ROOT` called `name`, sealed with `keys`.
    pub(super) fn sealed(
        keys: &FolderKeys,
        id: &str,
        kind: NodeKind,
        name: &str,
    ) -> serde_json::Value {
        let mut json = node(
            "x",
            if kind == NodeKind::File {
                "file"
            } else {
                "folder"
            },
            3,
        );
        json["id"] = id.into();
        json["parent_id"] = ROOT.into();
        json["name"] = seal_name(keys, root(), kind, name).unwrap().into();
        json
    }

    pub(super) async fn mount_listing(server: &MockServer, children: Vec<serde_json::Value>) {
        Mock::given(method("GET"))
            .and(path(protocol::paths::NODES))
            .respond_with(ResponseTemplate::new(200).set_body_json(children))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn names_open_once_the_folder_is_unlocked() {
        let (server, new) = protected_server().await;
        mount_listing(
            &server,
            vec![sealed(&new.keys, FILE, NodeKind::File, "Taxes.pdf")],
        )
        .await;
        let client = signed_in(&server).await;

        let locked = client.list(Some(ROOT.into())).await.unwrap();
        let wrong = client
            .unlock_with_password(ROOT.into(), "not it".into())
            .await
            .unwrap_err();
        client
            .unlock_with_password(ROOT.into(), PASSWORD.into())
            .await
            .unwrap();
        let unlocked = client.list(Some(ROOT.into())).await.unwrap();

        assert_ne!(locked[0].name, "Taxes.pdf");
        assert_eq!(wrong.to_string(), "Wrong password.");
        assert_eq!(unlocked[0].name, "Taxes.pdf");
        assert_eq!(unlocked[0].mime, "application/pdf");
        let info = client.protection_of(ROOT.into()).await.unwrap().unwrap();
        assert_eq!(
            (info.lock, info.stage, info.unlocked),
            (LockKind::Password, ProtectionStage::Protected, true)
        );
    }

    #[tokio::test]
    async fn a_file_inside_opens_decrypted_until_the_folder_locks() {
        let (server, new) = protected_server().await;
        let file = sealed(&new.keys, FILE, NodeKind::File, "notes.txt");
        mount_listing(&server, vec![file.clone()]).await;
        Mock::given(method("GET"))
            .and(path(protocol::paths::node(FILE.parse().unwrap())))
            .respond_with(ResponseTemplate::new(200).set_body_json(file))
            .mount(&server)
            .await;
        let encrypted = content::encrypt_bytes(&new.keys.recipient(), b"secret notes").unwrap();
        Mock::given(method("GET"))
            .and(path(protocol::paths::file_content(FILE.parse().unwrap())))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(encrypted))
            .mount(&server)
            .await;
        let client = signed_in(&server).await;
        client.list(Some(ROOT.into())).await.unwrap();
        client
            .unlock_with_folder_recovery_key(ROOT.into(), new.recovery_key.to_display().to_string())
            .await
            .unwrap();

        let opened = client.read_text(FILE.into()).await.unwrap();
        assert!(client.lock_folder(ROOT.into()).unwrap());
        let locked = client.read_text(FILE.into()).await.unwrap_err();

        assert_eq!(opened.text, "secret notes");
        assert_eq!(opened.entry.name, "notes.txt");
        assert_eq!(locked.to_string(), LOCKED);
    }

    #[tokio::test]
    async fn a_folder_made_inside_gets_a_sealed_name() {
        let (server, new) = protected_server().await;
        mount_listing(&server, Vec::new()).await;
        let made = sealed(&new.keys, FILE, NodeKind::Folder, "Plans");
        Mock::given(method("POST"))
            .and(path(protocol::paths::FOLDERS))
            .respond_with(ResponseTemplate::new(201).set_body_json(made))
            .mount(&server)
            .await;
        let client = signed_in(&server).await;
        client.list(Some(ROOT.into())).await.unwrap();

        let refused = client
            .create_folder(Some(ROOT.into()), "Plans".into())
            .await
            .unwrap_err();
        client
            .unlock_with_password(ROOT.into(), PASSWORD.into())
            .await
            .unwrap();
        let entry = client
            .create_folder(Some(ROOT.into()), "Plans".into())
            .await
            .unwrap();

        assert_eq!(refused.to_string(), LOCKED);
        assert_eq!(entry.name, "Plans");
        let sent = server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|request| {
                request.method == wiremock::http::Method::POST
                    && request.url.path() == protocol::paths::FOLDERS
            })
            .map(|request| serde_json::from_slice::<serde_json::Value>(&request.body).unwrap())
            .next_back()
            .unwrap();
        let name = sent["name"].as_str().unwrap();
        assert_ne!(name, "Plans");
        let mut probe: Node = serde_json::from_value(node("x", "folder", 0)).unwrap();
        probe.parent_id = Some(root());
        probe.name = name.to_owned();
        assert_eq!(open_name(&new.keys, &probe).as_deref(), Some("Plans"));
    }

    #[tokio::test]
    async fn a_recovery_key_sets_a_new_password_and_is_replaced() {
        let (server, new) = protected_server().await;
        let before = listed_folder(&new);
        Mock::given(method("POST"))
            .and(path(protocol::paths::protected_password(root())))
            .respond_with(move |request: &wiremock::Request| {
                let change: protocol::ChangeFolderPassword = request.body_json().unwrap();
                let mut folder = before.clone();
                folder.wrapped_secret = change.wrapped_secret;
                folder.kdf = Some(change.kdf);
                if let Some(recovery) = change.recovery_wrapped_secret {
                    folder.recovery_wrapped_secret = Some(recovery);
                }
                ResponseTemplate::new(200).set_body_json(folder)
            })
            .mount(&server)
            .await;
        let client = signed_in(&server).await;
        let old_key = new.recovery_key.to_display().to_string();

        let wrong = client
            .change_folder_password(ROOT.into(), "not it".into(), true, "new one".into())
            .await
            .unwrap_err();
        let shown = client
            .change_folder_password(ROOT.into(), old_key.clone(), true, "new one".into())
            .await
            .unwrap()
            .expect("a new recovery key");

        assert_eq!(
            wrong.to_string(),
            "This recovery key does not open the folder."
        );
        assert_ne!(shown, old_key);
        assert!(
            client
                .protection_of(ROOT.into())
                .await
                .unwrap()
                .unwrap()
                .unlocked
        );
        let sent = server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .rfind(|request| request.url.path() == protocol::paths::protected_password(root()))
            .unwrap();
        let change: protocol::ChangeFolderPassword = sent.body_json().unwrap();
        let mut after = listed_folder(&new);
        after.wrapped_secret = change.wrapped_secret;
        after.kdf = Some(change.kdf);
        after.recovery_wrapped_secret = change.recovery_wrapped_secret;
        assert!(unlock_password_folder(&after, PasswordProof::Password("new one")).is_ok());
        assert!(unlock_password_folder(&after, PasswordProof::RecoveryKey(&shown)).is_ok());
        assert!(unlock_password_folder(&after, PasswordProof::RecoveryKey(&old_key)).is_err());
    }

    #[tokio::test]
    async fn deleting_in_holding_or_being_a_protected_folder_is_for_good() {
        const PLAIN: &str = "00000000-0000-0000-0000-0000000000c3";
        const HOLDER: &str = "00000000-0000-0000-0000-0000000000c4";
        let (server, _) = protected_server().await;
        let folder = |id: &str| {
            let mut json = node("x", "folder", 0);
            json["id"] = id.into();
            json
        };
        for (id, above) in [
            (FILE, vec![folder(ROOT)]),
            (ROOT, vec![folder(HOLDER)]),
            (PLAIN, Vec::new()),
            (HOLDER, Vec::new()),
        ] {
            Mock::given(method("GET"))
                .and(path(protocol::paths::ancestors(id.parse().unwrap())))
                .respond_with(ResponseTemplate::new(200).set_body_json(above))
                .mount(&server)
                .await;
        }
        let client = signed_in(&server).await;
        let for_good = |id: &str| client.deletes_for_good(vec![id.to_owned()]);

        assert!(for_good(ROOT).await.unwrap());
        assert!(for_good(FILE).await.unwrap());
        assert!(for_good(HOLDER).await.unwrap());
        assert!(!for_good(PLAIN).await.unwrap());
    }

    #[test]
    fn an_empty_or_mismatched_folder_password_is_refused() {
        assert!(folder_password_problem(String::new(), String::new()).is_some());
        assert!(folder_password_problem(PASSWORD.into(), "other".into()).is_some());
        assert_eq!(
            folder_password_problem(PASSWORD.into(), PASSWORD.into()),
            None
        );
    }
}
