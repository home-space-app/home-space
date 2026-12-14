mod apply;
#[cfg(test)]
mod e2e;
mod ignore;
mod layout;
mod model;
mod plan;
mod queue;
mod remote;
mod scan;
mod status;
mod store;

use std::{
    any::Any,
    collections::{HashMap, HashSet, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use time::OffsetDateTime;

use futures::{SinkExt, StreamExt, channel::mpsc::Sender};
use tokio::{
    sync::mpsc::{self, error::TryRecvError},
    time::Instant,
};

use api_client::{ApiError, Client};
use protocol::{Event, NodeId};

pub use self::{
    apply::{BODY_READ_BYTES, part_path, read_range},
    ignore::{DEFAULT_IGNORE_RULES, IgnoreRules, InvalidRule, REQUIRED_IGNORE_RULES},
    layout::local_name,
    model::{Base, Mapping, RemoteNode, nanos},
    queue::{Fault, Gate, ItemState, Operation, QueueItem as Item, Summary, Transfers},
    scan::hash_file,
    status::Badge,
    store::Store,
};
use self::{
    apply::{Effect, Failure, Folders},
    layout::Layout,
    plan::{Action, Phase},
    queue::{Progress, QueueItem},
    remote::{Delta, Mirror},
    scan::Scan,
    status::Badges,
};

const TRANSFERS: usize = 4;
const SETTLE: Duration = Duration::from_secs(1);
const RESCAN: Duration = Duration::from_secs(300);
const RETRY: Duration = Duration::from_secs(30);
const MAX_BACKOFF: Duration = Duration::from_secs(10 * 60);
const OUTAGE_FAILURES: u32 = 3;
const MAX_OUTAGE_BACKOFF: Duration = Duration::from_secs(5 * 60);
const UNREADABLE_CODE: &str = "unreadable";
const PROGRESS: Duration = Duration::from_millis(500);

pub trait Platform: Send + Sync + 'static {
    fn app_owned_copies(&self) -> bool {
        true
    }

    fn rescue_folder(&self) -> Option<NodeId> {
        None
    }

    fn protected_dir(&self) -> Option<PathBuf> {
        None
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    fn remove_folder(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_dir_all(path)
    }

    fn watch(
        &self,
        _roots: &[&Path],
        _changed: mpsc::UnboundedSender<()>,
    ) -> Option<Box<dyn Any + Send>> {
        None
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PrivateFiles {
    pub rescue: Option<NodeId>,
}

impl Platform for PrivateFiles {
    fn rescue_folder(&self) -> Option<NodeId> {
        self.rescue
    }
}

#[derive(Debug, Clone)]
pub enum Update {
    Ready(Commands),
    Status(Arc<Status>),
    Rejected(String),
    Settled(u64),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Activity {
    #[default]
    Idle,
    Checking,
    Scanning,
    Syncing,
}

#[derive(Debug, Clone, Default)]
pub struct Status {
    pub badges: Badges,
    pub mappings: Vec<Mapping>,
    pub names: HashMap<NodeId, String>,
    pub locations: HashMap<Option<NodeId>, PathBuf>,
    pub files: HashMap<NodeId, PathBuf>,
    pub bases: HashMap<NodeId, Base>,
    pub pending: usize,
    pub problems: Vec<(PathBuf, Fault)>,
    pub error: Option<String>,
    pub outage: Option<Outage>,
    pub activity: Activity,
    pub queue: Vec<Item>,
    pub verifying: HashSet<Option<NodeId>>,
    /// The user's own ignore rules, or `None` while the built-in defaults apply.
    pub custom_ignore_rules: Option<Arc<str>>,
    /// Why the user's stored ignore rules could not be read; the built-in rules apply meanwhile.
    pub ignore_rules_problem: Option<String>,
}

impl Status {
    pub fn badge(&self, node: Option<NodeId>) -> Option<Badge> {
        self.badges.get(&node).copied()
    }

    pub fn location(&self, node: Option<NodeId>) -> Option<&Path> {
        self.locations.get(&node).map(PathBuf::as_path)
    }

    pub fn file_path(&self, node: NodeId) -> Option<&Path> {
        self.files.get(&node).map(PathBuf::as_path)
    }

    pub fn base(&self, node: NodeId) -> Option<&Base> {
        self.bases.get(&node)
    }

    pub fn new_uploads_in(&self, folder: Option<NodeId>) -> impl Iterator<Item = &Item> {
        self.queue.iter().filter(move |item| item.is_new_in(folder))
    }

    pub fn summary(&self) -> Summary {
        queue::summarize(&self.queue)
    }

    pub fn is_verifying(&self, node: Option<NodeId>) -> bool {
        self.verifying.contains(&node)
    }

    pub fn mapping(&self, node: Option<NodeId>) -> Option<&Mapping> {
        self.mappings.iter().find(|mapping| mapping.remote == node)
    }

    pub fn overall(&self) -> Option<Badge> {
        if self.error.is_some() || self.outage.is_some() || !self.problems.is_empty() {
            return Some(Badge::Problem);
        }
        if self.pending > 0 {
            return Some(Badge::Pending);
        }
        self.mappings
            .iter()
            .any(|mapping| mapping.local.is_some())
            .then_some(Badge::Synced)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outage {
    pub reason: String,
    pub since: OffsetDateTime,
    pub retry_at: OffsetDateTime,
    attempts: u32,
}

#[derive(Debug, Clone)]
pub enum Command {
    Map(Mapping),
    Unmap(Option<NodeId>),
    RemoteChanged(Event),
    Retry(Option<Vec<PathBuf>>),
    Pin {
        mapping: Mapping,
        known: Option<RemoteNode>,
    },
    Purge(NodeId),
    Wake(u64),
    Shutdown,
    Verify(Option<NodeId>),
    Exclude {
        remote: NodeId,
        files: LocalFiles,
    },
    /// Replaces the ignore rules; `None` follows the built-in defaults, now and as they change.
    SetIgnoreRules(Option<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFiles {
    Keep,
    Remove,
}

impl Command {
    fn ends_pass(&self) -> bool {
        match self {
            Self::Map(_)
            | Self::Pin { .. }
            | Self::Unmap(_)
            | Self::Purge(_)
            | Self::Exclude { .. }
            | Self::SetIgnoreRules(_)
            | Self::Shutdown => true,
            Self::RemoteChanged(_) | Self::Retry(_) | Self::Wake(_) | Self::Verify(_) => false,
        }
    }

    fn changed_folder(&self) -> Option<Option<NodeId>> {
        match self {
            Self::Map(mapping) | Self::Pin { mapping, .. } => Some(mapping.remote),
            Self::Unmap(remote) => Some(*remote),
            Self::Purge(remote) | Self::Exclude { remote, .. } => Some(Some(*remote)),
            Self::RemoteChanged(_)
            | Self::Retry(_)
            | Self::Wake(_)
            | Self::Verify(_)
            | Self::SetIgnoreRules(_)
            | Self::Shutdown => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Commands(mpsc::UnboundedSender<Command>);

impl Commands {
    pub fn send(&self, command: Command) {
        let _ = self.0.send(command);
    }
}

pub async fn run(
    client: Client,
    store: impl Into<Arc<Store>>,
    platform: Arc<dyn Platform>,
    gate: Gate,
    mut output: Sender<Update>,
) {
    let mut engine = match Engine::load(client, store, platform) {
        Ok(engine) => engine,
        Err(error) => {
            let _ = output
                .send(Update::Status(Arc::new(unavailable(&error))))
                .await;
            return;
        }
    };
    let (commands, mut received) = mpsc::unbounded_channel();
    if output
        .send(Update::Ready(Commands(commands)))
        .await
        .is_err()
    {
        return;
    }
    engine.set_gate(gate.clone());
    engine.report_now(&mut output).await;
    let (changed, mut local_changes) = mpsc::unbounded_channel();
    let mut watcher = engine.watch(&changed);
    let mut due = Some(Instant::now());
    let mut ticket = 0;
    loop {
        let wake = due.unwrap_or_else(|| Instant::now() + RESCAN);
        tokio::select! {
            biased;
            command = async {
                match engine.held.pop_front() {
                    Some(command) => Some(command),
                    None => received.recv().await,
                }
            } => {
                let Some(command) = command else { break };
                if engine.is_echo(&command) {
                    continue;
                }
                match command {
                    Command::Shutdown => break,
                    Command::Wake(asked) => ticket = asked,
                    _ => {}
                }
                if engine.handle(command, &mut output).await {
                    watcher = engine.watch(&changed);
                    engine.activity = Activity::Checking;
                    engine.report_now(&mut output).await;
                }
                due = Some(due.map_or(Instant::now(), |at| at.min(Instant::now())));
            }
            Some(()) = local_changes.recv() => {
                due.get_or_insert_with(|| Instant::now() + SETTLE);
            }
            () = tokio::time::sleep_until(wake) => {
                if gate.is_closed() {
                    due = None;
                    let _ = output.send(Update::Settled(ticket)).await;
                    continue;
                }
                let started = ticket;
                match engine.pass(&mut output, &mut received).await {
                    Ok(next) => {
                        due = next.map(|delay| Instant::now() + delay);
                        if next.is_none_or(|delay| delay > SETTLE) {
                            let _ = output.send(Update::Settled(started)).await;
                        }
                    }
                    Err(SignedOut) => break,
                }
                while local_changes.try_recv().is_ok() {}
            }
        }
    }
    drop(watcher);
}

fn stored_or_default_rules(stored: Option<&str>) -> (IgnoreRules, Option<String>) {
    match stored.map(IgnoreRules::parse) {
        Some(Ok(rules)) => (rules, None),
        Some(Err(invalid)) => (IgnoreRules::defaults().clone(), Some(invalid.to_string())),
        None => (IgnoreRules::defaults().clone(), None),
    }
}

pub fn unavailable(error: &impl std::fmt::Display) -> Status {
    Status {
        error: Some(format!("sync is unavailable: {error}")),
        ..Status::default()
    }
}

struct SignedOut;

#[derive(Debug, Clone)]
struct Problem {
    fault: Fault,
    attempts: u32,
    retry_at: Instant,
    item: Option<QueueItem>,
}

struct Engine {
    client: Client,
    platform: Arc<dyn Platform>,
    store: Arc<Store>,
    mirror: Mirror,
    mappings: Vec<Mapping>,
    reload: bool,
    unread: HashSet<NodeId>,
    gate: Gate,
    verify: HashSet<Option<NodeId>>,
    problems: HashMap<PathBuf, Problem>,
    outage: Option<Outage>,
    unreadable: Vec<(PathBuf, Fault)>,
    activity: Activity,
    queue: Vec<QueueItem>,
    progress: Progress,
    stop: Arc<AtomicBool>,
    held: VecDeque<Command>,
    ignore: Arc<IgnoreRules>,
    custom_ignore_rules: Option<Arc<str>>,
    ignore_rules_problem: Option<String>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Engine {
    fn load(
        client: Client,
        store: impl Into<Arc<Store>>,
        platform: Arc<dyn Platform>,
    ) -> rusqlite::Result<Self> {
        let store: Arc<Store> = store.into();
        let custom_ignore_rules = store.ignore_rules()?;
        let (ignore, ignore_rules_problem) =
            stored_or_default_rules(custom_ignore_rules.as_deref());
        let mirror = Mirror {
            nodes: store
                .remote_nodes()?
                .into_iter()
                .map(|node| (node.id, node))
                .collect(),
            cursor: store.cursor()?,
        };
        let mappings = store.mappings()?;
        let unread = if platform.app_owned_copies() {
            mappings
                .iter()
                .filter(|m| m.local.is_some())
                .filter_map(|m| m.remote)
                .filter(|id| !mirror.nodes.contains_key(id))
                .collect()
        } else {
            HashSet::new()
        };
        Ok(Self {
            client,
            platform,
            mappings,
            reload: mirror.cursor.is_none(),
            unread,
            gate: Gate::default(),
            verify: HashSet::new(),
            mirror,
            store,
            problems: HashMap::new(),
            outage: None,
            unreadable: Vec::new(),
            activity: Activity::Idle,
            queue: Vec::new(),
            progress: Progress::default(),
            stop: Arc::new(AtomicBool::new(false)),
            held: VecDeque::new(),
            ignore: Arc::new(ignore),
            custom_ignore_rules: custom_ignore_rules.map(Arc::from),
            ignore_rules_problem,
        })
    }

    fn set_gate(&mut self, gate: Gate) {
        self.progress = Arc::new(Transfers::new(gate.clone()));
        self.gate = gate;
    }

    fn watch(&self, changed: &mpsc::UnboundedSender<()>) -> Option<Box<dyn Any + Send>> {
        let roots: Vec<&Path> = self
            .mappings
            .iter()
            .filter_map(|m| m.local.as_deref())
            .collect();
        self.platform.watch(&roots, changed.clone())
    }

    async fn handle(&mut self, command: Command, output: &mut Sender<Update>) -> bool {
        match command {
            Command::RemoteChanged(_) | Command::Wake(_) | Command::Shutdown => false,
            Command::Pin { mapping, known } => {
                if let Err(err) = self.pin(&mapping, known) {
                    let _ = output.send(Update::Rejected(err.to_string())).await;
                    return false;
                }
                self.mappings.retain(|m| m.remote != mapping.remote);
                self.mappings.push(mapping);
                true
            }
            Command::Purge(remote) => {
                if let Err(err) = self.purge(remote).await {
                    let _ = output.send(Update::Rejected(err.to_string())).await;
                }
                true
            }
            Command::Retry(paths) => {
                let now = Instant::now();
                self.problems
                    .iter_mut()
                    .filter(|(path, _)| paths.as_ref().is_none_or(|paths| paths.contains(path)))
                    .for_each(|(_, problem)| {
                        problem.retry_at = now;
                        problem.attempts = 0;
                    });
                self.outage = None;
                false
            }
            Command::Verify(remote) => {
                if self.synced_root(remote).is_some() {
                    self.verify.insert(remote);
                    self.reload = true;
                }
                false
            }
            Command::Map(mapping) => self.set_mapping(mapping, output).await,
            Command::SetIgnoreRules(rules) => match self.set_ignore_rules(rules) {
                Ok(()) => true,
                Err(err) => {
                    let _ = output.send(Update::Rejected(err)).await;
                    false
                }
            },
            Command::Exclude { remote, files } => {
                let local = self.layout().folder_of(Some(remote)).map(Path::to_path_buf);
                let mapping = Mapping {
                    remote: Some(remote),
                    local: None,
                };
                if !self.set_mapping(mapping, output).await {
                    return false;
                }
                if files == LocalFiles::Remove
                    && let Some(local) = local
                {
                    self.forget_folder(&local).await;
                }
                true
            }
            Command::Unmap(remote) => {
                if let Err(err) = self.store.remove_mapping(remote) {
                    let _ = output.send(Update::Rejected(err.to_string())).await;
                    return false;
                }
                self.mappings.retain(|m| m.remote != remote);
                self.verify.remove(&remote);
                if let Some(id) = remote
                    && self.synced_through_parent(id)
                {
                    self.unread.insert(id);
                }
                true
            }
        }
    }

    fn set_ignore_rules(&mut self, rules: Option<String>) -> Result<(), String> {
        let ignore = match &rules {
            Some(rules) => IgnoreRules::parse(rules).map_err(|err| err.to_string())?,
            None => IgnoreRules::defaults().clone(),
        };
        self.store
            .set_ignore_rules(rules.as_deref())
            .map_err(|err| err.to_string())?;
        self.ignore = Arc::new(ignore);
        self.custom_ignore_rules = rules.map(Arc::from);
        self.ignore_rules_problem = None;
        Ok(())
    }

    fn layout(&self) -> Layout {
        Layout::new(&self.mirror.nodes, &self.mappings, &self.ignore)
    }

    fn forget_ignored(&self, layout: &Layout, bases: Vec<Base>) -> Vec<Base> {
        let (kept, ignored) = layout.split_ignored(bases, &self.ignore);
        for base in ignored {
            if let Err(err) = self.store.forget_base(base.node, Some(&base.path)) {
                eprintln!("could not forget {}: {err}", base.path.display());
            }
        }
        kept
    }

    async fn set_mapping(&mut self, mapping: Mapping, output: &mut Sender<Update>) -> bool {
        if let Some(local) = &mapping.local {
            let others: Vec<&Path> = self
                .mappings
                .iter()
                .filter(|m| m.remote != mapping.remote)
                .filter_map(|m| m.local.as_deref())
                .collect();
            let data = self.platform.protected_dir();
            if let Some(reason) = layout::conflict(local, &others, data.as_deref()) {
                let _ = output.send(Update::Rejected(reason)).await;
                return false;
            }
        }
        if let Err(err) = self.store.set_mapping(&mapping) {
            let _ = output.send(Update::Rejected(err.to_string())).await;
            return false;
        }
        match (mapping.remote, &mapping.local) {
            (None, Some(_)) => self.reload = true,
            (Some(id), Some(_)) => {
                self.unread.insert(id);
            }
            (_, None) => {}
        }
        self.mappings.retain(|m| m.remote != mapping.remote);
        self.mappings.push(mapping);
        true
    }

    fn synced_through_parent(&self, id: NodeId) -> bool {
        let mut parent = self.mirror.nodes.get(&id).map(|node| node.parent);
        while let Some(at) = parent {
            if let Some(mapping) = self.mappings.iter().find(|m| m.remote == at) {
                return mapping.local.is_some();
            }
            parent = at
                .and_then(|at| self.mirror.nodes.get(&at))
                .map(|node| node.parent);
        }
        false
    }

    fn pin(&mut self, mapping: &Mapping, known: Option<RemoteNode>) -> rusqlite::Result<()> {
        match known {
            Some(node) => {
                self.store
                    .update_remote(false, std::slice::from_ref(&node), &[])?;
                self.mirror.nodes.insert(node.id, node);
            }
            None => self.unread.extend(mapping.remote),
        }
        self.store.set_mapping(mapping)
    }

    async fn purge(&mut self, remote: NodeId) -> Result<(), String> {
        let Some(root) = self
            .mappings
            .iter()
            .find(|m| m.remote == Some(remote))
            .and_then(|m| m.local.clone())
        else {
            return Ok(());
        };
        self.store
            .remove_mapping(Some(remote))
            .map_err(|err| err.to_string())?;
        self.mappings.retain(|m| m.remote != Some(remote));
        self.unread.remove(&remote);
        self.forget_folder(&root).await;
        Ok(())
    }

    async fn forget_folder(&mut self, root: &Path) {
        for upload in self.store.saved_uploads().unwrap_or_default() {
            if upload.path.starts_with(root) {
                let _ = apply::discard(&self.client, &self.store, &upload).await;
            }
        }
        for base in self.store.bases().unwrap_or_default() {
            if base.path.starts_with(root)
                && let Err(err) = self.store.forget_base(base.node, Some(&base.path))
            {
                eprintln!("could not record sync state: {err}");
            }
        }
        self.problems.retain(|path, _| !path.starts_with(root));
        self.unreadable.retain(|(path, _)| !path.starts_with(root));
        let (platform, target) = (Arc::clone(&self.platform), root.to_path_buf());
        let removed = tokio::task::spawn_blocking(move || platform.remove_folder(&target)).await;
        if let Ok(Err(err)) = removed
            && err.kind() != io::ErrorKind::NotFound
        {
            eprintln!("could not remove {}: {err}", root.display());
        }
    }

    async fn read_unread(&mut self) -> Result<(), ApiError> {
        let mapped: HashSet<Option<NodeId>> = self.mappings.iter().map(|m| m.remote).collect();
        for id in self.unread.clone() {
            let delta = self.mirror.read_mapped(&self.client, id, &mapped).await?;
            self.record_remote(&delta);
            self.unread.remove(&id);
        }
        Ok(())
    }

    async fn drop_gone_mappings(&mut self) -> Result<(), SignedOut> {
        let gone: Vec<(NodeId, PathBuf)> = self
            .mappings
            .iter()
            .filter_map(|m| Some((m.remote?, m.local.clone()?)))
            .filter(|(id, _)| !self.mirror.nodes.contains_key(id) && !self.unread.contains(id))
            .collect();
        for (id, root) in gone {
            match self.rescue_edits(&root).await {
                Ok(true) => {
                    if let Err(err) = self.purge(id).await {
                        eprintln!("could not remove a mapping: {err}");
                    }
                }
                Ok(false) => {}
                Err(ApiError::Unauthorized) => return Err(SignedOut),
                Err(err) => eprintln!("could not rescue edits: {err}"),
            }
        }
        Ok(())
    }

    async fn rescue_edits(&self, root: &Path) -> Result<bool, ApiError> {
        let bases = self.store.bases().unwrap_or_default();
        let edited: Vec<Base> = bases
            .into_iter()
            .filter(|base| base.path.starts_with(root) && base.is_edited())
            .collect();
        if edited.is_empty() {
            return Ok(true);
        }
        let Some(folder) = self.platform.rescue_folder() else {
            return Ok(false);
        };
        for base in edited {
            let Some(name) = base.path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let modified = std::fs::metadata(&base.path)
                .and_then(|meta| meta.modified())
                .ok()
                .map(OffsetDateTime::from);
            let body = || apply::file_body(&base.path, &self.progress);
            self.client
                .upload_modified(Some(folder), name, modified, body)
                .await?;
        }
        Ok(true)
    }

    fn synced_root(&self, remote: Option<NodeId>) -> Option<&Path> {
        self.mappings
            .iter()
            .find(|m| m.remote == remote)
            .and_then(|m| m.local.as_deref())
    }

    async fn pass(
        &mut self,
        output: &mut Sender<Update>,
        commands: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Result<Option<Duration>, SignedOut> {
        if self.mappings.iter().all(|m| m.local.is_none()) {
            self.activity = Activity::Idle;
            self.unreadable.clear();
            self.queue.clear();
            self.report(output, &Layout::default(), &[], None).await;
            return Ok(None);
        }
        self.activity = Activity::Checking;
        self.report_now(output).await;
        let refreshed = if self.reload {
            self.mirror.reload(&self.client, &self.mappings).await
        } else {
            self.mirror.refresh(&self.client, &self.mappings).await
        };
        let refreshed = match refreshed {
            Ok(delta) => {
                self.reload = false;
                self.record_remote(&delta);
                self.read_unread().await
            }
            Err(err) => Err(err),
        };
        match refreshed {
            Ok(()) => {}
            Err(ApiError::Unauthorized) => return Err(SignedOut),
            Err(err) => {
                self.activity = Activity::Idle;
                let layout = self.layout();
                let (delay, error) = if err.is_unreachable() {
                    (self.unreachable(err.to_string()), None)
                } else {
                    (
                        RETRY,
                        Some(format!("cannot read changes from the server: {err}")),
                    )
                };
                self.report(output, &layout, &[], error).await;
                return Ok(Some(delay));
            }
        }
        let private = self.platform.app_owned_copies();
        if private {
            self.drop_gone_mappings().await?;
            for root in self.mappings.iter().filter_map(|m| m.local.as_deref()) {
                if let Err(err) = tokio::fs::create_dir_all(root).await {
                    eprintln!("could not create {}: {err}", root.display());
                }
            }
        }
        let layout = self.layout();
        let bases = self.forget_ignored(&layout, self.store.bases().unwrap_or_default());
        self.activity = Activity::Scanning;
        self.report(output, &layout, &[], None).await;
        let Some(scan) = self.scan(&layout, &bases, commands).await else {
            return Ok(Some(Duration::ZERO));
        };
        self.verify.clear();
        self.unreadable = self.faults_of(&scan.unreadable);
        let now = Instant::now();
        let planned = plan::plan_with(&layout, &scan, &bases, private);
        self.discard_uploads(&planned).await;
        self.problems.retain(|path, _| {
            planned
                .iter()
                .any(|action| action.path() == Some(path.as_path()))
        });
        let actions: Vec<Action> = planned
            .into_iter()
            .filter(|action| {
                action.path().is_none_or(|path| {
                    self.problems
                        .get(path)
                        .is_none_or(|problem| problem.retry_at <= now)
                })
            })
            .collect();
        self.queue = queue::items(&actions, &layout.folders);
        if actions.is_empty() {
            self.outage = None;
            self.activity = Activity::Idle;
            self.report(output, &layout, &[], None).await;
            return Ok(self.next_retry());
        }
        self.activity = Activity::Syncing;
        self.report(output, &layout, &actions, None).await;
        let outage = self.execute(output, &layout, actions, commands).await?;
        self.activity = Activity::Idle;
        self.queue.clear();
        self.report_now(output).await;
        Ok(Some(outage.unwrap_or(SETTLE)))
    }

    async fn scan(
        &mut self,
        layout: &Layout,
        bases: &[Base],
        commands: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Option<Scan> {
        let roots = layout.roots.clone();
        let skipped = layout.skipped.clone();
        let rehashed: Vec<PathBuf> = self
            .verify
            .iter()
            .filter_map(|&remote| self.synced_root(remote))
            .map(Path::to_path_buf)
            .collect();
        let known = bases
            .iter()
            .map(|base| (base.path.clone(), base.clone()))
            .collect();
        let remote = layout.entries.keys().cloned().collect();
        let stop = Arc::clone(&self.stop);
        let ignore = Arc::clone(&self.ignore);
        let mut task = tokio::task::spawn_blocking(move || {
            scan::scan(&roots, &skipped, &known, &remote, &rehashed, &ignore, &stop)
        });
        let blind = || Scan {
            blind: layout.roots.clone(),
            ..Scan::default()
        };
        let command = loop {
            tokio::select! {
                scan = &mut task => return Some(scan.unwrap_or_else(|_| blind())),
                command = commands.recv() => {
                    if command.as_ref().is_some_and(|command| self.is_echo(command)) {
                        continue;
                    }
                    break command;
                }
            }
        };
        self.stop.store(true, Ordering::Relaxed);
        let _ = task.await;
        self.stop.store(false, Ordering::Relaxed);
        self.held.extend(command);
        None
    }

    fn is_echo(&self, command: &Command) -> bool {
        matches!(command, Command::RemoteChanged(event) if self.mirror.already_has(event))
    }

    async fn discard_uploads(&self, planned: &[Action]) {
        let uploading: HashSet<&Path> = planned
            .iter()
            .filter_map(|action| match action {
                Action::Upload { path, .. } => Some(path.as_path()),
                _ => None,
            })
            .collect();
        let saved = self.store.saved_uploads().unwrap_or_default();
        for upload in saved
            .iter()
            .filter(|upload| !uploading.contains(upload.path.as_path()))
        {
            let _ = apply::discard(&self.client, &self.store, upload).await;
        }
    }

    fn faults_of(&self, unreadable: &[(PathBuf, String)]) -> Vec<(PathBuf, Fault)> {
        let seen: HashMap<&Path, &Fault> = self
            .unreadable
            .iter()
            .map(|(path, fault)| (path.as_path(), fault))
            .collect();
        unreadable
            .iter()
            .map(|(path, reason)| {
                let fault = seen
                    .get(path.as_path())
                    .filter(|fault| fault.reason == *reason)
                    .map_or_else(
                        || Fault::now(UNREADABLE_CODE, reason.clone()),
                        |fault| (*fault).clone(),
                    );
                (path.clone(), fault)
            })
            .collect()
    }

    async fn execute(
        &mut self,
        output: &mut Sender<Update>,
        layout: &Layout,
        actions: Vec<Action>,
        commands: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Result<Option<Duration>, SignedOut> {
        let mut folders: Folders = layout.folders.clone();
        let mut breaker = Breaker::default();
        let mut listening = true;
        queue::clear_cancelled(&self.progress);
        let mut unfinished = actions.clone();
        let mut reported = Instant::now();
        let finish = |unfinished: &mut Vec<Action>, action: &Action| {
            if let Some(at) = unfinished.iter().position(|other| other == action) {
                unfinished.swap_remove(at);
            }
        };
        for phase in [Phase::Move, Phase::Create, Phase::Transfer, Phase::Delete] {
            if breaker.is_halted() || self.gate.is_closed() {
                break;
            }
            let now: Vec<Action> = actions
                .iter()
                .filter(|action| action.phase() == phase)
                .cloned()
                .collect();
            if phase == Phase::Transfer {
                let snapshot = folders.clone();
                let client = self.client.clone();
                let store = Arc::clone(&self.store);
                let platform = Arc::clone(&self.platform);
                let progress = Arc::clone(&self.progress);
                let halt = Arc::clone(&breaker.halt);
                let shared = apply::Shared {
                    client: &client,
                    store: &store,
                    platform: &platform,
                    folders: &snapshot,
                    progress: &progress,
                };
                let mut outcomes = apply::execute_all(shared, &halt, now, TRANSFERS);
                let mut tick = tokio::time::interval(PROGRESS);
                loop {
                    let due = tokio::select! {
                        next = outcomes.next() => {
                            let Some((action, outcome)) = next else { break };
                            finish(&mut unfinished, &action);
                            self.settle(&mut folders, &mut breaker, action, outcome)?;
                            reported.elapsed() >= PROGRESS
                        }
                        _ = tick.tick() => true,
                        command = commands.recv(), if listening => {
                            listening = command.is_some();
                            self.hold(command, layout, &breaker.halt);
                            false
                        }
                    };
                    if due {
                        reported = Instant::now();
                        self.queue = queue::items(&unfinished, &folders);
                        self.report_current(output, &unfinished).await;
                    }
                }
            } else {
                for action in now {
                    loop {
                        match commands.try_recv() {
                            Ok(command) => self.hold(Some(command), layout, &breaker.halt),
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => {
                                self.hold(None, layout, &breaker.halt);
                                break;
                            }
                        }
                    }
                    if breaker.is_halted() || self.gate.is_closed() {
                        break;
                    }
                    let outcome = apply::execute(
                        &self.client,
                        &self.store,
                        &self.platform,
                        &folders,
                        &self.progress,
                        action.clone(),
                    )
                    .await;
                    finish(&mut unfinished, &action);
                    self.settle(&mut folders, &mut breaker, action, outcome)?;
                }
            }
            if reported.elapsed() >= PROGRESS || phase == Phase::Delete {
                reported = Instant::now();
                self.queue = queue::items(&unfinished, &folders);
                self.report_current(output, &unfinished).await;
            }
        }
        queue::clear_cancelled(&self.progress);
        Ok(self.conclude(&folders, breaker))
    }

    fn hold(&mut self, command: Option<Command>, layout: &Layout, halt: &AtomicBool) {
        let Some(command) = command else {
            halt.store(true, Ordering::Relaxed);
            return;
        };
        if self.is_echo(&command) {
            return;
        }
        if command.ends_pass() {
            halt.store(true, Ordering::Relaxed);
        }
        if let Some(folder) = command
            .changed_folder()
            .and_then(|remote| layout.folder_of(remote))
        {
            queue::cancel(&self.progress, folder);
        }
        self.held.push_back(command);
    }

    fn conclude(&mut self, folders: &Folders, breaker: Breaker) -> Option<Duration> {
        match breaker.tripped {
            Some(reason) => Some(self.unreachable(reason)),
            None => {
                for (action, fault) in breaker.held {
                    self.fail(folders, &action, fault);
                }
                self.outage = None;
                None
            }
        }
    }

    fn settle(
        &mut self,
        folders: &mut Folders,
        breaker: &mut Breaker,
        action: Action,
        outcome: Result<Vec<Effect>, Failure>,
    ) -> Result<(), SignedOut> {
        match outcome {
            Ok(effects) => {
                breaker.in_row = 0;
                if let Some(path) = action.path() {
                    self.problems.remove(path);
                }
                for effect in effects {
                    self.record(folders, effect);
                }
            }
            Err(Failure::SignedOut) => return Err(SignedOut),
            Err(Failure::Stale | Failure::Halted) => {}
            Err(Failure::Unreachable(fault)) => breaker.failed(action, fault),
            Err(Failure::Error(fault)) => self.fail(folders, &action, fault),
        }
        Ok(())
    }

    fn fail(&mut self, folders: &Folders, action: &Action, fault: Fault) {
        let Some(path) = action.path() else {
            return;
        };
        let attempts = self.problems.get(path).map_or(1, |p| p.attempts + 1);
        self.problems.insert(
            path.to_path_buf(),
            Problem {
                fault,
                attempts,
                retry_at: Instant::now() + backoff(attempts, MAX_BACKOFF),
                item: QueueItem::of(action, folders),
            },
        );
    }

    fn unreachable(&mut self, reason: String) -> Duration {
        let attempts = self.outage.as_ref().map_or(1, |outage| outage.attempts + 1);
        let delay = backoff(attempts, MAX_OUTAGE_BACKOFF);
        let now = OffsetDateTime::now_utc();
        self.outage = Some(Outage {
            reason,
            since: self.outage.as_ref().map_or(now, |outage| outage.since),
            retry_at: now + delay,
            attempts,
        });
        delay
    }

    fn record(&mut self, folders: &mut Folders, effect: Effect) {
        let stored = match effect {
            Effect::Base(base) => self.store.put_base(&base),
            Effect::Forget(node, at) => self.store.forget_base(node, at.as_deref()),
            Effect::Remote(node) => {
                self.mirror.nodes.insert(node.id, node.clone());
                self.store.update_remote(false, &[node], &[])
            }
            Effect::RemoteGone(id) => {
                self.mirror.nodes.remove(&id);
                self.store.update_remote(false, &[], &[id])
            }
            Effect::Rebase { from, to } => {
                *folders = std::mem::take(folders)
                    .into_iter()
                    .map(|(path, id)| (model::rebased(&path, &from, &to).unwrap_or(path), id))
                    .collect();
                self.store.rebase(&from, &to)
            }
            Effect::Folder(path, id) => {
                folders.insert(path, Some(id));
                Ok(())
            }
        };
        if let Err(err) = stored {
            eprintln!("could not record sync state: {err}");
        }
    }

    fn record_remote(&mut self, delta: &Delta) {
        let stored = self
            .store
            .update_remote(delta.replace, &delta.upserted, &delta.removed)
            .and_then(|()| self.store.set_cursor(self.mirror.cursor));
        if let Err(err) = stored {
            eprintln!("could not record the remote tree: {err}");
        }
    }

    fn next_retry(&self) -> Option<Duration> {
        self.problems
            .values()
            .map(|problem| problem.retry_at.saturating_duration_since(Instant::now()))
            .min()
    }

    async fn report_now(&self, output: &mut Sender<Update>) {
        self.report_current(output, &[]).await;
    }

    async fn report_current(&self, output: &mut Sender<Update>, pending: &[Action]) {
        let layout = self.layout();
        self.report(output, &layout, pending, None).await;
    }

    async fn report(
        &self,
        output: &mut Sender<Update>,
        layout: &Layout,
        pending: &[Action],
        error: Option<String>,
    ) {
        let bases = self.store.bases().unwrap_or_default();
        let pending_paths: Vec<PathBuf> = pending
            .iter()
            .filter_map(|action| action.path().map(Path::to_path_buf))
            .collect();
        let problem_paths: Vec<PathBuf> = self
            .problems
            .keys()
            .chain(self.unreadable.iter().map(|(path, _)| path))
            .cloned()
            .collect();
        let badges = status::badges(
            layout,
            &self.mirror.nodes,
            &status::based(&bases),
            &pending_paths,
            &problem_paths,
        );
        let mut problems: Vec<(PathBuf, Fault)> = self
            .problems
            .iter()
            .map(|(path, problem)| (path.clone(), problem.fault.clone()))
            .chain(self.unreadable.iter().cloned())
            .collect();
        problems.sort_by(|a, b| a.0.cmp(&b.0));
        let names = self
            .mappings
            .iter()
            .filter_map(|mapping| mapping.remote)
            .filter_map(|id| Some((id, self.mirror.nodes.get(&id)?.name.clone())))
            .collect();
        let locations = layout
            .folders
            .iter()
            .map(|(path, id)| (*id, path.clone()))
            .collect();
        let moving = queue::snapshot(&self.progress);
        let mut queue: Vec<QueueItem> = self
            .queue
            .iter()
            .cloned()
            .map(|item| item.with_progress(&moving))
            .collect();
        queue.sort_by_key(|item| item.state != ItemState::Active);
        let mut failed: Vec<QueueItem> = self
            .problems
            .iter()
            .map(|(path, problem)| match &problem.item {
                Some(item) => item.clone().failed(problem.fault.clone()),
                None => QueueItem::blocked(path, problem.fault.clone()),
            })
            .chain(
                self.unreadable
                    .iter()
                    .map(|(path, fault)| QueueItem::blocked(path, fault.clone())),
            )
            .collect();
        failed.sort_by(|a, b| a.path.cmp(&b.path));
        queue.extend(failed);
        let status = Status {
            custom_ignore_rules: self.custom_ignore_rules.clone(),
            ignore_rules_problem: self.ignore_rules_problem.clone(),
            badges,
            mappings: self.mappings.clone(),
            names,
            locations,
            files: layout.files(),
            bases: bases.into_iter().map(|base| (base.node, base)).collect(),
            pending: pending_paths.len(),
            problems,
            error,
            outage: self.outage.clone(),
            activity: self.activity,
            queue,
            verifying: self.verify.clone(),
        };
        let _ = output.send(Update::Status(Arc::new(status))).await;
    }
}

#[derive(Default)]
struct Breaker {
    in_row: u32,
    held: Vec<(Action, Fault)>,
    tripped: Option<String>,
    halt: Arc<AtomicBool>,
}

impl Breaker {
    fn failed(&mut self, action: Action, fault: Fault) {
        self.in_row += 1;
        if self.in_row >= OUTAGE_FAILURES && self.tripped.is_none() {
            self.tripped = Some(fault.reason.clone());
            self.halt.store(true, Ordering::Relaxed);
        }
        self.held.push((action, fault));
    }

    fn is_halted(&self) -> bool {
        self.halt.load(Ordering::Relaxed)
    }
}

fn backoff(attempts: u32, max: Duration) -> Duration {
    RETRY
        .saturating_mul(2u32.saturating_pow(attempts.saturating_sub(1)))
        .min(max)
}

#[cfg(test)]
mod tests {
    use super::{model::LocalEntry, *};
    use protocol::NodeKind;

    struct Desktoplike;

    impl Platform for Desktoplike {
        fn app_owned_copies(&self) -> bool {
            false
        }
    }

    const UNREACHABLE: &str = "server unreachable (502 Bad Gateway)";

    fn engine() -> Engine {
        Engine::load(
            Client::new("http://127.0.0.1:9"),
            Store::in_memory().expect("store"),
            Arc::new(Desktoplike),
        )
        .expect("engine")
    }

    fn upload(name: &str) -> Action {
        Action::Upload {
            node: None,
            path: PathBuf::from("/sync").join(name),
            local: LocalEntry {
                kind: NodeKind::File,
                size: 1,
                mtime: 0,
                sha256: None,
                unhashed: false,
            },
        }
    }

    fn folders() -> Folders {
        Folders::from([(PathBuf::from("/sync"), None)])
    }

    fn unreachable() -> Result<Vec<Effect>, Failure> {
        Err(Failure::Unreachable(Fault::now("502", UNREACHABLE)))
    }

    fn settle_all(
        engine: &mut Engine,
        breaker: &mut Breaker,
        outcomes: Vec<(&str, Result<Vec<Effect>, Failure>)>,
    ) {
        let mut folders = folders();
        for (name, outcome) in outcomes {
            assert!(
                engine
                    .settle(&mut folders, breaker, upload(name), outcome)
                    .is_ok()
            );
        }
    }

    #[tokio::test]
    async fn an_upload_counts_as_synced_before_the_pass_ends() {
        let dir = std::env::temp_dir().join(format!("home-space-report-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("folder");
        let path = dir.join("photo.jpg");
        std::fs::write(&path, "photo").expect("file");
        let meta = std::fs::metadata(&path).expect("meta");
        let sha256 = hash_file(&path, &AtomicBool::new(false)).expect("hash");
        let id = "0193a4a0-0000-7000-8000-0000000000aa";
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path(protocol::paths::FILES))
            .respond_with(
                wiremock::ResponseTemplate::new(201).set_body_json(serde_json::json!({
                    "id": id, "parent_id": null, "kind": "file", "name": "photo.jpg",
                    "size": meta.len(), "sha256": sha256,
                    "mime": "image/jpeg", "version": 1,
                    "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
                })),
            )
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path(protocol::paths::LOGIN))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "access_token": "token", "refresh_token": "refresh", "expires_in": 900
                })),
            )
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(protocol::paths::ME))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": "00000000-0000-0000-0000-000000000001",
                    "username": "alice",
                    "lost_and_found_id": "00000000-0000-0000-0000-0000000000f0"
                })),
            )
            .mount(&server)
            .await;
        let client = Client::new(server.uri());
        client.login("alice", "pw").await.expect("login");
        let mut engine = Engine::load(
            client,
            Store::in_memory().expect("store"),
            Arc::new(Desktoplike),
        )
        .expect("engine");
        engine.mappings = vec![Mapping {
            remote: None,
            local: Some(dir.clone()),
        }];
        let layout = engine.layout();
        let action = Action::Upload {
            node: None,
            path: path.clone(),
            local: LocalEntry {
                kind: NodeKind::File,
                size: meta.len(),
                mtime: nanos(meta.modified().expect("mtime")),
                sha256: Some(sha256),
                unhashed: false,
            },
        };
        let (mut output, mut updates) = futures::channel::mpsc::channel(16);
        let (_commands, mut received) = mpsc::unbounded_channel();

        assert!(
            engine
                .execute(&mut output, &layout, vec![action], &mut received)
                .await
                .is_ok()
        );

        drop(output);
        let mut last = None;
        while let Ok(update) = updates.try_recv() {
            if let Update::Status(status) = update {
                last = Some(status);
            }
        }
        let status = last.expect("a status during the pass");
        let node = NodeId(id.parse().expect("id"));
        assert_eq!(status.file_path(node), Some(path.as_path()));
        assert_eq!(status.badge(Some(node)), Some(Badge::Synced));
        assert!(status.base(node).is_some());
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn unreachable_failures_in_a_row_are_one_outage_and_no_file_problems() {
        let mut engine = engine();
        let mut breaker = Breaker::default();
        settle_all(
            &mut engine,
            &mut breaker,
            vec![
                ("a", unreachable()),
                ("b", unreachable()),
                ("c", unreachable()),
            ],
        );
        assert!(breaker.halt.load(Ordering::Relaxed));
        let delay = engine.conclude(&folders(), breaker);
        assert_eq!(delay, Some(RETRY));
        assert!(engine.problems.is_empty());
        let outage = engine.outage.as_ref().expect("outage");
        assert_eq!(outage.reason, UNREACHABLE);
    }

    #[test]
    fn an_outage_waits_longer_each_time() {
        let mut engine = engine();
        assert_eq!(engine.unreachable(UNREACHABLE.to_owned()), RETRY);
        assert_eq!(engine.unreachable(UNREACHABLE.to_owned()), RETRY * 2);
        let since = engine.outage.as_ref().map(|outage| outage.since);
        engine.unreachable(UNREACHABLE.to_owned());
        assert_eq!(engine.outage.as_ref().map(|outage| outage.since), since);
    }

    #[test]
    fn unreachable_failures_between_successes_are_file_problems() {
        let mut engine = engine();
        engine.unreachable(UNREACHABLE.to_owned());
        let mut breaker = Breaker::default();
        settle_all(
            &mut engine,
            &mut breaker,
            vec![
                ("a", unreachable()),
                ("b", unreachable()),
                ("c", Ok(Vec::new())),
                ("d", unreachable()),
            ],
        );
        assert!(!breaker.halt.load(Ordering::Relaxed));
        assert_eq!(engine.conclude(&folders(), breaker), None);
        assert_eq!(engine.problems.len(), 3);
        assert!(engine.outage.is_none());
    }

    #[test]
    fn a_file_error_is_a_problem_with_its_code() {
        let mut engine = engine();
        let mut breaker = Breaker::default();
        let too_large = Failure::from(ApiError::Status {
            status: 413,
            reason: "Payload Too Large".to_owned(),
        });
        settle_all(&mut engine, &mut breaker, vec![("big", Err(too_large))]);
        let problem = engine
            .problems
            .get(Path::new("/sync/big"))
            .expect("problem");
        assert_eq!(problem.fault.code, "413");
        assert_eq!(problem.attempts, 1);
    }

    #[tokio::test]
    async fn retry_makes_the_chosen_problems_due_now() {
        let mut engine = engine();
        let mut breaker = Breaker::default();
        let failed = || Err(Failure::Error(Fault::now("local", "busy")));
        settle_all(
            &mut engine,
            &mut breaker,
            vec![("a", failed()), ("b", failed())],
        );
        engine.unreachable(UNREACHABLE.to_owned());
        let (mut output, _updates) = futures::channel::mpsc::channel(4);
        let chosen = PathBuf::from("/sync/a");
        engine
            .handle(Command::Retry(Some(vec![chosen.clone()])), &mut output)
            .await;
        let now = Instant::now();
        let due = |path: &Path| engine.problems.get(path).expect("problem").retry_at <= now;
        assert!(due(&chosen));
        assert!(!due(Path::new("/sync/b")));
        assert!(engine.outage.is_none());
    }

    async fn mapped_engine() -> (Engine, Sender<Update>) {
        let mut engine = engine();
        let (mut output, _updates) = futures::channel::mpsc::channel(4);
        engine
            .handle(
                Command::Map(Mapping {
                    remote: None,
                    local: Some(PathBuf::from("/sync")),
                }),
                &mut output,
            )
            .await;
        engine.reload = false;
        (engine, output)
    }

    #[tokio::test]
    async fn verify_reads_the_server_again_and_rehashes_the_folder() {
        let (mut engine, mut output) = mapped_engine().await;

        engine.handle(Command::Verify(None), &mut output).await;

        assert!(engine.reload);
        assert!(engine.verify.contains(&None));
    }

    #[tokio::test]
    async fn verify_of_a_folder_not_synced_does_nothing() {
        let (mut engine, mut output) = mapped_engine().await;
        let other = NodeId::from(uuid::Uuid::from_u128(7));

        engine
            .handle(Command::Verify(Some(other)), &mut output)
            .await;

        assert!(!engine.reload);
        assert!(engine.verify.is_empty());
    }

    #[tokio::test]
    async fn unmapping_drops_a_pending_verify() {
        let (mut engine, mut output) = mapped_engine().await;
        engine.handle(Command::Verify(None), &mut output).await;

        engine.handle(Command::Unmap(None), &mut output).await;

        assert!(engine.verify.is_empty());
    }

    fn folder_node(n: u128, name: &str) -> RemoteNode {
        RemoteNode {
            id: NodeId::from(uuid::Uuid::from_u128(n)),
            parent: None,
            kind: NodeKind::Folder,
            name: name.to_owned(),
            size: 0,
            sha256: None,
            updated_at: OffsetDateTime::UNIX_EPOCH,
        }
    }

    async fn with_photos(root: &Path) -> (Engine, Sender<Update>, NodeId) {
        let mut engine = engine();
        let (mut output, _updates) = futures::channel::mpsc::channel(16);
        let photos = folder_node(5, "Photos");
        let id = photos.id;
        engine.mirror.nodes.insert(id, photos);
        engine
            .handle(
                Command::Map(Mapping {
                    remote: None,
                    local: Some(root.to_path_buf()),
                }),
                &mut output,
            )
            .await;
        engine.reload = false;
        (engine, output, id)
    }

    #[tokio::test]
    async fn a_folder_changed_during_a_pass_ends_it_and_stops_its_transfers() {
        let (mut engine, _output, photos) = with_photos(Path::new("/sync")).await;
        let layout = engine.layout();
        let halt = AtomicBool::new(false);

        engine.hold(
            Some(Command::Exclude {
                remote: photos,
                files: LocalFiles::Keep,
            }),
            &layout,
            &halt,
        );

        assert!(halt.load(Ordering::Relaxed));
        assert!(queue::halted(
            &engine.progress,
            Path::new("/sync/Photos/a.jpg")
        ));
        assert!(!queue::halted(
            &engine.progress,
            Path::new("/sync/notes.txt")
        ));
        assert_eq!(engine.held.len(), 1);
        queue::clear_cancelled(&engine.progress);
        assert!(!queue::halted(
            &engine.progress,
            Path::new("/sync/Photos/a.jpg")
        ));
    }

    #[tokio::test]
    async fn a_retry_during_a_pass_waits_for_its_end() {
        let (mut engine, _output, _) = with_photos(Path::new("/sync")).await;
        let layout = engine.layout();
        let halt = AtomicBool::new(false);

        engine.hold(Some(Command::Retry(None)), &layout, &halt);

        assert!(!halt.load(Ordering::Relaxed));
        assert!(!queue::halted(
            &engine.progress,
            Path::new("/sync/Photos/a.jpg")
        ));
        assert_eq!(engine.held.len(), 1);
    }

    #[tokio::test]
    async fn the_app_going_away_ends_a_pass() {
        let (mut engine, _output, _) = with_photos(Path::new("/sync")).await;
        let layout = engine.layout();
        let halt = AtomicBool::new(false);

        engine.hold(None, &layout, &halt);

        assert!(halt.load(Ordering::Relaxed));
        assert!(engine.held.is_empty());
    }

    async fn synced_photos() -> (Engine, Sender<Update>, NodeId, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("home-space-exclude-{}", uuid::Uuid::new_v4()));
        let file = root.join("Photos").join("a.jpg");
        std::fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        std::fs::write(&file, "a").expect("file");
        let (engine, output, photos) = with_photos(&root).await;
        let base = Base::new(
            NodeId::from(uuid::Uuid::from_u128(6)),
            file,
            &LocalEntry {
                kind: NodeKind::File,
                size: 1,
                mtime: 0,
                sha256: Some("sha".to_owned()),
                unhashed: false,
            },
        );
        engine.store.put_base(&base).expect("base");
        (engine, output, photos, root)
    }

    #[tokio::test]
    async fn a_folder_set_to_not_sync_can_take_its_local_copy_along() {
        let (mut engine, mut output, photos, root) = synced_photos().await;

        let changed = engine
            .handle(
                Command::Exclude {
                    remote: photos,
                    files: LocalFiles::Remove,
                },
                &mut output,
            )
            .await;

        assert!(changed);
        assert!(!root.join("Photos").exists());
        assert!(engine.store.bases().expect("bases").is_empty());
        let mapping = engine.mappings.iter().find(|m| m.remote == Some(photos));
        assert_eq!(mapping.map(|m| m.local.clone()), Some(None));
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[tokio::test]
    async fn a_folder_set_to_not_sync_can_keep_its_local_copy() {
        let (mut engine, mut output, photos, root) = synced_photos().await;

        engine
            .handle(
                Command::Exclude {
                    remote: photos,
                    files: LocalFiles::Keep,
                },
                &mut output,
            )
            .await;

        assert!(root.join("Photos").join("a.jpg").exists());
        assert_eq!(engine.store.bases().expect("bases").len(), 1);
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[tokio::test]
    async fn a_folder_synced_again_is_read_again() {
        let (mut engine, mut output, photos) = with_photos(Path::new("/sync")).await;
        engine
            .handle(
                Command::Map(Mapping {
                    remote: Some(photos),
                    local: None,
                }),
                &mut output,
            )
            .await;
        assert!(engine.unread.is_empty());

        engine
            .handle(Command::Unmap(Some(photos)), &mut output)
            .await;

        assert!(engine.unread.contains(&photos));
        assert!(!engine.reload);
    }

    #[tokio::test]
    async fn a_folder_synced_elsewhere_is_read_on_its_own() {
        let (mut engine, mut output, photos) = with_photos(Path::new("/sync")).await;

        engine
            .handle(
                Command::Map(Mapping {
                    remote: Some(photos),
                    local: Some(PathBuf::from("/elsewhere")),
                }),
                &mut output,
            )
            .await;

        assert!(engine.unread.contains(&photos));
        assert!(!engine.reload);
    }

    #[tokio::test]
    async fn a_folder_no_mapping_reaches_is_not_read_when_it_stops_syncing() {
        let mut engine = engine();
        let (mut output, _updates) = futures::channel::mpsc::channel(16);
        let photos = folder_node(5, "Photos");
        let id = photos.id;
        engine.mirror.nodes.insert(id, photos);
        engine
            .handle(
                Command::Map(Mapping {
                    remote: Some(id),
                    local: Some(PathBuf::from("/photos")),
                }),
                &mut output,
            )
            .await;
        engine.unread.clear();

        engine.handle(Command::Unmap(Some(id)), &mut output).await;

        assert!(engine.unread.is_empty());
    }

    fn file_node(n: u128, parent: Option<NodeId>, name: &str) -> RemoteNode {
        RemoteNode {
            id: NodeId::from(uuid::Uuid::from_u128(n)),
            parent,
            kind: NodeKind::File,
            name: name.to_owned(),
            size: 1,
            sha256: Some(format!("sha-{n}")),
            updated_at: OffsetDateTime::UNIX_EPOCH,
        }
    }

    fn base_of(node: &RemoteNode, path: &str) -> Base {
        Base {
            node: node.id,
            path: PathBuf::from(path),
            kind: node.kind,
            sha256: node.sha256.clone(),
            size: u64::try_from(node.size).expect("a test size"),
            mtime: 0,
        }
    }

    #[tokio::test]
    async fn ignore_rules_follow_the_defaults_until_the_user_sets_them() {
        let (mut engine, mut output) = mapped_engine().await;
        assert!(engine.custom_ignore_rules.is_none());

        let changed = engine
            .handle(
                Command::SetIgnoreRules(Some("*.bak".to_owned())),
                &mut output,
            )
            .await;

        assert!(changed, "new rules start a pass");
        assert_eq!(engine.custom_ignore_rules.as_deref(), Some("*.bak"));
        assert_eq!(
            engine.store.ignore_rules().expect("stored").as_deref(),
            Some("*.bak")
        );
        assert!(!engine.ignore.ignores(Path::new(".git"), NodeKind::Folder));

        engine
            .handle(Command::SetIgnoreRules(None), &mut output)
            .await;

        assert!(engine.custom_ignore_rules.is_none());
        assert_eq!(engine.store.ignore_rules().expect("cleared"), None);
        assert!(engine.ignore.ignores(Path::new(".git"), NodeKind::Folder));
    }

    #[tokio::test]
    async fn invalid_ignore_rules_are_rejected_and_the_old_ones_kept() {
        let mut engine = engine();
        let (mut output, mut updates) = futures::channel::mpsc::channel(4);

        let changed = engine
            .handle(
                Command::SetIgnoreRules(Some("file[z-a]".to_owned())),
                &mut output,
            )
            .await;

        assert!(!changed);
        assert!(
            matches!(updates.try_recv(), Ok(Update::Rejected(reason)) if reason.starts_with("line 1: "))
        );
        assert_eq!(engine.store.ignore_rules().expect("untouched"), None);
        assert!(engine.ignore.ignores(Path::new(".git"), NodeKind::Folder));
    }

    #[tokio::test]
    async fn stored_rules_that_no_longer_parse_fall_back_to_the_defaults_with_a_warning() {
        let store = Store::in_memory().expect("store");
        store.set_ignore_rules(Some("file[z-a]")).expect("stored");

        let engine = Engine::load(
            Client::new("http://127.0.0.1:9"),
            store,
            Arc::new(Desktoplike),
        )
        .expect("the engine starts anyway");
        let (mut output, mut updates) = futures::channel::mpsc::channel(4);
        engine.report_now(&mut output).await;

        assert!(engine.ignore.ignores(Path::new(".git"), NodeKind::Folder));
        let Ok(Update::Status(status)) = updates.try_recv() else {
            panic!("a status");
        };
        let problem = status.ignore_rules_problem.as_deref().expect("a warning");
        assert!(problem.starts_with("line 1: "), "{problem}");
        assert_eq!(status.custom_ignore_rules.as_deref(), Some("file[z-a]"));
    }

    #[tokio::test]
    async fn new_rules_clear_the_warning_about_broken_stored_ones() {
        let store = Store::in_memory().expect("store");
        store.set_ignore_rules(Some("file[z-a]")).expect("stored");
        let mut engine = Engine::load(
            Client::new("http://127.0.0.1:9"),
            store,
            Arc::new(Desktoplike),
        )
        .expect("engine");
        let (mut output, _updates) = futures::channel::mpsc::channel(4);

        engine
            .handle(Command::SetIgnoreRules(None), &mut output)
            .await;

        assert!(engine.ignore_rules_problem.is_none());
        assert_eq!(engine.store.ignore_rules().expect("cleared"), None);
    }

    #[tokio::test]
    async fn the_engine_starts_with_the_stored_rules() {
        let store = Store::in_memory().expect("store");
        store.set_ignore_rules(Some("*.bak")).expect("stored");

        let engine = Engine::load(
            Client::new("http://127.0.0.1:9"),
            store,
            Arc::new(Desktoplike),
        )
        .expect("engine");

        assert!(engine.ignore.ignores(Path::new("old.bak"), NodeKind::File));
        assert!(
            !engine
                .ignore
                .ignores(Path::new(".DS_Store"), NodeKind::File)
        );
    }

    #[tokio::test]
    async fn a_synced_file_that_becomes_ignored_is_forgotten_and_left_on_both_sides() {
        let (mut engine, mut output) = mapped_engine().await;
        let kept = file_node(1, None, "notes.txt");
        let ignored = file_node(2, None, "old.bak");
        for node in [&kept, &ignored] {
            engine.mirror.nodes.insert(node.id, node.clone());
        }
        engine
            .store
            .put_base(&base_of(&kept, "/sync/notes.txt"))
            .expect("base");
        engine
            .store
            .put_base(&base_of(&ignored, "/sync/old.bak"))
            .expect("base");
        engine
            .handle(
                Command::SetIgnoreRules(Some("*.bak".to_owned())),
                &mut output,
            )
            .await;

        let layout = engine.layout();
        let bases = engine.forget_ignored(&layout, engine.store.bases().expect("bases"));
        let local = Scan {
            entries: HashMap::from([(
                PathBuf::from("/sync/notes.txt"),
                LocalEntry {
                    kind: NodeKind::File,
                    size: 1,
                    mtime: 0,
                    sha256: kept.sha256.clone(),
                    unhashed: false,
                },
            )]),
            ..Scan::default()
        };

        assert!(plan::plan(&layout, &local, &bases).is_empty());
        let remembered: Vec<NodeId> = engine
            .store
            .bases()
            .expect("bases")
            .iter()
            .map(|base| base.node)
            .collect();
        assert_eq!(remembered, [kept.id]);
    }
}
