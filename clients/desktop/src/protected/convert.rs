use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use iced::futures::{SinkExt, Stream, channel::mpsc};

use api_client::{ApiError, Client};
use protocol::{Node, NodeId, NodeKind, ProtectedFolder, TrashItem};

use super::{Inside, files};
use crate::transfers::{Meter, Uploaded, store_file};

const CHANNEL_SIZE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Protect,
    Unprotect,
}

#[derive(Debug, Clone)]
pub enum Progress {
    Planned {
        files: usize,
        bytes: u64,
    },
    File {
        name: String,
        index: usize,
        step: Step,
    },
    Moved(u64),
    Done(Result<Finished, Stopped>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Downloading,
    Converting,
    Uploading,
}

#[derive(Debug, Clone)]
pub struct Finished {
    pub folder: Option<ProtectedFolder>,
    pub binned: Vec<TrashItem>,
}

#[derive(Debug, Clone)]
pub enum Stopped {
    Api(ApiError),
    Failed(String),
}

impl From<ApiError> for Stopped {
    fn from(err: ApiError) -> Self {
        Self::Api(err)
    }
}

impl From<String> for Stopped {
    fn from(err: String) -> Self {
        Self::Failed(err)
    }
}

impl From<std::io::Error> for Stopped {
    fn from(err: std::io::Error) -> Self {
        Self::Failed(err.to_string())
    }
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Api(err) => err.fmt(f),
            Self::Failed(err) => f.write_str(err),
        }
    }
}

pub fn run(client: Client, inside: Inside, direction: Direction) -> impl Stream<Item = Progress> {
    iced::stream::channel(
        CHANNEL_SIZE,
        async move |mut output: mpsc::Sender<Progress>| {
            let reporter = Reporter::new(output.clone());
            let result = convert(&client, &inside, direction, &reporter).await;
            let _ = output.send(Progress::Done(result)).await;
        },
    )
}

#[derive(Clone)]
struct Reporter {
    output: mpsc::Sender<Progress>,
    meter: Arc<Mutex<Meter>>,
}

impl Reporter {
    fn new(output: mpsc::Sender<Progress>) -> Self {
        Self {
            output,
            meter: Arc::default(),
        }
    }

    async fn send(&self, progress: Progress) {
        let _ = self.output.clone().send(progress).await;
    }

    async fn file(&self, name: &str, index: usize, step: Step) {
        self.send(Progress::File {
            name: name.to_owned(),
            index,
            step,
        })
        .await;
    }

    fn moved(&self, bytes: u64) {
        let due = self
            .meter
            .lock()
            .ok()
            .and_then(|mut meter| meter.advance(usize::try_from(bytes).unwrap_or(usize::MAX)));
        if let Some(done) = due {
            let _ = self.output.clone().try_send(Progress::Moved(done));
        }
    }

    fn uploads(&self) -> Uploaded {
        let reporter = self.clone();
        let told = AtomicU64::new(0);
        Arc::new(move |done| {
            let before = told.swap(done, Ordering::Relaxed);
            reporter.moved(done.saturating_sub(before));
        })
    }
}

async fn convert(
    client: &Client,
    inside: &Inside,
    direction: Direction,
    reporter: &Reporter,
) -> Result<Finished, Stopped> {
    let (files, bytes) = plan(client, inside, direction).await?;
    reporter.send(Progress::Planned { files, bytes }).await;
    convert_content(client, inside, direction, reporter).await?;
    match direction {
        Direction::Protect => {
            let folder = client.finish_protection(inside.root).await?;
            let binned = binned_from(client, inside.root).await.unwrap_or_default();
            Ok(Finished {
                folder: Some(folder),
                binned,
            })
        }
        Direction::Unprotect => {
            client.remove_protection(inside.root).await?;
            Ok(Finished {
                folder: None,
                binned: Vec::new(),
            })
        }
    }
}

fn converted_name(
    inside: &Inside,
    direction: Direction,
    folder: NodeId,
    child: &Node,
) -> Result<Option<String>, Stopped> {
    Ok(match (direction, inside.name_of(child)) {
        (Direction::Protect, Some(_)) | (Direction::Unprotect, None) => None,
        (Direction::Protect, None) => Some(inside.seal(Some(folder), child.kind, &child.name)?),
        (Direction::Unprotect, Some(name)) => Some(name),
    })
}

async fn plan(
    client: &Client,
    inside: &Inside,
    direction: Direction,
) -> Result<(usize, u64), Stopped> {
    let (mut files, mut bytes) = (0, 0);
    let mut pending = vec![inside.root];
    while let Some(folder) = pending.pop() {
        let children = client.list(Some(folder)).await?;
        let names = taken(&children);
        for child in &children {
            match child.kind {
                NodeKind::Folder => pending.push(child.id),
                NodeKind::File => {
                    if let Some(name) = converted_name(inside, direction, folder, child)?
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

async fn convert_content(
    client: &Client,
    inside: &Inside,
    direction: Direction,
    reporter: &Reporter,
) -> Result<(), Stopped> {
    let mut index = 0;
    let mut pending = vec![inside.root];
    while let Some(folder) = pending.pop() {
        let children = client.list(Some(folder)).await?;
        let names = taken(&children);
        for child in children {
            match (
                child.kind,
                converted_name(inside, direction, folder, &child)?,
            ) {
                (NodeKind::Folder, Some(name)) => {
                    client.rename(child.id, &name).await?;
                    pending.push(child.id);
                }
                (NodeKind::Folder, None) => pending.push(child.id),
                (NodeKind::File, Some(name)) => {
                    if !names.contains(&(NodeKind::File, name.clone())) {
                        index += 1;
                        let copy = Copy {
                            node: &child,
                            folder,
                            name,
                            index,
                        };
                        copy.run(client, inside, direction, reporter).await?;
                    }
                    client.delete(child.id).await?;
                }
                (NodeKind::File, None) => {}
            }
        }
    }
    Ok(())
}

struct Copy<'a> {
    node: &'a Node,
    folder: NodeId,
    name: String,
    index: usize,
}

impl Copy<'_> {
    async fn run(
        self,
        client: &Client,
        inside: &Inside,
        direction: Direction,
        reporter: &Reporter,
    ) -> Result<(), Stopped> {
        let shown = match direction {
            Direction::Protect => self.node.name.clone(),
            Direction::Unprotect => self.name.clone(),
        };
        let source = files::work_path()?;
        let target = files::work_path()?;
        let result = async {
            reporter.file(&shown, self.index, Step::Downloading).await;
            let response = client.download(self.node.id).await?;
            files::save_response(response, &source, |bytes| {
                reporter.moved(u64::try_from(bytes).unwrap_or(u64::MAX));
            })
            .await?;
            reporter.file(&shown, self.index, Step::Converting).await;
            let size = match direction {
                Direction::Protect => {
                    files::encrypt_file(inside.recipient(), source.clone(), target.clone()).await?
                }
                Direction::Unprotect => {
                    files::decrypt_file(inside.clone(), source.clone(), target.clone()).await?;
                    tokio::fs::metadata(&target).await?.len()
                }
            };
            reporter.file(&shown, self.index, Step::Uploading).await;
            let uploads = Some(reporter.uploads());
            store_file(client, Some(self.folder), self.name, &target, size, uploads).await?;
            Ok(())
        }
        .await;
        remove(&[source, target]).await;
        result
    }
}

async fn remove(paths: &[PathBuf]) {
    for path in paths {
        let _ = tokio::fs::remove_file(path).await;
    }
}

fn taken(children: &[Node]) -> HashSet<(NodeKind, String)> {
    children
        .iter()
        .map(|child| (child.kind, child.name.clone()))
        .collect()
}

async fn binned_from(client: &Client, id: NodeId) -> Result<Vec<TrashItem>, ApiError> {
    let (ancestors, folder) = tokio::try_join!(client.ancestors(id), client.get(id))?;
    let path: String = ancestors
        .iter()
        .chain(std::iter::once(&folder))
        .map(|node| format!("/{}", node.name))
        .collect();
    let inside = format!("{path}/");
    Ok(client
        .trash()
        .await?
        .into_iter()
        .filter(|item| item.original_path.starts_with(&inside))
        .collect())
}
