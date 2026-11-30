mod store;
#[cfg(test)]
mod tests;

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use api_client::{ApiError, Client};
use protocol::{CreateUpload, ErrorCode, UploadSession};
use tokio::sync::watch;
use uuid::Uuid;

use self::store::{Row, Store};
use crate::autoupload::AutoUploadListener;
use crate::{CoreClient, CoreError, RUNTIME, off_ui_thread, parse_id};

pub(crate) const MAX_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

const PICK_AGAIN: &str = "The app closed before this file was ready. Pick it again.";
const COPY_GONE: &str = "The copy of this file has gone. Pick it again.";
const FOLDER_GONE: &str = "The folder this file goes to no longer exists.";

#[uniffi::export(with_foreign)]
pub trait PickedFiles: Send + Sync {
    fn copy_file(&self, source: String, dest: String) -> Result<(), CoreError>;
    fn release(&self, source: String);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum QueuedUploadState {
    Waiting,
    Preparing,
    Uploading,
    Offline,
    Paused,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueuedUpload {
    pub key: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub folder_name: String,
    pub state: QueuedUploadState,
    pub done: u64,
    pub total: u64,
    pub problem: Option<String>,
    pub can_retry: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct QueueSummary {
    pub remaining: u64,
    pub failed: u64,
    pub paused: u64,
    pub offline: bool,
    pub stopped: bool,
}

struct Active {
    key: String,
    copying: bool,
    cancel: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
}

#[derive(Default)]
struct Runner {
    again: bool,
    last: QueueSummary,
    session_ended: bool,
}

struct Inner {
    client: Client,
    store: Store,
    dir: PathBuf,
    files: Arc<dyn PickedFiles>,
    listener: Arc<dyn AutoUploadListener>,
    stop: AtomicBool,
    offline: AtomicBool,
    wiped: AtomicBool,
    active: Mutex<Option<Active>>,
    runner: Mutex<Runner>,
    running: watch::Sender<bool>,
}

#[derive(uniffi::Object)]
pub struct UploadQueue {
    inner: Arc<Inner>,
}

#[uniffi::export]
impl UploadQueue {
    #[uniffi::constructor]
    pub fn open(
        client: Arc<CoreClient>,
        data_dir: String,
        files: Arc<dyn PickedFiles>,
        listener: Arc<dyn AutoUploadListener>,
    ) -> Result<Arc<Self>, CoreError> {
        let user = client.files.user().ok_or(CoreError::Unauthorized)?;
        let dir = PathBuf::from(data_dir).join(format!("uploads-{user}"));
        std::fs::create_dir_all(&dir).map_err(file_error)?;
        let store = Store::open(&dir.join("queue.db")).map_err(storage_error)?;
        store.lose_unprepared(PICK_AGAIN).map_err(storage_error)?;
        Ok(Arc::new(Self {
            inner: Arc::new(Inner {
                client: client.inner.clone(),
                store,
                dir,
                files,
                listener,
                stop: AtomicBool::new(false),
                offline: AtomicBool::new(false),
                wiped: AtomicBool::new(false),
                active: Mutex::default(),
                runner: Mutex::default(),
                running: watch::Sender::new(false),
            }),
        }))
    }

    pub fn add(
        &self,
        parent_id: Option<String>,
        folder_name: String,
        name: String,
        source: Option<String>,
        mime: Option<String>,
    ) -> Result<String, CoreError> {
        if let Some(parent) = &parent_id {
            parse_id(parent)?;
        }
        let key = Uuid::new_v4().to_string();
        self.inner
            .store
            .add(
                &key,
                parent_id.as_deref(),
                &folder_name,
                &name,
                source.as_deref(),
                mime.as_deref().filter(|mime| !mime.is_empty()),
            )
            .map_err(storage_error)?;
        self.inner.listener.changed();
        Ok(key)
    }

    pub fn copy_path(&self, key: String) -> String {
        self.inner.copy_of(&key).to_string_lossy().into_owned()
    }

    pub fn ready(&self, key: String, name: Option<String>) -> Result<(), CoreError> {
        let copy = self.inner.copy_of(&key);
        let size = std::fs::metadata(&copy).map_err(file_error)?.len();
        let kept = self
            .inner
            .store
            .mark_ready(&key, name.as_deref(), size)
            .map_err(storage_error)?;
        if !kept {
            let _ = std::fs::remove_file(copy);
        }
        self.inner.listener.changed();
        Ok(())
    }

    pub fn fail(&self, key: String, problem: String) -> Result<(), CoreError> {
        self.inner
            .store
            .set_problem(&key, Some(&problem))
            .map_err(storage_error)?;
        self.inner.listener.changed();
        Ok(())
    }

    pub fn items(&self) -> Result<Vec<QueuedUpload>, CoreError> {
        let rows = self.inner.store.rows().map_err(storage_error)?;
        let active = self.inner.active.lock().expect("active upload lock");
        let offline = self.inner.offline.load(Ordering::Relaxed);
        Ok(rows
            .into_iter()
            .map(|row| {
                let state = match active.as_ref().filter(|active| active.key == row.key) {
                    Some(active) if active.copying => QueuedUploadState::Preparing,
                    Some(_) => QueuedUploadState::Uploading,
                    None if row.problem.is_some() => QueuedUploadState::Failed,
                    None if !row.ready && row.source.is_none() => QueuedUploadState::Preparing,
                    None if row.paused => QueuedUploadState::Paused,
                    None if offline => QueuedUploadState::Offline,
                    None => QueuedUploadState::Waiting,
                };
                QueuedUpload {
                    can_retry: row.ready || row.source.is_some(),
                    key: row.key,
                    name: row.name,
                    parent_id: row.parent,
                    folder_name: row.folder,
                    state,
                    done: row.done,
                    total: row.size,
                    problem: row.problem,
                }
            })
            .collect())
    }

    pub async fn run(&self) -> Result<QueueSummary, CoreError> {
        let inner = self.inner.clone();
        off_ui_thread(async move {
            let mut running = inner.running.subscribe();
            Inner::start(&inner);
            let _ = running.wait_for(|running| !running).await;
            let runner = inner.runner.lock().expect("upload runner lock");
            if runner.session_ended {
                return Err(CoreError::Unauthorized);
            }
            Ok(runner.last.clone())
        })
        .await
    }

    pub fn start(&self) {
        Inner::start(&self.inner);
    }

    pub fn stop(&self) {
        self.inner.runner.lock().expect("upload runner lock").again = false;
        self.inner.stop.store(true, Ordering::Relaxed);
    }

    pub fn pause(&self) -> Result<(), CoreError> {
        let paused = self.inner.store.pause_all().map_err(storage_error);
        if let Some(active) = self
            .inner
            .active
            .lock()
            .expect("active upload lock")
            .as_ref()
        {
            active.pause.store(true, Ordering::Relaxed);
        }
        self.stop();
        self.inner.listener.changed();
        paused
    }

    pub fn retry(&self, key: String) -> Result<(), CoreError> {
        self.inner.store.resume(&key).map_err(storage_error)?;
        self.inner.listener.changed();
        Ok(())
    }

    pub fn cancel(&self, key: String) -> Result<(), CoreError> {
        let removed = self.inner.store.remove(&key).map_err(storage_error)?;
        self.inner.listener.changed();
        let Some(row) = removed else { return Ok(()) };
        if let Some(source) = &row.source {
            self.inner.files.release(source.clone());
        }
        let active = self.inner.active.lock().expect("active upload lock");
        if let Some(active) = active.as_ref().filter(|active| active.key == key) {
            active.cancel.store(true, Ordering::Relaxed);
            return Ok(());
        }
        drop(active);
        let _ = std::fs::remove_file(self.inner.copy_of(&key));
        if let Some(session) = row.session {
            let client = self.inner.client.clone();
            RUNTIME.spawn(async move {
                let _ = client.cancel_upload(session).await;
            });
        }
        Ok(())
    }

    pub async fn wipe(&self) -> Result<(), CoreError> {
        let inner = self.inner.clone();
        off_ui_thread(async move {
            inner.wiped.store(true, Ordering::Relaxed);
            inner.stop.store(true, Ordering::Relaxed);
            let mut running = inner.running.subscribe();
            let _ = running.wait_for(|running| !running).await;
            for row in inner.store.rows().map_err(storage_error)? {
                if let Some(session) = row.session {
                    let _ = inner.client.cancel_upload(session).await;
                }
                if let Some(source) = row.source {
                    inner.files.release(source);
                }
                inner.store.remove(&row.key).map_err(storage_error)?;
            }
            let _ = tokio::fs::remove_dir_all(&inner.dir).await;
            Ok(())
        })
        .await
    }
}

enum Sent {
    Done,
    Problem(String),
    Stopped,
    Offline,
    SessionEnded,
}

impl Inner {
    fn copy_of(&self, key: &str) -> PathBuf {
        self.dir.join(key)
    }

    fn start(inner: &Arc<Self>) {
        let mut runner = inner.runner.lock().expect("upload runner lock");
        if inner.wiped.load(Ordering::Relaxed) {
            return;
        }
        inner.stop.store(false, Ordering::Relaxed);
        if *inner.running.borrow() {
            runner.again = true;
            return;
        }
        inner.running.send_replace(true);
        drop(runner);
        let inner = inner.clone();
        RUNTIME.spawn(async move { inner.drain().await });
    }

    async fn drain(self: Arc<Self>) {
        loop {
            let (mut offline, mut stopped, mut ended) = (false, false, false);
            while let Ok(Some(row)) = self.store.next() {
                if self.stop.load(Ordering::Relaxed) {
                    stopped = true;
                    break;
                }
                let key = row.key.clone();
                let cancel = Arc::new(AtomicBool::new(false));
                let pause = Arc::new(AtomicBool::new(false));
                *self.active.lock().expect("active upload lock") = Some(Active {
                    key: key.clone(),
                    copying: !row.ready,
                    cancel: cancel.clone(),
                    pause: pause.clone(),
                });
                self.listener.changed();
                let sent = self.send(row, &cancel, &pause).await;
                *self.active.lock().expect("active upload lock") = None;
                match sent {
                    Sent::Done => {}
                    Sent::Problem(problem) => {
                        let _ = self.store.set_problem(&key, Some(&problem));
                    }
                    Sent::Stopped => stopped = true,
                    Sent::Offline => offline = true,
                    Sent::SessionEnded => ended = true,
                }
                self.listener.changed();
                if stopped || offline || ended {
                    break;
                }
            }
            self.offline.store(offline, Ordering::Relaxed);

            let rows = self.store.rows().unwrap_or_default();
            let failed = rows.iter().filter(|row| row.problem.is_some()).count() as u64;
            let paused = rows
                .iter()
                .filter(|row| row.paused && row.problem.is_none())
                .count() as u64;
            let mut runner = self.runner.lock().expect("upload runner lock");
            if std::mem::take(&mut runner.again) && !self.wiped.load(Ordering::Relaxed) {
                continue;
            }
            runner.last = QueueSummary {
                remaining: rows.len() as u64 - failed - paused,
                failed,
                paused,
                offline,
                stopped,
            };
            runner.session_ended = ended;
            self.running.send_replace(false);
            drop(runner);
            self.listener.changed();
            return;
        }
    }

    async fn send(&self, mut row: Row, cancel: &AtomicBool, pause: &AtomicBool) -> Sent {
        let copy = self.copy_of(&row.key);
        if !row.ready {
            let Some(source) = row.source.clone() else {
                return Sent::Done;
            };
            let size = match self.make_copy(&source, &copy).await {
                Ok(size) => size,
                Err(err) => return Sent::Problem(message_of(&err)),
            };
            match self.store.mark_ready(&row.key, None, size) {
                Ok(true) => {}
                Ok(false) | Err(_) => {
                    let _ = tokio::fs::remove_file(&copy).await;
                    return Sent::Done;
                }
            }
            self.files.release(source);
            row.ready = true;
            row.size = size;
            if let Some(active) = self.active.lock().expect("active upload lock").as_mut() {
                active.copying = false;
            }
            self.listener.changed();
        }
        if !copy.exists() {
            let _ = self.store.lost(&row.key, COPY_GONE);
            return Sent::Done;
        }

        let mut session = match self.session(&row).await {
            Ok(session) => session,
            Err(err) => return self.failed(&err),
        };
        session.chunk_size = session.chunk_size.min(MAX_CHUNK_BYTES);
        match self.store.set_session(&row.key, session.id, session.offset) {
            Ok(true) => {}
            Ok(false) | Err(_) => {
                let _ = self.client.cancel_upload(session.id).await;
                let _ = tokio::fs::remove_file(&copy).await;
                return Sent::Done;
            }
        }
        self.listener.changed();

        let read_failed = AtomicBool::new(false);
        let stored = self
            .client
            .continue_upload(
                session,
                row.size,
                |offset, len| {
                    let halted = cancel.load(Ordering::Relaxed)
                        || pause.load(Ordering::Relaxed)
                        || self.stop.load(Ordering::Relaxed);
                    let (copy, read_failed) = (&copy, &read_failed);
                    async move {
                        if halted {
                            return Err(io::Error::other("the upload was stopped"));
                        }
                        let chunk = sync_core::read_range(copy, offset, len).await;
                        if chunk.is_err() {
                            read_failed.store(true, Ordering::Relaxed);
                        }
                        chunk
                    }
                },
                |done| {
                    self.offline.store(false, Ordering::Relaxed);
                    let _ = self.store.set_done(&row.key, done);
                    self.listener.changed();
                },
            )
            .await;

        if cancel.load(Ordering::Relaxed) {
            if stored.is_err() {
                let _ = self.client.cancel_upload(session.id).await;
            }
            let _ = tokio::fs::remove_file(&copy).await;
            return Sent::Done;
        }
        match stored {
            Ok(_) => {
                let _ = self.store.remove(&row.key);
                let _ = tokio::fs::remove_file(&copy).await;
                Sent::Done
            }
            Err(_) if read_failed.load(Ordering::Relaxed) => {
                let _ = self.store.lost(&row.key, COPY_GONE);
                let _ = self.client.cancel_upload(session.id).await;
                Sent::Done
            }
            Err(_) if pause.load(Ordering::Relaxed) || self.stop.load(Ordering::Relaxed) => {
                Sent::Stopped
            }
            Err(err) => self.failed(&err),
        }
    }

    fn failed(&self, err: &ApiError) -> Sent {
        if *err == ApiError::Unauthorized {
            Sent::SessionEnded
        } else if err.is_unreachable() {
            Sent::Offline
        } else if matches!(
            err,
            ApiError::Api {
                code: ErrorCode::NotFound,
                ..
            }
        ) {
            Sent::Problem(FOLDER_GONE.to_owned())
        } else {
            Sent::Problem(message_of(&CoreError::from(err.clone())))
        }
    }

    async fn session(&self, row: &Row) -> Result<UploadSession, ApiError> {
        if let Some(saved) = row.session {
            match self.client.upload_status(saved).await {
                Ok(status) => return Ok(status),
                Err(err) if err.is_transient() || err == ApiError::Unauthorized => return Err(err),
                Err(_) => {}
            }
        }
        let parent = row.parent.as_deref().and_then(|id| parse_id(id).ok());
        self.client
            .create_upload(&CreateUpload {
                parent_id: parent,
                name: row.name.clone(),
                size: row.size,
                modified_at: None,
                mime: row.mime.clone(),
                node_id: None,
                keep_both: false,
                version_of: None,
                auto_upload: false,
                transfer_item_id: None,
            })
            .await
    }

    async fn make_copy(&self, source: &str, copy: &std::path::Path) -> Result<u64, CoreError> {
        let part = copy.with_extension("part");
        let files = self.files.clone();
        let (source, dest) = (source.to_owned(), part.to_string_lossy().into_owned());
        let copied = tokio::task::spawn_blocking(move || files.copy_file(source, dest))
            .await
            .unwrap_or_else(|err| std::panic::resume_unwind(err.into_panic()));
        let finished = match copied {
            Ok(()) => tokio::fs::rename(&part, copy).await.map_err(file_error),
            Err(err) => Err(err),
        };
        if let Err(err) = finished {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(err);
        }
        Ok(tokio::fs::metadata(copy).await.map_err(file_error)?.len())
    }
}

fn storage_error(err: rusqlite::Error) -> CoreError {
    CoreError::Failed {
        code: "storage".to_owned(),
        detail: err.to_string(),
    }
}

fn file_error(err: io::Error) -> CoreError {
    CoreError::Failed {
        code: "file".to_owned(),
        detail: format!("the file can't be read: {err}"),
    }
}

fn message_of(err: &CoreError) -> String {
    let message = match err {
        CoreError::Unreachable { .. } => "could not reach the server".to_owned(),
        CoreError::Failed { detail, .. } => detail.clone(),
        other => other.to_string(),
    };
    let mut letters = message.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => message,
    }
}
