mod plan;
mod run;
mod store;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use api_client::Client;
use uuid::Uuid;

use self::run::{Backoff, Pass, storage_error};
use self::store::{SourceRow, Store};
use crate::{CoreClient, CoreError, off_ui_thread, parse_id};

const KIND_FOLDER: &str = "folder";
const KIND_PHOTOS: &str = "photos";

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SourceKind {
    Folder,
    Photos,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LocalItem {
    pub key: String,
    pub relative_dir: String,
    pub name: String,
    pub size: u64,
    pub modified_at: SystemTime,
    pub mime: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LocalChanges {
    pub items: Vec<LocalItem>,
    pub token: String,
}

#[uniffi::export(with_foreign)]
pub trait LocalSources: Send + Sync {
    fn list(&self, kind: SourceKind, handle: String) -> Result<Vec<LocalItem>, CoreError>;
    fn change_token(&self, kind: SourceKind, handle: String) -> Result<Option<String>, CoreError>;
    fn changes_since(
        &self,
        kind: SourceKind,
        handle: String,
        token: String,
    ) -> Result<Option<LocalChanges>, CoreError>;
    fn stat(
        &self,
        kind: SourceKind,
        handle: String,
        key: String,
    ) -> Result<Option<LocalItem>, CoreError>;
    fn read(
        &self,
        kind: SourceKind,
        handle: String,
        key: String,
        offset: u64,
        len: u64,
    ) -> Result<Vec<u8>, CoreError>;
}

#[uniffi::export(with_foreign)]
pub trait AutoUploadListener: Send + Sync {
    fn changed(&self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct SyncSettings {
    pub wifi_only: bool,
    pub background: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UploadSource {
    pub id: String,
    pub kind: SourceKind,
    pub handle: String,
    pub label: String,
    pub target_id: Option<String>,
    pub target_label: String,
    pub problem: Option<String>,
    pub last_synced_at: Option<SystemTime>,
    pub pending: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CurrentUpload {
    pub source_id: String,
    pub name: String,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct PassSummary {
    pub uploaded: u64,
    pub pending: u64,
    pub failed: u64,
    pub last_error: Option<String>,
    pub outage: bool,
    pub stopped: bool,
    pub busy: bool,
}

#[derive(uniffi::Object)]
pub struct AutoUpload {
    client: Client,
    store: Arc<Store>,
    local: Arc<dyn LocalSources>,
    listener: Arc<dyn AutoUploadListener>,
    stop: Arc<AtomicBool>,
    running: Arc<tokio::sync::Mutex<()>>,
    backoff: Arc<Mutex<Backoff>>,
    pending: Arc<Mutex<HashMap<String, u64>>>,
    errors: Arc<Mutex<HashMap<String, String>>>,
    current: Arc<Mutex<Option<CurrentUpload>>>,
}

#[uniffi::export]
impl AutoUpload {
    #[uniffi::constructor]
    pub fn open(
        client: Arc<CoreClient>,
        data_dir: String,
        local: Arc<dyn LocalSources>,
        listener: Arc<dyn AutoUploadListener>,
    ) -> Result<Arc<Self>, CoreError> {
        let user = client.files.user().ok_or(CoreError::Unauthorized)?;
        let path = PathBuf::from(data_dir).join(format!("autoupload-{user}.db"));
        let store = Store::open(&path).map_err(storage_error)?;
        Ok(Arc::new(Self {
            client: client.inner.clone(),
            store: Arc::new(store),
            local,
            listener,
            stop: Arc::default(),
            running: Arc::default(),
            backoff: Arc::default(),
            pending: Arc::default(),
            errors: Arc::default(),
            current: Arc::default(),
        }))
    }

    pub fn current(&self) -> Option<CurrentUpload> {
        self.current.lock().expect("current upload lock").clone()
    }

    pub fn settings(&self) -> Result<SyncSettings, CoreError> {
        Ok(SyncSettings {
            wifi_only: self.store.wifi_only().map_err(storage_error)?,
            background: self.store.background().map_err(storage_error)?,
        })
    }

    pub fn set_settings(&self, settings: SyncSettings) -> Result<(), CoreError> {
        self.store
            .set_settings(settings.wifi_only, settings.background)
            .map_err(storage_error)
    }

    pub fn sources(&self) -> Result<Vec<UploadSource>, CoreError> {
        let pending = self.pending.lock().expect("pending lock");
        let errors = self.errors.lock().expect("errors lock");
        let sources = self.store.sources().map_err(storage_error)?;
        Ok(sources
            .into_iter()
            .map(|row| {
                let pending = pending.get(&row.id).copied().unwrap_or_default();
                let error = errors.get(&row.id).cloned();
                to_source(row, pending, error)
            })
            .collect())
    }

    pub fn add_source(
        &self,
        kind: SourceKind,
        handle: String,
        label: String,
        target_id: Option<String>,
        target_label: String,
        upload_existing: bool,
    ) -> Result<UploadSource, CoreError> {
        if let Some(target) = &target_id {
            parse_id(target)?;
        }
        let row = SourceRow {
            id: Uuid::new_v4().to_string(),
            kind: match kind {
                SourceKind::Folder => KIND_FOLDER,
                SourceKind::Photos => KIND_PHOTOS,
            }
            .to_owned(),
            handle,
            label,
            target: target_id,
            target_label,
            leave_out_existing: !upload_existing,
            problem: None,
            last_synced_at: None,
        };
        self.store.add_source(&row).map_err(storage_error)?;
        Ok(to_source(row, 0, None))
    }

    pub async fn remove_source(&self, id: String) -> Result<(), CoreError> {
        let client = self.client.clone();
        let store = self.store.clone();
        let running = self.running.clone();
        let stop = self.stop.clone();
        let pending = self.pending.clone();
        off_ui_thread(async move {
            stop.store(true, Ordering::Relaxed);
            let _pass = running.lock().await;
            stop.store(false, Ordering::Relaxed);
            let saved = store.saved_uploads(&id).map_err(storage_error)?;
            for upload in saved {
                let _ = client.cancel_upload(upload.id).await;
            }
            pending.lock().expect("pending lock").remove(&id);
            store.remove_source(&id).map_err(storage_error)
        })
        .await
    }

    pub fn set_source_target(
        &self,
        id: String,
        target_id: Option<String>,
        target_label: String,
    ) -> Result<(), CoreError> {
        if let Some(target) = &target_id {
            parse_id(target)?;
        }
        self.store
            .set_target(&id, target_id.as_deref(), &target_label)
            .map_err(storage_error)
    }

    pub fn set_source_handle(
        &self,
        id: String,
        handle: String,
        label: String,
    ) -> Result<(), CoreError> {
        self.store
            .set_handle(&id, &handle, &label)
            .map_err(storage_error)
    }

    pub async fn run_pass(&self, retry_now: bool) -> Result<PassSummary, CoreError> {
        let client = self.client.clone();
        let store = self.store.clone();
        let local = self.local.clone();
        let listener = self.listener.clone();
        let stop = self.stop.clone();
        let running = self.running.clone();
        let backoff = self.backoff.clone();
        let pending = self.pending.clone();
        let errors = self.errors.clone();
        let current = self.current.clone();
        off_ui_thread(async move {
            let Ok(_pass) = running.try_lock() else {
                return Ok(PassSummary {
                    busy: true,
                    ..PassSummary::default()
                });
            };
            stop.store(false, Ordering::Relaxed);
            if retry_now {
                backoff.lock().expect("backoff lock").clear();
            }
            let report = |source: &str, left: u64| {
                pending
                    .lock()
                    .expect("pending lock")
                    .insert(source.to_owned(), left);
                listener.changed();
            };
            let pass = Pass {
                client: &client,
                store: &store,
                local,
                stop,
                backoff: &backoff,
                errors: &errors,
                report: &report,
                current: &current,
                changed: &|| listener.changed(),
            };
            let summary = pass.run().await;
            listener.changed();
            summary
        })
        .await
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub async fn wipe(&self) -> Result<(), CoreError> {
        let client = self.client.clone();
        let store = self.store.clone();
        let running = self.running.clone();
        let stop = self.stop.clone();
        off_ui_thread(async move {
            stop.store(true, Ordering::Relaxed);
            let _pass = running.lock().await;
            for source in store.sources().map_err(storage_error)? {
                for upload in store.saved_uploads(&source.id).map_err(storage_error)? {
                    let _ = client.cancel_upload(upload.id).await;
                }
                store.remove_source(&source.id).map_err(storage_error)?;
            }
            store.set_settings(true, false).map_err(storage_error)?;
            Ok(())
        })
        .await
    }
}

fn to_source(row: SourceRow, pending: u64, last_error: Option<String>) -> UploadSource {
    UploadSource {
        kind: if row.kind == KIND_PHOTOS {
            SourceKind::Photos
        } else {
            SourceKind::Folder
        },
        id: row.id,
        handle: row.handle,
        label: row.label,
        target_id: row.target,
        target_label: row.target_label,
        problem: row.problem,
        last_synced_at: row.last_synced_at.map(|nanos| {
            SystemTime::UNIX_EPOCH + Duration::from_nanos(u64::try_from(nanos).unwrap_or_default())
        }),
        pending,
        last_error,
    }
}
