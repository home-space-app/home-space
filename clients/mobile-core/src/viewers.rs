//! The built-in viewers of [`client_core::viewers`] for the apps, reading the content the text,
//! image and PDF viewers show, saving text, listing the images the image viewer steps through,
//! and the URLs the video player streams from.

use std::sync::{LazyLock, PoisonError, RwLock};

use client_core::protected::ENCRYPTED_MIME;
use client_core::{
    gallery,
    listing::Sort,
    text::{LineEnding, TextDoc},
    viewers::{self, Editing, Viewers},
};
use protocol::{CreateUpload, Node, NodeKind, TicketRequest};

use crate::{CoreClient, CoreError, Entry, files, off_ui_thread, parse_id, protected};

/// The viewers of the app: the shared ones and video, which the phone's player plays, plus the
/// types the phone decodes, which the app adds with [`add_viewer_types`] when it starts.
/// The code of [`CoreClient::create_text_file`]'s refusal of a name that is taken.
const NAME_TAKEN: &str = "name-taken";

static VIEWERS: LazyLock<RwLock<Viewers>> =
    LazyLock::new(|| RwLock::new(Viewers::shared().with_video()));

/// Which built-in viewer shows a file; the apps have one screen for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ViewerKind {
    Text,
    Image,
    /// Shown with the platform's PDF renderer.
    Pdf,
    /// Played with the platform's player, from [`CoreClient::stream_url`].
    Video,
}

impl From<viewers::ViewerKind> for ViewerKind {
    fn from(kind: viewers::ViewerKind) -> Self {
        match kind {
            viewers::ViewerKind::Text => Self::Text,
            viewers::ViewerKind::Image => Self::Image,
            viewers::ViewerKind::Pdf => Self::Pdf,
            viewers::ViewerKind::Video => Self::Video,
        }
    }
}

impl From<ViewerKind> for viewers::ViewerKind {
    fn from(kind: ViewerKind) -> Self {
        match kind {
            ViewerKind::Text => Self::Text,
            ViewerKind::Image => Self::Image,
            ViewerKind::Pdf => Self::Pdf,
            ViewerKind::Video => Self::Video,
        }
    }
}

/// The built-in viewer for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ViewerInfo {
    pub kind: ViewerKind,
    /// Whether the viewer offers Edit.
    pub editable: bool,
}

/// How a text file is written, so saving it keeps that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct TextFormat {
    pub crlf: bool,
    pub bom: bool,
}

/// A text file to show in the text viewer.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TextFile {
    /// The file as it was when its content was read.
    pub entry: Entry,
    /// The content, with `\n` line breaks.
    pub text: String,
    /// False for content that is not UTF-8, which is shown with replacement characters.
    pub editable: bool,
    pub format: TextFormat,
}

/// An image file to show in the image viewer.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ImageFile {
    /// The file as it was when its content was read.
    pub entry: Entry,
    /// The encoded picture, as stored.
    pub bytes: Vec<u8>,
}

/// A PDF file to show in the PDF viewer.
#[derive(Debug, Clone, uniffi::Record)]
pub struct PdfFile {
    /// The file as it was when its content was read.
    pub entry: Entry,
    /// The document, as stored.
    pub bytes: Vec<u8>,
}

/// The files of a folder the image viewer steps through.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Gallery {
    /// The files, in the order the folder lists them.
    pub entries: Vec<Entry>,
    /// Where the file asked for is in `entries`; `None` when it is not there.
    pub index: Option<u32>,
}

/// Shows files of `types` in the viewer of `kind` too, for types the phone can decode beyond
/// the ones every client shows (e.g. `image/heic`). Applies to every client of the app.
#[uniffi::export]
pub fn add_viewer_types(kind: ViewerKind, types: Vec<String>) {
    let mut viewers = VIEWERS.write().unwrap_or_else(PoisonError::into_inner);
    *viewers = viewers.clone().with_types(kind.into(), types);
}

/// The built-in viewer for a file of type `mime` that is `size` bytes, if it has one.
#[uniffi::export]
pub fn viewer_for(mime: String, size: i64) -> Option<ViewerInfo> {
    app_viewers()
        .viewer_for(&mime, size)
        .map(|viewer| ViewerInfo {
            kind: viewer.kind.into(),
            editable: viewer.is_editable(),
        })
}

pub(crate) fn app_viewers() -> Viewers {
    VIEWERS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

#[uniffi::export]
impl CoreClient {
    /// The current content of text file `id`, from the offline copy when it is that version and
    /// otherwise from the server. Reading it does not keep the file on the phone.
    pub async fn read_text(&self, id: String) -> Result<TextFile, CoreError> {
        let (node, bytes) = self.read_content(&id).await?;
        Ok(text_file(node, &bytes))
    }

    /// The current content of image file `id`, read like [`CoreClient::read_text`].
    pub async fn read_image(&self, id: String) -> Result<ImageFile, CoreError> {
        let (node, bytes) = self.read_content(&id).await?;
        Ok(ImageFile {
            entry: Entry::from(node),
            bytes,
        })
    }

    /// The current content of PDF file `id`, read like [`CoreClient::read_text`].
    pub async fn read_pdf(&self, id: String) -> Result<PdfFile, CoreError> {
        let (node, bytes) = self.read_content(&id).await?;
        Ok(PdfFile {
            entry: Entry::from(node),
            bytes,
        })
    }

    /// A URL the video player can stream file `id` from, in as many range requests as it needs,
    /// for an hour. When the player fails after that, it asks for a new URL and resumes.
    pub async fn stream_url(&self, id: String) -> Result<String, CoreError> {
        let id = parse_id(&id)?;
        let client = self.inner.clone();
        off_ui_thread(async move {
            let ticket = client
                .stream_ticket(&TicketRequest::Stream { node_id: id })
                .await?;
            Ok(client.download_url(id, &ticket.ticket))
        })
        .await
    }

    /// The files of the folder holding file `id` that its viewer steps through, by name. Empty
    /// when its viewer does not step between files.
    pub async fn gallery(&self, id: String) -> Result<Gallery, CoreError> {
        let id = parse_id(&id)?;
        let client = self.inner.clone();
        let lost_and_found = *self.lost_and_found.lock().expect("lost and found lock");
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let node = client.get(id).await?;
            let listing = match (node.parent_id, lost_and_found) {
                (None, Some(found)) => client.list_home(found).await,
                (parent, _) => client.list(parent).await,
            }?;
            let (node, listing) = match protected::inside_of(&client, &protection, &node).await? {
                Some(inside) => (inside.open_node(node), inside.open_listing(listing)),
                None => (node, listing),
            };
            Ok(gallery_of(&app_viewers(), &listing, &node))
        })
        .await
    }

    /// Stores `text` as the content of file `id`, written in `format`. The previous content
    /// becomes a version of the file; the returned entry is the new current one.
    pub async fn save_text(
        &self,
        id: String,
        text: String,
        format: TextFormat,
    ) -> Result<Entry, CoreError> {
        let id = parse_id(&id)?;
        let client = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let bytes = doc_for(format).encode(&text);
            let inside = if protected::any(&client, &protection).await? {
                let node = client.get(id).await?;
                protected::inside_of(&client, &protection, &node).await?
            } else {
                None
            };
            match inside {
                Some(inside) => {
                    let sealed = inside.encrypt(&bytes)?;
                    let node = client.replace_with_bytes(id, None, sealed).await?;
                    Ok(Entry::from(inside.open_node(node)))
                }
                None => {
                    let node = client.replace_with_bytes(id, None, bytes).await?;
                    Ok(Entry::from(node))
                }
            }
        })
        .await
    }

    /// Creates an empty file called `name` in `parent_id`, or Home when `None`, for the text
    /// editor to fill, and returns it. Refused when the folder has a file of that name already,
    /// which would otherwise get an empty new version. Inside a protected folder it is encrypted
    /// like any file added there.
    pub async fn create_text_file(
        &self,
        parent_id: Option<String>,
        name: String,
    ) -> Result<Entry, CoreError> {
        let parent = parent_id.as_deref().map(parse_id).transpose()?;
        let client = self.inner.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let inside = protected::adding_to(&client, &protection, parent).await?;
            let listing = client.list(parent).await?;
            let listing = match &inside {
                Some(inside) => inside.open_listing(listing),
                None => listing,
            };
            if listing
                .iter()
                .any(|node| node.kind == NodeKind::File && node.name == name)
            {
                return Err(CoreError::Failed {
                    code: NAME_TAKEN.to_owned(),
                    detail: format!("A file named “{name}” is already here."),
                });
            }
            let (sent, bytes, mime) = match inside.as_ref().zip(parent) {
                Some((inside, parent)) => (
                    inside.seal(parent, NodeKind::File, &name)?,
                    inside.encrypt(&[])?,
                    Some(ENCRYPTED_MIME.to_owned()),
                ),
                // The server tells the type from the name.
                None => (name.clone(), Vec::new(), None),
            };
            let request = CreateUpload {
                parent_id: parent,
                name: sent,
                size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                modified_at: None,
                mime,
                node_id: None,
                keep_both: false,
                version_of: None,
                auto_upload: false,
                transfer_item_id: None,
            };
            let node = client.upload_bytes(&request, &bytes).await?;
            Ok(Entry::from(protected::Named(node, name).into_node()))
        })
        .await
    }
}

impl CoreClient {
    /// The current content of file `id`, from the offline copy when it is that version and
    /// otherwise from the server, refused when it has no viewer or is over the viewer's limit.
    async fn read_content(&self, id: &str) -> Result<(Node, Vec<u8>), CoreError> {
        let id = parse_id(id)?;
        let client = self.inner.clone();
        let local = self.files.clone();
        let protection = self.protection.clone();
        off_ui_thread(async move {
            let node = client.get(id).await?;
            // Inside a protected folder: the name and type open, and the content is decrypted.
            if let Some(inside) = protected::inside_of(&client, &protection, &node).await? {
                let node = inside.open_node(node);
                let limit = app_viewers()
                    .viewer_for_node(&node)
                    .map(|viewer| viewer.max_bytes)
                    .ok_or_else(|| no_viewer(&node))?;
                let sealed = client
                    .download(id)
                    .await?
                    .bytes()
                    .await
                    .map_err(transport)?;
                let bytes = inside.decrypt(&sealed)?;
                return if u64::try_from(bytes.len()).is_ok_and(|len| len <= limit) {
                    Ok((node, bytes))
                } else {
                    Err(too_large(&node))
                };
            }
            let limit = app_viewers()
                .viewer_for_node(&node)
                .map(|viewer| viewer.max_bytes)
                .ok_or_else(|| no_viewer(&node))?;
            let copy = match local.offline(&client).await {
                Ok(offline) => offline
                    .store
                    .base(id)
                    .ok()
                    .flatten()
                    .filter(|base| {
                        base.sha256 == node.sha256 && !base.is_edited() && base.path.is_file()
                    })
                    .map(|base| base.path),
                Err(_) => None,
            };
            let bytes = match copy {
                Some(path) => tokio::fs::read(&path).await.map_err(files::storage)?,
                None => client
                    .download(id)
                    .await?
                    .bytes()
                    .await
                    .map_err(transport)?
                    .to_vec(),
            };
            if u64::try_from(bytes.len()).is_ok_and(|len| len <= limit) {
                Ok((node, bytes))
            } else {
                Err(too_large(&node))
            }
        })
        .await
    }
}

fn gallery_of(viewers: &Viewers, listing: &[Node], node: &Node) -> Gallery {
    match gallery::Gallery::new(viewers, listing, node, Sort::default()) {
        Some(found) => Gallery {
            index: found
                .position()
                .and_then(|(position, _)| u32::try_from(position - 1).ok()),
            entries: found.nodes().iter().cloned().map(Entry::from).collect(),
        },
        None => Gallery {
            entries: Vec::new(),
            index: None,
        },
    }
}

fn text_file(node: Node, bytes: &[u8]) -> TextFile {
    let doc = TextDoc::decode(bytes);
    TextFile {
        editable: doc.is_editable(),
        format: TextFormat {
            crlf: doc.line_ending == LineEnding::CrLf,
            bom: doc.bom,
        },
        text: doc.text,
        entry: Entry::from(node),
    }
}

fn doc_for(format: TextFormat) -> TextDoc {
    TextDoc {
        text: String::new(),
        line_ending: if format.crlf {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        },
        bom: format.bom,
        editing: Editing::Editable,
    }
}

fn no_viewer(node: &Node) -> CoreError {
    CoreError::Failed {
        code: "no_viewer".to_owned(),
        detail: format!("“{}” cannot be shown here", node.name),
    }
}

fn too_large(node: &Node) -> CoreError {
    CoreError::Failed {
        code: "too_large".to_owned(),
        detail: format!("“{}” is too large to show here", node.name),
    }
}

pub(crate) fn transport(err: reqwest::Error) -> CoreError {
    CoreError::Unreachable {
        detail: err.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{body_bytes, body_json, body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::tests::{node, signed_in};

    const FILE_ID: &str = "00000000-0000-0000-0000-000000000009";

    fn text_node(mime: &str, size: i64) -> serde_json::Value {
        let mut json = node("notes.txt", "file", size);
        json["mime"] = mime.into();
        json
    }

    async fn mount_node(server: &MockServer, json: &serde_json::Value) {
        Mock::given(method("GET"))
            .and(path(format!("{}/{FILE_ID}", protocol::paths::NODES)))
            .respond_with(ResponseTemplate::new(200).set_body_json(json))
            .mount(server)
            .await;
    }

    fn content_path() -> String {
        format!("{}/{FILE_ID}/content", protocol::paths::FILES)
    }

    #[test]
    fn text_types_have_the_editable_text_viewer() {
        assert_eq!(
            viewer_for("text/plain".into(), 1),
            Some(ViewerInfo {
                kind: ViewerKind::Text,
                editable: true
            })
        );
    }

    #[test]
    fn image_types_have_the_read_only_image_viewer() {
        assert_eq!(
            viewer_for("image/jpeg".into(), 1),
            Some(ViewerInfo {
                kind: ViewerKind::Image,
                editable: false
            })
        );
    }

    #[test]
    fn pdfs_have_the_read_only_pdf_viewer() {
        assert_eq!(
            viewer_for("application/pdf".into(), 1),
            Some(ViewerInfo {
                kind: ViewerKind::Pdf,
                editable: false
            })
        );
    }

    #[test]
    fn videos_of_any_size_have_the_video_viewer() {
        assert_eq!(
            viewer_for("video/mp4".into(), i64::MAX).map(|info| info.kind),
            Some(ViewerKind::Video)
        );
    }

    #[tokio::test]
    async fn a_stream_url_carries_a_stream_ticket() {
        let server = MockServer::start().await;
        let core = signed_in(&server).await;
        Mock::given(method("POST"))
            .and(path(protocol::paths::TICKETS))
            .and(body_json(
                serde_json::json!({ "scope": "stream", "node_id": FILE_ID }),
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "ticket": "t1", "expires_in": 3600 })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let url = core.stream_url(FILE_ID.into()).await.expect("url");

        assert_eq!(url, format!("{}{}?ticket=t1", server.uri(), content_path()));
    }

    #[test]
    fn added_types_open_in_their_viewer() {
        add_viewer_types(ViewerKind::Image, vec!["image/x-test-added".into()]);
        assert_eq!(
            viewer_for("image/x-test-added".into(), 1).map(|info| info.kind),
            Some(ViewerKind::Image)
        );
    }

    #[test]
    fn the_gallery_holds_the_images_of_the_folder_in_order() {
        let listing: Vec<Node> = [
            ("b.png", "image/png", 2),
            ("a.txt", "text/plain", 3),
            ("a.png", "image/png", 1),
        ]
        .into_iter()
        .map(|(name, mime, id)| Node {
            id: protocol::NodeId(uuid::Uuid::from_u128(id)),
            parent_id: None,
            kind: protocol::NodeKind::File,
            name: name.to_owned(),
            size: 1,
            sha256: None,
            mime: mime.to_owned(),
            version: 1,
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            updated_at: time::OffsetDateTime::UNIX_EPOCH,
            edited_on: None,
        })
        .collect();

        let gallery = gallery_of(&Viewers::shared(), &listing, &listing[0]);

        let names: Vec<_> = gallery
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, ["a.png", "b.png"]);
        assert_eq!(gallery.index, Some(1));
    }

    #[test]
    fn text_files_have_an_empty_gallery() {
        let listing = [Node {
            mime: "text/plain".to_owned(),
            ..serde_json::from_value(node("a.txt", "file", 1)).unwrap()
        }];
        let gallery = gallery_of(&Viewers::shared(), &listing, &listing[0]);
        assert!(gallery.entries.is_empty());
        assert_eq!(gallery.index, None);
    }

    #[tokio::test]
    async fn read_image_downloads_the_bytes() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        mount_node(&server, &text_node("image/png", 3)).await;
        Mock::given(method("GET"))
            .and(path(content_path()))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"png".to_vec()))
            .mount(&server)
            .await;

        let file = client.read_image(FILE_ID.into()).await.unwrap();

        assert_eq!(file.bytes, b"png");
    }

    #[test]
    fn other_types_have_no_viewer() {
        assert_eq!(viewer_for("application/zip".into(), 1), None);
    }

    #[tokio::test]
    async fn read_text_downloads_and_decodes_the_content() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        mount_node(&server, &text_node("text/plain", 7)).await;
        Mock::given(method("GET"))
            .and(path(content_path()))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"a\r\nb\r\n".to_vec()))
            .mount(&server)
            .await;

        let file = client.read_text(FILE_ID.into()).await.unwrap();

        assert_eq!(file.text, "a\nb\n");
        assert!(file.editable);
        assert_eq!(
            file.format,
            TextFormat {
                crlf: true,
                bom: false
            }
        );
    }

    #[tokio::test]
    async fn read_text_refuses_files_without_a_viewer() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        mount_node(&server, &text_node("application/zip", 7)).await;

        let err = client.read_text(FILE_ID.into()).await.unwrap_err();

        assert!(matches!(err, CoreError::Failed { code, .. } if code == "no_viewer"));
    }

    const UPLOAD_ID: &str = "00000000-0000-0000-0000-0000000000ee";

    async fn mount_home(server: &MockServer, children: Vec<serde_json::Value>) {
        Mock::given(method("GET"))
            .and(path(protocol::paths::NODES))
            .respond_with(ResponseTemplate::new(200).set_body_json(children))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn a_new_text_file_goes_up_empty_under_its_name() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        mount_home(&server, vec![node("other.txt", "file", 3)]).await;
        Mock::given(method("POST"))
            .and(path(protocol::paths::UPLOADS))
            .and(body_partial_json(serde_json::json!({
                "name": "notes.txt", "size": 0,
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": UPLOAD_ID, "offset": 0, "size": 0, "chunk_size": 1_048_576,
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path(format!("{}/{UPLOAD_ID}", protocol::paths::UPLOADS)))
            .and(body_bytes(Vec::new()))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "offset": 0, "node": text_node("text/plain", 0),
            })))
            .expect(1)
            .mount(&server)
            .await;

        let entry = client
            .create_text_file(None, "notes.txt".into())
            .await
            .unwrap();

        assert_eq!(entry.name, "notes.txt");
    }

    #[tokio::test]
    async fn a_new_text_file_refuses_the_name_of_a_file_there() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        mount_home(&server, vec![node("notes.txt", "file", 3)]).await;
        Mock::given(method("POST"))
            .and(path(protocol::paths::UPLOADS))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        let err = client
            .create_text_file(None, "notes.txt".into())
            .await
            .unwrap_err();

        assert!(
            matches!(&err, CoreError::Failed { code, .. } if code == NAME_TAKEN),
            "{err:?}"
        );
        assert_eq!(err.to_string(), "A file named “notes.txt” is already here.");
    }

    #[tokio::test]
    async fn save_text_replaces_the_content_in_its_format() {
        let server = MockServer::start().await;
        let client = signed_in(&server).await;
        let mut saved = text_node("text/plain", 5);
        saved["version"] = 2.into();
        Mock::given(method("PUT"))
            .and(path(content_path()))
            .and(header("authorization", "Bearer access"))
            .and(body_bytes(b"\xEF\xBB\xBFx\r\ny".to_vec()))
            .respond_with(ResponseTemplate::new(200).set_body_json(&saved))
            .expect(1)
            .mount(&server)
            .await;

        let entry = client
            .save_text(
                FILE_ID.into(),
                "x\ny".into(),
                TextFormat {
                    crlf: true,
                    bom: true,
                },
            )
            .await
            .unwrap();

        assert_eq!(entry.version, 2);
    }
}
