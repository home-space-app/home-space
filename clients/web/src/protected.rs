use std::{collections::HashSet, rc::Rc, time::Duration};

use gloo_timers::callback::Interval;
use js_sys::{Array, Uint8Array};
use leptos::{prelude::*, task::spawn_local};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Blob, BlobPropertyBag, File, FilePropertyBag, Response};

use api_client::ApiError;
use client_core::app_link::AppLink;
use client_core::protected::{
    ENCRYPTED_MIME, ProtectedError, UnlockedFolders, enclosing, open_listing, open_name, seal_name,
    shown_mime,
};
use protocol::{
    ErrorCode, Node, NodeId, NodeKind, ProtectedFolder, TicketRequest, TrashItem, features,
};
use vault_core::{FolderKeys, Recipient, content};

use crate::{
    components::reconfirm::Reconfirm,
    session::{self, Auth},
    upload,
};

pub const MAX_IN_MEMORY: f64 = 512.0 * 1024.0 * 1024.0;
pub const MAX_IN_MEMORY_LABEL: &str = "512 MB";
const AUTO_LOCK_CHECK_MS: u32 = 15_000;
const TOO_LARGE: &str = "Files larger than 512 MB cannot be encrypted or decrypted in the browser. Use the desktop app.";
const READ_FAILED: &str = "The file could not be read.";
const DOWNLOAD_FAILED: &str = "The file could not be downloaded.";
const LOCKED_MEANWHILE: &str = "The folder locked meanwhile.";
const ENCRYPTING: &str = "Encrypting the files of this folder…";
const STOPPED: &str = "Encrypting the files of this folder stopped; unlock it and choose Finish protecting to continue.";
const DECRYPTING: &str = "Decrypting the files of this folder…";
const UNPROTECT_STOPPED: &str = "Decrypting the files of this folder stopped; unlock it and choose Finish unprotecting to continue.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Protect,
    Unprotect,
}

#[derive(Clone, Copy)]
pub struct Vault {
    folders: RwSignal<Vec<ProtectedFolder>>,
    revision: RwSignal<u64>,
    unlocked: StoredValue<UnlockedFolders, LocalStorage>,
    pub converting: RwSignal<Option<Conversion>>,
    urls: StoredValue<Vec<(NodeId, String)>, LocalStorage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversion {
    pub folder: NodeId,
    pub message: String,
    pub failed: bool,
}

pub fn provide(auth: Auth) -> Vault {
    let vault = Vault {
        folders: RwSignal::new(Vec::new()),
        revision: RwSignal::new(0),
        unlocked: StoredValue::new_local(UnlockedFolders::default()),
        converting: RwSignal::new(None),
        urls: StoredValue::new_local(Vec::new()),
    };
    provide_context(vault);
    VAULT.set(Some(vault));
    Effect::new(move |_| {
        if auth.user.read().is_some() {
            vault.reload();
        } else {
            vault.lock_all();
            vault.folders.set(Vec::new());
        }
    });
    Interval::new(AUTO_LOCK_CHECK_MS, move || vault.lock_idle()).forget();
    vault
}

thread_local! {
    static VAULT: std::cell::Cell<Option<Vault>> = const { std::cell::Cell::new(None) };
}

pub fn use_vault() -> Vault {
    expect_context::<Vault>()
}

pub fn vault() -> Vault {
    VAULT.get().unwrap_or_else(use_vault)
}

fn now() -> Duration {
    let millis = web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0.0, |performance| performance.now());
    Duration::from_secs_f64(millis.max(0.0) / 1000.0)
}

impl Vault {
    pub fn available() -> bool {
        session::client().supports(features::PROTECTED_FOLDERS)
    }

    pub fn reload(self) {
        spawn_local(async move {
            match session::client().protected_folders().await {
                Ok(folders) => self.folders.set(folders),
                Err(ApiError::Api {
                    code: ErrorCode::NotFound,
                    ..
                }) => self.folders.set(Vec::new()),
                Err(_) => {}
            }
        });
    }

    pub fn remember(self, folder: ProtectedFolder) {
        self.folders.update(|folders| {
            folders.retain(|known| known.node_id != folder.node_id);
            folders.push(folder);
        });
    }

    pub fn protection_of(self, id: NodeId) -> Option<ProtectedFolder> {
        self.folders
            .read()
            .iter()
            .find(|folder| folder.node_id == id)
            .cloned()
    }

    pub fn protection_now(self, id: NodeId) -> Option<ProtectedFolder> {
        untrack(|| self.protection_of(id))
    }

    pub fn enclosing(self, path: impl IntoIterator<Item = NodeId>) -> Option<ProtectedFolder> {
        enclosing(&self.folders.read(), path).cloned()
    }

    pub fn any_protected(self) -> bool {
        !self.folders.read_untracked().is_empty()
    }

    pub fn track(self) {
        self.folders.track();
        self.revision.track();
    }

    pub fn unlocked_count(self) -> usize {
        self.revision.track();
        let now = now();
        self.unlocked.with_value(|unlocked| {
            unlocked
                .folders()
                .filter(|folder| unlocked.is_unlocked(*folder, now))
                .count()
        })
    }

    pub fn opened(self, folder: NodeId, listing: Vec<Node>) -> Option<Vec<Node>> {
        let state = self.protection_now(folder)?.state;
        self.with_keys(folder, |keys| open_listing(keys, listing, state))
    }

    pub fn is_unlocked(self, id: NodeId) -> bool {
        self.revision.track();
        self.unlocked
            .with_value(|unlocked| unlocked.is_unlocked(id, now()))
    }

    pub fn with_keys<T>(self, id: NodeId, action: impl FnOnce(&FolderKeys) -> T) -> Option<T> {
        self.unlocked
            .try_update_value(|unlocked| unlocked.use_keys(id, now()).map(action))
            .flatten()
    }

    pub fn recipient(self, id: NodeId) -> Option<Recipient> {
        self.unlocked
            .try_update_value(|unlocked| unlocked.recipient(id, now()))
            .flatten()
    }

    pub fn unlock(self, folder: &ProtectedFolder, keys: FolderKeys) -> Result<(), ProtectedError> {
        self.unlocked
            .try_update_value(|unlocked| {
                unlocked.unlock(folder.node_id, keys, &folder.recipient, now())
            })
            .unwrap_or(Ok(()))?;
        self.bump();
        Ok(())
    }

    pub fn keep_url(self, folder: NodeId, url: String) {
        self.urls.update_value(|urls| urls.push((folder, url)));
    }

    pub fn lock(self, id: NodeId) {
        self.unlocked.update_value(|unlocked| {
            unlocked.lock(id);
        });
        self.locked(&[id]);
    }

    pub fn lock_all(self) {
        let locked = self
            .unlocked
            .try_update_value(UnlockedFolders::lock_all)
            .unwrap_or_default();
        self.locked(&locked);
    }

    pub async fn unprotect(
        self,
        reconfirm: Reconfirm,
        folder: NodeId,
        on_done: impl Fn() + 'static,
    ) -> Result<(), String> {
        let client = session::client();
        let Some(unprotecting) = reconfirm
            .confirmed(|| client.unprotect_folder(folder))
            .await
            .map_err(|err| err.to_string())?
        else {
            return Ok(());
        };
        self.remember(unprotecting);
        self.convert(folder, Direction::Unprotect, on_done);
        Ok(())
    }

    pub fn convert(self, folder: NodeId, direction: Direction, on_done: impl Fn() + 'static) {
        if self
            .converting
            .read_untracked()
            .as_ref()
            .is_some_and(|conversion| !conversion.failed)
        {
            return;
        }
        let report = move |message: String, failed: bool| {
            self.converting.set(Some(Conversion {
                folder,
                message,
                failed,
            }));
        };
        let (starting, stopped) = match direction {
            Direction::Protect => (ENCRYPTING, STOPPED),
            Direction::Unprotect => (DECRYPTING, UNPROTECT_STOPPED),
        };
        report(starting.to_owned(), false);
        spawn_local(async move {
            let client = session::client();
            let outcome = match direction {
                Direction::Protect => match encrypt_content(self, folder, &report).await {
                    Ok(()) => client
                        .finish_protection(folder)
                        .await
                        .map(|protected| self.remember(protected))
                        .map_err(|err| err.to_string()),
                    Err(message) => Err(message),
                },
                Direction::Unprotect => match decrypt_content(self, folder, &report).await {
                    Ok(()) => client
                        .remove_protection(folder)
                        .await
                        .map(|()| self.forget(folder))
                        .map_err(|err| err.to_string()),
                    Err(message) => Err(message),
                },
            };
            match outcome {
                Ok(()) => self.converting.set(None),
                Err(message) => report(format!("{stopped} {message}"), true),
            }
            on_done();
        });
    }

    fn forget(self, folder: NodeId) {
        self.lock(folder);
        self.folders
            .update(|folders| folders.retain(|known| known.node_id != folder));
    }

    fn lock_idle(self) {
        let locked = self
            .unlocked
            .try_update_value(|unlocked| unlocked.lock_idle(now()))
            .unwrap_or_default();
        if !locked.is_empty() {
            self.locked(&locked);
        }
    }

    fn locked(self, folders: &[NodeId]) {
        self.urls.update_value(|urls| {
            urls.retain(|(folder, url)| {
                let revoke = folders.contains(folder);
                if revoke {
                    let _ = web_sys::Url::revoke_object_url(url);
                }
                !revoke
            });
        });
        self.bump();
    }

    fn bump(self) {
        self.revision
            .update(|revision| *revision = revision.wrapping_add(1));
    }
}

pub fn open_in_desktop(folder: NodeId) {
    let Some(location) = web_sys::window().map(|window| window.location()) else {
        return;
    };
    let Some(link) = location
        .origin()
        .ok()
        .and_then(|origin| AppLink::folder(&origin, folder))
    else {
        return;
    };
    let _ = location.set_href(&link.to_url());
}

pub async fn encrypt_file(
    file: &File,
    recipient: &Recipient,
    sealed_name: &str,
) -> Result<File, String> {
    if file.size() > MAX_IN_MEMORY {
        return Err(TOO_LARGE.to_owned());
    }
    let plain = blob_bytes(file).await.ok_or(READ_FAILED)?;
    encrypted_file(&plain, recipient, sealed_name)
}

pub fn encrypted_file(
    plain: &[u8],
    recipient: &Recipient,
    sealed_name: &str,
) -> Result<File, String> {
    let encrypted = content::encrypt_bytes(recipient, plain).map_err(|err| err.to_string())?;
    let parts = Array::of1(&Uint8Array::from(encrypted.as_slice()));
    let options = FilePropertyBag::new();
    options.set_type(ENCRYPTED_MIME);
    File::new_with_u8_array_sequence_and_options(&parts, sealed_name, &options)
        .map_err(|_| READ_FAILED.to_owned())
}

pub async fn download_bytes(id: NodeId) -> Result<Vec<u8>, String> {
    let client = session::client();
    let ticket = client
        .ticket(&TicketRequest::Download { node_id: id })
        .await
        .map_err(|err| err.to_string())?;
    let window = web_sys::window().ok_or(DOWNLOAD_FAILED)?;
    let response: Response =
        JsFuture::from(window.fetch_with_str(&client.download_url(id, &ticket.ticket)))
            .await
            .ok()
            .and_then(|response| response.dyn_into().ok())
            .ok_or(DOWNLOAD_FAILED)?;
    if !response.ok() {
        return Err(format!(
            "{DOWNLOAD_FAILED} The server answered {}.",
            response.status()
        ));
    }
    let buffer = JsFuture::from(response.array_buffer().map_err(|_| DOWNLOAD_FAILED)?)
        .await
        .map_err(|_| DOWNLOAD_FAILED)?;
    Ok(Uint8Array::new(&buffer).to_vec())
}

pub async fn download_plain(
    vault: Vault,
    folder: NodeId,
    id: NodeId,
    size: i64,
) -> Result<Vec<u8>, String> {
    let encrypted = download_bytes_within(id, size).await?;
    vault
        .with_keys(folder, |keys| {
            content::decrypt_bytes(keys.identity(), &encrypted)
        })
        .ok_or_else(|| LOCKED_MEANWHILE.to_owned())?
        .map_err(|_| {
            "The file does not decrypt: it was changed, or written without the folder's key."
                .to_owned()
        })
}

pub fn blob_url(plain: &[u8], name: &str) -> Option<String> {
    let options = BlobPropertyBag::new();
    options.set_type(shown_mime(name));
    let blob = Blob::new_with_u8_array_sequence_and_options(
        &Array::of1(&Uint8Array::from(plain)),
        &options,
    )
    .ok()?;
    web_sys::Url::create_object_url_with_blob(&blob).ok()
}

pub fn untyped_blob_url(plain: &[u8]) -> Option<String> {
    let blob = Blob::new_with_u8_array_sequence(&Array::of1(&Uint8Array::from(plain))).ok()?;
    web_sys::Url::create_object_url_with_blob(&blob).ok()
}

async fn blob_bytes(blob: &Blob) -> Option<Vec<u8>> {
    let buffer = JsFuture::from(blob.array_buffer()).await.ok()?;
    Some(Uint8Array::new(&buffer).to_vec())
}

async fn encrypt_content(
    vault: Vault,
    root: NodeId,
    report: &impl Fn(String, bool),
) -> Result<(), String> {
    let client = session::client();
    let failed = |err: ApiError| err.to_string();
    let mut pending = vec![root];
    while let Some(folder) = pending.pop() {
        let children = client.list(Some(folder)).await.map_err(failed)?;
        let names = taken(&children);
        for child in children {
            let sealed = vault
                .with_keys(root, |keys| {
                    open_name(keys, &child)
                        .is_none()
                        .then(|| seal_name(keys, folder, child.kind, &child.name))
                        .transpose()
                })
                .ok_or(LOCKED_MEANWHILE)?
                .map_err(|err| format!("“{}”: {err}", child.name))?;
            match (child.kind, sealed) {
                (NodeKind::Folder, Some(sealed)) => {
                    client.rename(child.id, &sealed).await.map_err(failed)?;
                    pending.push(child.id);
                }
                (NodeKind::Folder, None) => pending.push(child.id),
                (NodeKind::File, Some(sealed)) => {
                    if !names.contains(&(NodeKind::File, sealed.clone())) {
                        report(format!("Encrypting “{}”…", child.name), false);
                        let plain = download_bytes_within(child.id, child.size).await?;
                        let recipient = vault.recipient(root).ok_or(LOCKED_MEANWHILE)?;
                        let file = encrypted_file(&plain, &recipient, &sealed)?;
                        let ignore: upload::OnProgress = Rc::new(|_| {});
                        upload::upload(&client, &file, Some(folder), &ignore)
                            .await
                            .map_err(failed)?;
                    }
                    client.delete(child.id).await.map_err(failed)?;
                }
                (NodeKind::File, None) => {}
            }
        }
    }
    Ok(())
}

async fn decrypt_content(
    vault: Vault,
    root: NodeId,
    report: &impl Fn(String, bool),
) -> Result<(), String> {
    let client = session::client();
    let failed = |err: ApiError| err.to_string();
    let mut pending = vec![root];
    while let Some(folder) = pending.pop() {
        let children = client.list(Some(folder)).await.map_err(failed)?;
        let names = taken(&children);
        for child in children {
            let opened = vault
                .with_keys(root, |keys| open_name(keys, &child))
                .ok_or(LOCKED_MEANWHILE)?;
            match (child.kind, opened) {
                (NodeKind::Folder, Some(name)) => {
                    client.rename(child.id, &name).await.map_err(failed)?;
                    pending.push(child.id);
                }
                (NodeKind::Folder, None) => pending.push(child.id),
                (NodeKind::File, Some(name)) => {
                    if !names.contains(&(NodeKind::File, name.clone())) {
                        report(format!("Decrypting “{name}”…"), false);
                        let plain = download_plain(vault, root, child.id, child.size).await?;
                        let file = plain_file(&plain, &name)?;
                        let ignore: upload::OnProgress = Rc::new(|_| {});
                        upload::upload(&client, &file, Some(folder), &ignore)
                            .await
                            .map_err(failed)?;
                    }
                    client.delete(child.id).await.map_err(failed)?;
                }
                (NodeKind::File, None) => {}
            }
        }
    }
    Ok(())
}

fn taken(children: &[Node]) -> HashSet<(NodeKind, String)> {
    children
        .iter()
        .map(|child| (child.kind, child.name.clone()))
        .collect()
}

fn plain_file(plain: &[u8], name: &str) -> Result<File, String> {
    let parts = Array::of1(&Uint8Array::from(plain));
    File::new_with_u8_array_sequence(&parts, name).map_err(|_| READ_FAILED.to_owned())
}

pub async fn replace_plain(
    vault: Vault,
    folder: NodeId,
    node: &Node,
    plain: &[u8],
) -> Result<Node, String> {
    let parent = node.parent_id.ok_or(LOCKED_MEANWHILE)?;
    let sealed = vault
        .with_keys(folder, |keys| {
            seal_name(keys, parent, node.kind, &node.name)
        })
        .ok_or(LOCKED_MEANWHILE)?
        .map_err(|err| err.to_string())?;
    let recipient = vault.recipient(folder).ok_or(LOCKED_MEANWHILE)?;
    let encrypted = content::encrypt_bytes(&recipient, plain).map_err(|err| err.to_string())?;
    let client = session::client();
    let stored = upload::replace_content(&client, node.id, &sealed, ENCRYPTED_MIME, &encrypted)
        .await
        .map_err(|err| err.to_string())?;
    vault
        .opened(folder, vec![stored])
        .and_then(|mut shown| shown.pop())
        .ok_or_else(|| LOCKED_MEANWHILE.to_owned())
}

pub async fn binned_from(path: &str) -> Result<Vec<TrashItem>, String> {
    let inside = format!("{path}/");
    let binned = session::client()
        .trash()
        .await
        .map_err(|err| err.to_string())?;
    Ok(binned
        .into_iter()
        .filter(|item| item.original_path.starts_with(&inside))
        .collect())
}

async fn download_bytes_within(id: NodeId, size: i64) -> Result<Vec<u8>, String> {
    if size as f64 > MAX_IN_MEMORY {
        return Err(TOO_LARGE.to_owned());
    }
    download_bytes(id).await
}
