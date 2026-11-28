//! Files that come and go through this phone in a protected folder: picked files encrypted here
//! before they are uploaded into one, and decrypted copies of its files for a player that
//! needs a path, such as video. The copies are wiped when their folder locks, when the user
//! signs out, and at the first use in a new run of the app.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Once};

use client_core::format::sanitize_component;
use client_core::protected::ENCRYPTED_MIME;
use protocol::{CreateUpload, NodeId, NodeKind, ProtectionState};
use tokio::io::AsyncWriteExt;

use super::{
    CODE, ConversionListener, ConversionStep, Direction, Inside, LOCKED, NO_WORK_DIR, Shared,
    WORK_DIR, convert_file, enclosing, inside_of, not_stopped, state,
};
use crate::files::storage;
use crate::uploads::PickedFiles;
use crate::vault::{blocking, failed};
use crate::{CoreClient, CoreError, off_ui_thread, parse_id};

/// Where the decrypted copies are, beside the users' files.
const OPENED_DIR: &str = ".protected-opened";
const NOT_INSIDE: &str = "This folder is not inside a protected folder.";
const FROZEN: &str =
    "This folder is being unprotected: nothing can change in it until that is done.";
const NO_COPIES: &str = "This app keeps no files, so it cannot open this one here.";
/// The suffix of a copy being made; a copy without it is whole.
const PART: &str = ".part";

static SWEPT: Once = Once::new();

/// A file the user picked to upload into a protected folder.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PickedUpload {
    /// Its name, as it will show inside the folder.
    pub name: String,
    /// What [`PickedFiles::copy_file`] copies it from.
    pub source: String,
    /// Its size, or 0 when it is not known: only for the progress.
    pub size: u64,
}

#[uniffi::export]
impl CoreClient {
    /// Encrypts the picked `files` on this phone and uploads them into `parent_id`, inside an
    /// unlocked protected folder, one at a time; one with the name of a file there becomes its
    /// new version. `picked` copies each into the app's storage first, where its plain copy is
    /// deleted once encrypted. `listener` hears the progress, each file counting once copied
    /// and once uploaded, and stops it before the next file or chunk
    /// ([`CoreError::Cancelled`]); what was sent stays. Returns how many files went.
    pub async fn upload_protected(
        &self,
        parent_id: String,
        files: Vec<PickedUpload>,
        picked: Arc<dyn PickedFiles>,
        listener: Arc<dyn ConversionListener>,
    ) -> Result<u32, CoreError> {
        let parent = parse_id(&parent_id)?;
        let work = self
            .files
            .work_dir(WORK_DIR)
            .ok_or_else(|| failed(CODE, NO_WORK_DIR.to_owned()))?;
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let inside = adding_inside(&inner, &protection, parent).await?;
            let bytes = files.iter().map(|file| file.size).sum();
            listener.planned(count(files.len()), bytes);
            let upload = Upload {
                inner: &inner,
                inside: &inside,
                parent,
                work: &work,
                picked: picked.clone(),
                listener: listener.as_ref(),
                moved: AtomicU64::new(0),
            };
            let mut sent = 0;
            for (index, file) in files.iter().enumerate() {
                not_stopped(listener.as_ref())?;
                upload.send(file, count(index + 1)).await?;
                picked.release(file.source.clone());
                sent += 1;
            }
            Ok(sent)
        })
        .await
    }

    /// A decrypted copy of the file `id`, for a player that reads a path; `None` when the file
    /// is in no protected folder, so that it streams from the server instead. Refused while
    /// its folder is locked. `listener` hears the download, as one file of the encrypted size,
    /// and stops it ([`CoreError::Cancelled`]). The copy stays until the folder locks.
    pub async fn decrypted_copy(
        &self,
        id: String,
        listener: Arc<dyn ConversionListener>,
    ) -> Result<Option<String>, CoreError> {
        let id = parse_id(&id)?;
        let opened = self.files.work_dir(OPENED_DIR);
        let inner = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            if !super::any(&inner, &protection).await? {
                return Ok(None);
            }
            let node = inner.get(id).await?;
            let Some(inside) = inside_of(&inner, &protection, &node).await? else {
                return Ok(None);
            };
            let opened = opened.ok_or_else(|| failed(CODE, NO_COPIES.to_owned()))?;
            SWEPT.call_once(|| {
                let _ = std::fs::remove_dir_all(&opened);
            });
            let node = inside.open_node(node);
            let dir = opened
                .join(inside.root.to_string())
                .join(format!("{}-{}", node.id, node.version));
            let path = dir.join(sanitize_component(&node.name));
            if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
                tokio::fs::create_dir_all(&dir).await.map_err(storage)?;
                let made = decrypt_into(&inner, &inside, &node, &path, listener.as_ref()).await;
                if made.is_err() {
                    let _ = tokio::fs::remove_dir_all(&dir).await;
                }
                made?;
            }
            Ok(Some(path.to_string_lossy().into_owned()))
        })
        .await
    }
}

impl CoreClient {
    /// Deletes the decrypted copies of the folder `root`, or of every folder.
    pub(crate) fn forget_opened(&self, root: Option<NodeId>) {
        let Some(opened) = self.files.work_dir(OPENED_DIR) else {
            return;
        };
        let _ = std::fs::remove_dir_all(match root {
            Some(root) => opened.join(root.to_string()),
            None => opened,
        });
    }
}

/// The keys for adding to `parent`, which is inside an unlocked protected folder that is not
/// being unprotected.
async fn adding_inside(
    inner: &api_client::Client,
    protection: &Shared,
    parent: NodeId,
) -> Result<Inside, CoreError> {
    adding_to(inner, protection, Some(parent))
        .await?
        .ok_or_else(|| failed(CODE, NOT_INSIDE.to_owned()))
}

/// The keys for adding to `parent`, or Home when `None`: `Ok(None)` outside every protected
/// folder, refused inside one that is locked or being unprotected.
pub(crate) async fn adding_to(
    inner: &api_client::Client,
    protection: &Shared,
    parent: Option<NodeId>,
) -> Result<Option<Inside>, CoreError> {
    let Some(parent) = parent else {
        return Ok(None);
    };
    // Saves looking up the folder's place when there is no protected folder at all.
    if !super::any(inner, protection).await? {
        return Ok(None);
    }
    let Some(folder) = enclosing(inner, protection, parent).await? else {
        return Ok(None);
    };
    if folder.state == ProtectionState::Unprotecting {
        return Err(failed(CODE, FROZEN.to_owned()));
    }
    state(protection)
        .inside(folder.node_id)
        .map(Some)
        .ok_or_else(|| failed(CODE, LOCKED.to_owned()))
}

/// Picked files on their way into a protected folder.
struct Upload<'a> {
    inner: &'a api_client::Client,
    inside: &'a Inside,
    parent: NodeId,
    work: &'a Path,
    picked: Arc<dyn PickedFiles>,
    listener: &'a dyn ConversionListener,
    /// The bytes copied and uploaded so far.
    moved: AtomicU64,
}

impl Upload<'_> {
    fn add(&self, bytes: u64) {
        let total = self.moved.fetch_add(bytes, Ordering::Relaxed) + bytes;
        self.listener.moved(total);
    }

    /// Copies `file`, the `index`th, here, encrypts it and uploads the encrypted form.
    async fn send(&self, file: &PickedUpload, index: u32) -> Result<(), CoreError> {
        // Sealed first: a name too long to seal is refused before any copying.
        let name = self.inside.seal(self.parent, NodeKind::File, &file.name)?;
        tokio::fs::create_dir_all(self.work)
            .await
            .map_err(storage)?;
        let plain = self.work.join(uuid::Uuid::new_v4().to_string());
        let sealed = self.work.join(uuid::Uuid::new_v4().to_string());
        let result = async {
            self.listener
                .file(file.name.clone(), index, ConversionStep::Converting);
            copy_picked(self.picked.clone(), &file.source, &plain).await?;
            let copied = tokio::fs::metadata(&plain).await.map_err(storage)?.len();
            self.add(copied);
            not_stopped(self.listener)?;
            let size =
                convert_file(self.inside.clone(), Direction::Protect, &plain, &sealed).await?;
            let _ = tokio::fs::remove_file(&plain).await;
            not_stopped(self.listener)?;
            self.listener
                .file(file.name.clone(), index, ConversionStep::Uploading);
            let request = CreateUpload {
                parent_id: Some(self.parent),
                name,
                size,
                modified_at: None,
                mime: Some(ENCRYPTED_MIME.to_owned()),
                node_id: None,
                keep_both: false,
                version_of: None,
                auto_upload: false,
                transfer_item_id: None,
            };
            let told = AtomicU64::new(0);
            crate::provider::send_path(self.inner, &sealed, request, |done| {
                let before = told.swap(done, Ordering::Relaxed);
                self.add(done.saturating_sub(before));
            })
            .await?;
            Ok(())
        }
        .await;
        let _ = tokio::fs::remove_file(&plain).await;
        let _ = tokio::fs::remove_file(&sealed).await;
        result
    }
}

/// Copies the picked file `source` to `dest` through the app, which may block.
async fn copy_picked(
    picked: Arc<dyn PickedFiles>,
    source: &str,
    dest: &Path,
) -> Result<(), CoreError> {
    let (source, dest) = (source.to_owned(), dest.to_string_lossy().into_owned());
    blocking(move || picked.copy_file(source, dest)).await
}

/// Downloads `node` of the folder `inside` is for and decrypts it into `path`, whole or not
/// at all.
async fn decrypt_into(
    inner: &api_client::Client,
    inside: &Inside,
    node: &protocol::Node,
    path: &Path,
    listener: &dyn ConversionListener,
) -> Result<(), CoreError> {
    let size = u64::try_from(node.size).unwrap_or(0);
    listener.planned(1, size);
    listener.file(node.name.clone(), 1, ConversionStep::Downloading);
    let sealed = with_suffix(path, ".sealed");
    let part = with_suffix(path, PART);
    let mut response = inner.download(node.id).await?;
    let mut out = tokio::fs::File::create(&sealed).await.map_err(storage)?;
    let mut moved = 0;
    while let Some(chunk) = response.chunk().await.map_err(crate::viewers::transport)? {
        not_stopped(listener)?;
        out.write_all(&chunk).await.map_err(storage)?;
        moved += u64::try_from(chunk.len()).unwrap_or(0);
        listener.moved(moved);
    }
    out.flush().await.map_err(storage)?;
    drop(out);
    listener.file(node.name.clone(), 1, ConversionStep::Converting);
    convert_file(inside.clone(), Direction::Unprotect, &sealed, &part).await?;
    let _ = tokio::fs::remove_file(&sealed).await;
    tokio::fs::rename(&part, path).await.map_err(storage)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    use client_core::protected::open_name;
    use vault_core::content;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    use super::super::tests::{
        FILE, PASSWORD, ROOT, mount_listing, protected_server, root, sealed,
    };
    use super::*;
    use crate::tests::{node, signed_in};

    const UPLOAD_ID: &str = "00000000-0000-0000-0000-0000000000ee";
    const SCAN: &[u8] = b"a scanned page";

    /// A picked file with `SCAN` in it, remembering what was released.
    #[derive(Default)]
    struct Picked(Mutex<Vec<String>>);

    impl PickedFiles for Picked {
        fn copy_file(&self, _source: String, dest: String) -> Result<(), CoreError> {
            std::fs::write(dest, SCAN).map_err(storage)
        }

        fn release(&self, source: String) {
            self.0.lock().unwrap().push(source);
        }
    }

    #[derive(Default)]
    struct Heard {
        stop: AtomicBool,
        steps: Mutex<Vec<ConversionStep>>,
    }

    impl ConversionListener for Heard {
        fn planned(&self, _files: u32, _bytes: u64) {}

        fn file(&self, _name: String, _index: u32, step: ConversionStep) {
            self.steps.lock().unwrap().push(step);
        }

        fn moved(&self, _bytes: u64) {}

        fn stopped(&self) -> bool {
            self.stop.load(Ordering::Relaxed)
        }
    }

    async fn mount_upload(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path(protocol::paths::UPLOADS))
            .respond_with(|request: &Request| {
                let body: serde_json::Value = request.body_json().unwrap();
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": UPLOAD_ID, "offset": 0, "size": body["size"], "chunk_size": 1_048_576,
                }))
            })
            .mount(server)
            .await;
        Mock::given(method("PATCH"))
            .and(path(format!("{}/{UPLOAD_ID}", protocol::paths::UPLOADS)))
            .respond_with(|request: &Request| {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "offset": request.body.len(), "node": node("x", "file", 1),
                }))
            })
            .mount(server)
            .await;
    }

    fn scan() -> Vec<PickedUpload> {
        vec![PickedUpload {
            name: "scan.pdf".into(),
            source: "content://scan".into(),
            size: 14,
        }]
    }

    /// The upload requests the server received, of `verb`.
    async fn sent(server: &MockServer, verb: wiremock::http::Method) -> Vec<Request> {
        server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|request| {
                request.method == verb && request.url.path().starts_with(protocol::paths::UPLOADS)
            })
            .collect()
    }

    #[tokio::test]
    async fn a_picked_file_goes_up_encrypted_under_a_sealed_name() {
        let (server, new) = protected_server().await;
        mount_upload(&server).await;
        let client = signed_in(&server).await;
        let picked = Arc::new(Picked::default());
        let heard = Arc::new(Heard::default());
        let upload = || client.upload_protected(ROOT.into(), scan(), picked.clone(), heard.clone());

        let locked = upload().await.unwrap_err();
        client
            .unlock_with_password(ROOT.into(), PASSWORD.into())
            .await
            .unwrap();
        let count = upload().await.unwrap();

        assert_eq!(locked.to_string(), LOCKED);
        assert_eq!(count, 1);
        let created: serde_json::Value = sent(&server, wiremock::http::Method::POST).await[0]
            .body_json()
            .unwrap();
        assert_eq!(created["mime"], ENCRYPTED_MIME);
        let mut probe: protocol::Node = serde_json::from_value(node("x", "file", 0)).unwrap();
        probe.parent_id = Some(root());
        probe.name = created["name"].as_str().unwrap().to_owned();
        assert_eq!(open_name(&new.keys, &probe).as_deref(), Some("scan.pdf"));
        let body = sent(&server, wiremock::http::Method::PATCH).await[0]
            .body
            .clone();
        assert_ne!(body, SCAN);
        let mut plain = Vec::new();
        std::io::Read::read_to_end(
            &mut content::decrypt(new.keys.identity(), body.as_slice()).unwrap(),
            &mut plain,
        )
        .unwrap();
        assert_eq!(plain, SCAN);
        assert_eq!(*picked.0.lock().unwrap(), ["content://scan"]);
        assert_eq!(
            *heard.steps.lock().unwrap(),
            [ConversionStep::Converting, ConversionStep::Uploading]
        );
    }

    #[tokio::test]
    async fn a_new_text_file_inside_goes_up_sealed_and_encrypted() {
        let (server, new) = protected_server().await;
        mount_listing(
            &server,
            vec![sealed(&new.keys, FILE, NodeKind::File, "taken.txt")],
        )
        .await;
        mount_upload(&server).await;
        let client = signed_in(&server).await;
        let create = |name: &str| client.create_text_file(Some(ROOT.into()), name.into());

        let locked = create("notes.txt").await.unwrap_err();
        client
            .unlock_with_password(ROOT.into(), PASSWORD.into())
            .await
            .unwrap();
        let taken = create("taken.txt").await.unwrap_err();
        let entry = create("notes.txt").await.unwrap();

        assert_eq!(locked.to_string(), LOCKED);
        assert!(
            matches!(&taken, CoreError::Failed { code, .. } if code == "name-taken"),
            "{taken:?}"
        );
        assert_eq!(entry.name, "notes.txt");
        assert_eq!(entry.mime, "text/plain");
        let created = sent(&server, wiremock::http::Method::POST).await;
        assert_eq!(created.len(), 1);
        let created: serde_json::Value = created[0].body_json().unwrap();
        assert_eq!(created["mime"], ENCRYPTED_MIME);
        let mut probe: protocol::Node = serde_json::from_value(node("x", "file", 0)).unwrap();
        probe.parent_id = Some(root());
        probe.name = created["name"].as_str().unwrap().to_owned();
        assert_eq!(open_name(&new.keys, &probe).as_deref(), Some("notes.txt"));
        let body = sent(&server, wiremock::http::Method::PATCH).await[0]
            .body
            .clone();
        let mut plain = Vec::new();
        std::io::Read::read_to_end(
            &mut content::decrypt(new.keys.identity(), body.as_slice()).unwrap(),
            &mut plain,
        )
        .unwrap();
        assert!(plain.is_empty());
    }

    #[tokio::test]
    async fn a_stopped_upload_sends_nothing() {
        let (server, _) = protected_server().await;
        mount_upload(&server).await;
        let client = signed_in(&server).await;
        client
            .unlock_with_password(ROOT.into(), PASSWORD.into())
            .await
            .unwrap();
        let heard = Arc::new(Heard::default());
        heard.stop.store(true, Ordering::Relaxed);

        let stopped = client
            .upload_protected(ROOT.into(), scan(), Arc::new(Picked::default()), heard)
            .await
            .unwrap_err();

        assert!(matches!(stopped, CoreError::Cancelled), "{stopped:?}");
        assert!(sent(&server, wiremock::http::Method::POST).await.is_empty());
    }

    #[tokio::test]
    async fn a_video_inside_is_decrypted_to_a_copy_that_goes_when_the_folder_locks() {
        const PLAIN: &str = "00000000-0000-0000-0000-0000000000c3";
        let (server, new) = protected_server().await;
        let clip = sealed(&new.keys, FILE, NodeKind::File, "clip.mp4");
        let mut outside = node("other.mp4", "file", 3);
        outside["id"] = PLAIN.into();
        for (id, json) in [(FILE, clip), (PLAIN, outside)] {
            Mock::given(method("GET"))
                .and(path(protocol::paths::node(id.parse().unwrap())))
                .respond_with(ResponseTemplate::new(200).set_body_json(json))
                .mount(&server)
                .await;
        }
        let encrypted = content::encrypt_bytes(&new.keys.recipient(), b"frames").unwrap();
        Mock::given(method("GET"))
            .and(path(protocol::paths::file_content(FILE.parse().unwrap())))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(encrypted))
            .mount(&server)
            .await;
        let client = signed_in(&server).await;
        let heard = Arc::new(Heard::default());
        client
            .unlock_with_password(ROOT.into(), PASSWORD.into())
            .await
            .unwrap();

        let copy = client
            .decrypted_copy(FILE.into(), heard.clone())
            .await
            .unwrap()
            .expect("a copy");
        let streamed = client
            .decrypted_copy(PLAIN.into(), heard.clone())
            .await
            .unwrap();
        let played = std::fs::read(&copy).unwrap();
        client.lock_folder(ROOT.into()).unwrap();

        assert!(copy.ends_with("clip.mp4"), "{copy}");
        assert_eq!(played, b"frames");
        assert_eq!(streamed, None);
        assert!(!Path::new(&copy).exists());
        let locked = client.decrypted_copy(FILE.into(), heard).await.unwrap_err();
        assert_eq!(locked.to_string(), LOCKED);
    }
}
