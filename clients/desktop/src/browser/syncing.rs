use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Arc,
};

use iced::{
    Alignment, Element, Length, Task,
    widget::{Row, button, column, container, progress_bar, row, scrollable, text},
};

use client_core::{format::human_size, labels::HOME};
use protocol::{Node, NodeId, NodeKind};

use super::{
    Message as BrowserMessage,
    context_menu::Entry,
    parts::{self, alert_error, divider, ghost, outlined, small_outlined},
    sync_queue::RETRY_ALL,
    toolbar,
};
use crate::{
    ellipsis::ellipsized,
    icons::{ICON_SIZE, Icon, Tint},
    locale::short_date,
    sync::{
        self, Activity, Badge, Command, Commands, Gate, ItemState, LocalFiles, Mapping, Outage,
        Status,
    },
    theme, tray,
};

const STATUS_PADDING: [f32; 2] = [10.0, 12.0];
const STATUS_COMPACT_PADDING: f32 = 8.0;
const STATUS_GAP: f32 = 8.0;
const STATUS_SPACING: f32 = 6.0;
const STATUS_BAR: f32 = 6.0;
const CONFIRM_WIDTH: f32 = 500.0;
const CONFIRM_GAP: f32 = 8.0;
const SPACING: f32 = 10.0;
const NOTE_SIZE: f32 = 13.0;
const PATH_SIZE: f32 = 13.0;
const CARD_SPACING: f32 = 16.0;
const CARD_PADDING: [f32; 2] = [14.0, 16.0];
const CARD_TITLE_GAP: f32 = 2.0;
const ACTION_GAP: f32 = 4.0;
const SYNC_AGAIN: &str = "Sync again";
const STOP_SYNCING: &str = "Stop syncing";
const SET_TO_NOT_SYNC: &str = "Set to not sync";
const SHOW_ALL: &str = "Show all";
const RETRY_NOW: &str = "Retry now";
const VERIFY: &str = "Verify";
const VERIFYING: &str = "Verifying…";
/// The home folder, as the paths shown start with it.
const HOME_SHORT: &str = "~";
const DONT_SYNC: &str = "Don't sync";
const KEEP_LOCAL: &str = "Keep local files";
const TRASH_LOCAL: &str = "Move to trash";
const PAUSED: &str = "Sync paused";
const PAUSE: &str = "Pause";
const RESUME: &str = "Resume";
const PAUSED_NOTE: &str = "Syncing is paused: nothing moves until you resume it.";
const NOT_SYNCING: &str = "Nothing syncs on this computer";
/// Why the buttons that change what syncs are off.
const LOCKED_NOTE: &str = "Sync settings can be changed once the server check is done.";

#[derive(Debug, Clone)]
pub enum Message {
    /// A report of the sync engine.
    Engine(sync::Update),
    /// Asks for the local folder a remote folder (`None` for Home) syncs with.
    Pick(Option<NodeId>),
    Picked(Option<NodeId>, Option<PathBuf>),
    Measured(Confirm),
    /// Whether to go ahead with the picked folder.
    Confirm(bool),
    /// Asks what becomes of the local copy of a folder that is to stop syncing.
    Exclude(NodeId),
    /// The answer: set the folder to not sync, doing so with its local copy, or `None` to
    /// leave it syncing.
    Excluded(Option<LocalFiles>),
    Unmap(Option<NodeId>),
    OpenLocal(PathBuf),
    /// Tries the failed paths again now: these ones, or all of them with `None`.
    Retry(Option<Vec<PathBuf>>),
    /// Reads a synced folder (`None` for Home) from scratch on both sides.
    Verify(Option<NodeId>),
    /// Pauses the sync, or resumes it with `false`.
    Pause(bool),
}

/// What the browser has to do after a sync update.
pub enum Outcome {
    Task(Task<Message>),
    /// Something to tell the user.
    Error(String),
}

/// What the browser knows of the sync engine.
#[derive(Debug, Default)]
pub struct Syncing {
    commands: Option<Commands>,
    status: Arc<Status>,
    /// Closed while the user paused the sync.
    gate: Gate,
    /// A picked folder waiting for the user to confirm it.
    pub confirm: Option<Confirm>,
    /// A folder to stop syncing, waiting for the user to say what becomes of its local copy.
    pub leaving: Option<Leaving>,
    /// Why the last mapping was refused.
    pub notice: Option<String>,
}

/// A local folder picked for a remote one, shown before syncing starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirm {
    pub remote: Option<NodeId>,
    /// The remote folder's name.
    pub name: String,
    pub local: PathBuf,
    pub contents: Contents,
}

/// A folder synced through a folder above it, which the user is setting to not sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaving {
    pub remote: NodeId,
    /// The folder's name.
    pub name: String,
    /// Where its local copy is, when it has one.
    pub local: Option<PathBuf>,
}

/// What a local folder already holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Contents {
    pub files: u64,
    pub bytes: u64,
}

impl Syncing {
    pub fn status(&self) -> &Status {
        &self.status
    }

    /// What holds the sync back while it is paused, which the engine is given.
    pub fn gate(&self) -> Gate {
        self.gate.clone()
    }

    /// Whether the user paused the sync.
    pub fn is_paused(&self) -> bool {
        self.gate.is_closed()
    }

    /// How the tray icon tells how the sync is doing: a line stable enough not to change with
    /// every chunk moved, and a dot for a pause or a problem.
    pub fn tray_look(&self) -> tray::Look {
        let status = &*self.status;
        let Some(overall) = status.overall() else {
            return tray::Look {
                status: NOT_SYNCING.to_owned(),
                ..tray::Look::default()
            };
        };
        if self.is_paused() {
            let line = match status.pending {
                0 => PAUSED.to_owned(),
                pending => format!("{PAUSED} · {} waiting", plural(pending)),
            };
            return tray::Look {
                status: line,
                badge: tray::Badge::Paused,
                sync: tray::SyncControl::Paused,
                ..tray::Look::default()
            };
        }
        let (line, badge) = match overall {
            Badge::Synced => ("Up to date".to_owned(), tray::Badge::None),
            Badge::Pending => (
                format!("Syncing · {} left", plural(status.pending)),
                tray::Badge::None,
            ),
            Badge::Problem | Badge::Disabled => {
                let line = if status.outage.is_some() {
                    "Server unreachable".to_owned()
                } else if status.problems.is_empty() {
                    "Sync problem".to_owned()
                } else {
                    format!(
                        "Sync problem · {} could not be synced",
                        plural(status.problems.len())
                    )
                };
                (line, tray::Badge::Problem)
            }
        };
        tray::Look {
            status: line,
            badge,
            sync: tray::SyncControl::Running,
            ..tray::Look::default()
        }
    }

    /// Whether what syncs where cannot be changed now: while the engine reads what changed on
    /// the server, a new setting would wait for it to finish.
    pub fn locked(&self) -> bool {
        is_locked(&self.status)
    }

    /// Applies `message`; `listed` names a folder (not Home) the listing knows.
    pub fn update(
        &mut self,
        message: Message,
        listed: impl FnOnce(NodeId) -> Option<String>,
    ) -> Outcome {
        let changes = matches!(
            message,
            Message::Pick(_)
                | Message::Confirm(true)
                | Message::Exclude(_)
                | Message::Excluded(Some(_))
                | Message::Unmap(_)
        );
        if changes && self.locked() {
            return Outcome::Task(Task::none());
        }
        match message {
            Message::Engine(update) => match update {
                sync::Update::Ready(commands) => self.commands = Some(commands),
                sync::Update::Status(status) => self.status = status,
                sync::Update::Settled(_) => {}
                sync::Update::Rejected(reason) => {
                    self.notice = Some(reason.clone());
                    return Outcome::Error(format!("Could not sync there: {reason}"));
                }
            },
            Message::Pick(remote) => {
                let ask = crate::file_dialog::over_window(|dialog| {
                    dialog.set_title("Choose the local folder to sync with")
                });
                return Outcome::Task(ask.then(move |dialog| {
                    Task::perform(pick_folder(dialog), move |local| {
                        Message::Picked(remote, local)
                    })
                }));
            }
            Message::Picked(remote, Some(local)) => {
                let name = match remote {
                    None => HOME.to_owned(),
                    Some(id) => listed(id)
                        .or_else(|| self.status.names.get(&id).cloned())
                        .unwrap_or_else(|| "this folder".to_owned()),
                };
                return Outcome::Task(Task::perform(measure(local.clone()), move |contents| {
                    Message::Measured(Confirm {
                        remote,
                        name,
                        local,
                        contents,
                    })
                }));
            }
            Message::Picked(_, None) => {}
            Message::Measured(confirm) => self.confirm = Some(confirm),
            Message::Confirm(true) => self.confirmed(),
            Message::Confirm(false) => self.confirm = None,
            Message::Exclude(remote) => {
                let name = listed(remote)
                    .or_else(|| self.status.names.get(&remote).cloned())
                    .unwrap_or_else(|| "this folder".to_owned());
                self.leaving = Some(Leaving {
                    remote,
                    name,
                    local: self.status.location(Some(remote)).map(Path::to_path_buf),
                });
            }
            Message::Excluded(answer) => {
                if let (Some(leaving), Some(files)) = (self.leaving.take(), answer) {
                    self.send(Command::Exclude {
                        remote: leaving.remote,
                        files,
                    });
                }
            }
            Message::Unmap(remote) => self.send(Command::Unmap(remote)),
            Message::OpenLocal(path) => {
                if let Err(err) = reveal(&path) {
                    return Outcome::Error(err);
                }
            }
            Message::Retry(paths) => self.send(Command::Retry(paths)),
            Message::Verify(remote) => self.send(Command::Verify(remote)),
            Message::Pause(pause) => {
                self.gate.set_closed(pause);
                // A pass waits for the gate to open, and then for a reason to run.
                if !pause {
                    self.send(Command::Wake(0));
                }
            }
        }
        Outcome::Task(Task::none())
    }

    /// Starts syncing what was confirmed.
    fn confirmed(&mut self) {
        if let Some(confirm) = self.confirm.take() {
            self.notice = None;
            self.send(Command::Map(Mapping {
                remote: confirm.remote,
                local: Some(confirm.local),
            }));
        }
    }

    pub fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            commands.send(command);
        }
    }

    /// The entry opening the local copy of `selected` in the file manager, which the context menu
    /// shows under Open: only a single folder that syncs has one. Opening changes nothing, so it
    /// stays on while [`Syncing::locked`].
    pub fn open_entry(&self, selected: &[&Node]) -> Option<Entry> {
        let [node] = selected else {
            return None;
        };
        if node.kind != NodeKind::Folder {
            return None;
        }
        let id = Some(node.id);
        let local = match self.status.mapping(id) {
            Some(mapping) => mapping.local.clone()?,
            // A folder synced through a parent has a local copy too.
            None => self.status.location(id)?.to_path_buf(),
        };
        Some(Entry {
            icon: Icon::FolderOpen,
            label: "Open local folder",
            message: Some(BrowserMessage::Sync(Message::OpenLocal(local))),
        })
    }

    /// The sync entries of the context menu for `selected`, below the actions: only a single
    /// folder has any. Those that change what syncs are off while [`Syncing::locked`].
    pub fn entries(&self, selected: &[&Node]) -> Vec<Entry> {
        let [node] = selected else {
            return Vec::new();
        };
        if node.kind != NodeKind::Folder {
            return Vec::new();
        }
        let id = Some(node.id);
        match self
            .status
            .mapping(id)
            .map(|mapping| mapping.local.is_some())
        {
            Some(true) => vec![
                Entry {
                    icon: Icon::Sync,
                    label: "Change local folder…",
                    message: unless_locked(&self.status, Message::Pick(id)),
                },
                Entry {
                    icon: Icon::SyncDisabled,
                    label: STOP_SYNCING,
                    message: unless_locked(&self.status, Message::Unmap(id)),
                },
            ],
            Some(false) => vec![Entry {
                icon: Icon::Sync,
                label: SYNC_AGAIN,
                message: unless_locked(&self.status, Message::Unmap(id)),
            }],
            None => {
                let mut entries = vec![Entry {
                    icon: Icon::Sync,
                    label: "Sync to local folder…",
                    message: unless_locked(&self.status, Message::Pick(id)),
                }];
                // Only a folder synced through a parent can be left out of it.
                if self.status.badge(id).is_some() {
                    entries.push(Entry {
                        icon: Icon::SyncDisabled,
                        label: DONT_SYNC,
                        message: unless_locked(&self.status, Message::Exclude(node.id)),
                    });
                }
                entries
            }
        }
    }
}

/// The icon and tint of `badge`.
pub fn badge_icon(badge: Badge) -> (Icon, Tint) {
    match badge {
        Badge::Synced => (Icon::Synced, Tint::Success),
        Badge::Pending => (Icon::Sync, Tint::Accent),
        Badge::Problem => (Icon::Error, Tint::Danger),
        Badge::Disabled => (Icon::SyncDisabled, Tint::Muted),
    }
}

/// What the sidebar says about the sync.
struct Overview {
    icon: Icon,
    tint: Tint,
    title: &'static str,
    detail: Option<String>,
    /// How much of the work ahead is done, while there is some.
    progress: Option<f32>,
}

fn overview(status: &Status, paused: bool) -> Overview {
    let plain = |icon, tint, title, detail| Overview {
        icon,
        tint,
        title,
        detail,
        progress: None,
    };
    let busy = match status.activity {
        Activity::Checking => Some("Checking server…"),
        Activity::Scanning => Some("Scanning…"),
        Activity::Idle | Activity::Syncing => None,
    };
    if paused && status.overall().is_some() {
        let detail = (status.pending > 0).then(|| format!("{} waiting", plural(status.pending)));
        return plain(Icon::Pause, Tint::Muted, PAUSED, detail);
    }
    match (status.overall(), busy) {
        (_, Some(title)) if status.pending == 0 => plain(Icon::Sync, Tint::Accent, title, None),
        (None, _) => plain(
            Icon::Sync,
            Tint::Muted,
            "Sync",
            Some("Choose a local folder".to_owned()),
        ),
        (Some(Badge::Synced), _) => plain(Icon::Synced, Tint::Success, "Up to date", None),
        (Some(Badge::Pending), _) => Overview {
            progress: progress(status),
            ..plain(Icon::Sync, Tint::Accent, "Syncing", Some(work_left(status)))
        },
        (Some(Badge::Problem | Badge::Disabled), _) => match &status.outage {
            Some(outage) => plain(
                Icon::SyncProblem,
                Tint::Danger,
                "Server unreachable",
                Some(format!("Trying again at {}", short_date(outage.retry_at))),
            ),
            None => plain(
                Icon::SyncProblem,
                Tint::Danger,
                "Sync problem",
                (!status.problems.is_empty())
                    .then(|| format!("{} could not be synced", plural(status.problems.len()))),
            ),
        },
    }
}

/// "3 items · 18.4 MB left".
fn work_left(status: &Status) -> String {
    let items = plural(status.pending);
    match status.summary().bytes_left {
        0 => items,
        bytes => format!(
            "{items} · {} left",
            human_size(i64::try_from(bytes).unwrap_or(i64::MAX))
        ),
    }
}

/// How much of the bytes in the queue have moved.
fn progress(status: &Status) -> Option<f32> {
    let (done, size) = status
        .queue
        .iter()
        .filter(|item| !matches!(item.state, ItemState::Failed(_)))
        .fold((0, 0), |(done, size), item| {
            (done + item.done, size + item.size)
        });
    (size > 0).then(|| done as f32 / size as f32)
}

/// The sidebar's box summing up the sync, which opens its settings.
pub fn status_card(
    status: &Status,
    paused: bool,
    compact: bool,
    active: bool,
) -> Element<'_, BrowserMessage> {
    let overview = overview(status, paused);
    let open = BrowserMessage::OpenSyncSettings;
    if compact {
        let card = button(overview.icon.view(ICON_SIZE, overview.tint))
            .padding(STATUS_COMPACT_PADDING)
            .style(theme::status_card(active))
            .on_press(open);
        return toolbar::tip(card.into(), overview.title, "");
    }
    let mut card = column![
        row![
            overview.icon.view(ICON_SIZE, overview.tint),
            text(overview.title).font(theme::MEDIUM)
        ]
        .spacing(STATUS_GAP)
        .align_y(Alignment::Center)
    ]
    .spacing(STATUS_SPACING);
    if let Some(detail) = overview.detail {
        card = card.push(text(detail).size(NOTE_SIZE).style(theme::muted_text));
    }
    if let Some(done) = overview.progress {
        card = card.push(
            progress_bar(0.0..=1.0, done)
                .girth(STATUS_BAR)
                .style(theme::progress),
        );
    }
    button(card)
        .padding(STATUS_PADDING)
        .width(Length::Fill)
        .style(theme::status_card(active))
        .on_press(open)
        .into()
}

/// Asks before syncing a remote folder with the picked local folder, which can still be changed.
pub fn confirm<'a>(confirm: &'a Confirm, status: &Status) -> Element<'a, BrowserMessage> {
    let name = confirm.name.as_str();
    let local = container(
        row![
            Icon::FolderOpen.view(ICON_SIZE, Tint::Muted),
            ellipsized(
                display_path(&confirm.local),
                parts::ROW_SIZE,
                Alignment::Start
            )
            .width(Length::Fill),
        ]
        .spacing(CONFIRM_GAP)
        .align_y(Alignment::Center),
    )
    .padding(parts::FIELD_PADDING)
    .width(Length::Fill)
    .style(theme::field);
    let folder = row![
        local,
        outlined(
            None,
            "Choose folder…",
            Some(BrowserMessage::Sync(Message::Pick(confirm.remote)))
        ),
    ]
    .spacing(CONFIRM_GAP)
    .align_y(Alignment::Center);
    let instead = status
        .location(confirm.remote)
        .map(|current| format!(" instead of {}", display_path(current)))
        .unwrap_or_default();
    parts::dialog(
        CONFIRM_WIDTH,
        column![
            parts::dialog_title(format!("Sync “{name}” with this folder?")),
            parts::field("Local folder", folder, None),
            parts::alert_info(
                Icon::Info,
                format!(
                    "“{name}” and its subfolders sync here{instead}. You can change this later in \
                     Sync settings."
                ),
                None,
            ),
        ],
        [
            outlined(
                None,
                "Cancel",
                Some(BrowserMessage::Sync(Message::Confirm(false))),
            ),
            parts::primary(
                Some(Icon::Sync),
                "Sync",
                unless_locked(status, Message::Confirm(true)),
            ),
        ],
    )
}

/// Asks what becomes of the local copy of a folder that is to stop syncing: it can stay as it
/// is, or go to the trash.
pub fn leave<'a>(leaving: &'a Leaving, status: &Status) -> Element<'a, BrowserMessage> {
    let name = leaving.name.as_str();
    let copy = match &leaving.local {
        Some(local) => format!("Its local copy in {}", display_path(local)),
        None => "Its local copy".to_owned(),
    };
    let mut lines = column![
        parts::dialog_title(format!("Don't sync “{name}”?")),
        text(format!(
            "“{name}” stays on the server, but no longer syncs with this computer. {copy} can stay as it is, or go to the trash."
        )),
    ];
    if is_locked(status) {
        lines = lines.push(parts::alert_info(Icon::Info, LOCKED_NOTE, None));
    }
    parts::dialog(
        CONFIRM_WIDTH,
        lines,
        [
            outlined(
                None,
                "Cancel",
                Some(BrowserMessage::Sync(Message::Excluded(None))),
            ),
            outlined(
                None,
                KEEP_LOCAL,
                unless_locked(status, Message::Excluded(Some(LocalFiles::Keep))),
            ),
            parts::danger(
                TRASH_LOCAL,
                unless_locked(status, Message::Excluded(Some(LocalFiles::Remove))),
            ),
        ],
    )
}

/// Whether what syncs where cannot be changed with `status`: see [`Syncing::locked`].
fn is_locked(status: &Status) -> bool {
    status.activity == Activity::Checking
}

/// `message` as a sync message, or `None` (a disabled control) while [`is_locked`].
fn unless_locked(status: &Status, message: Message) -> Option<BrowserMessage> {
    (!is_locked(status)).then_some(BrowserMessage::Sync(message))
}

/// Counts the files under `path` and their size.
pub async fn measure(path: PathBuf) -> Contents {
    tokio::task::spawn_blocking(move || {
        let mut contents = Contents::default();
        let mut pending = vec![path];
        while let Some(dir) = pending.pop() {
            let Ok(listing) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in listing.flatten() {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if meta.is_dir() {
                    pending.push(entry.path());
                } else if meta.is_file() {
                    contents.files += 1;
                    contents.bytes += meta.len();
                }
            }
        }
        contents
    })
    .await
    .unwrap_or_default()
}

/// What the sync settings' top line offers: pausing or resuming the sync, when anything syncs,
/// and reading Home again from scratch, when it syncs.
pub fn settings_action(status: &Status, paused: bool) -> Element<'_, BrowserMessage> {
    let mut actions = row![].spacing(ACTION_GAP).align_y(Alignment::Center);
    if status.overall().is_some() {
        actions = actions.push(if paused {
            outlined(
                Some(Icon::Resume),
                RESUME,
                Some(BrowserMessage::Sync(Message::Pause(false))),
            )
        } else {
            outlined(
                Some(Icon::Pause),
                PAUSE,
                Some(BrowserMessage::Sync(Message::Pause(true))),
            )
        });
    }
    if let Some(Mapping { local: Some(_), .. }) = status.mapping(None) {
        let verifying = status.is_verifying(None);
        actions = actions.push(outlined(
            Some(Icon::Synced),
            verify_label(verifying),
            (!verifying).then_some(verify(None)),
        ));
    }
    actions.into()
}

/// The sync settings: what went wrong, and what syncs where. In a window too narrow for a row's
/// buttons next to its text, as with `stacked`, they go under it.
pub fn settings<'a>(
    status: &'a Status,
    paused: bool,
    notice: Option<&'a str>,
    stacked: bool,
) -> Element<'a, BrowserMessage> {
    let mut page = column![].spacing(CARD_SPACING);
    if paused && status.overall().is_some() {
        let resume = small_outlined(RESUME, Some(BrowserMessage::Sync(Message::Pause(false))));
        page = page.push(parts::alert_info(Icon::Pause, PAUSED_NOTE, Some(resume)));
    }
    if is_locked(status) {
        page = page.push(parts::alert_info(Icon::Info, LOCKED_NOTE, None));
    }
    for error in status.error.as_deref().into_iter().chain(notice) {
        page = page.push(alert_error(Icon::SyncProblem, error, None));
    }
    if let Some(outage) = &status.outage {
        let retry = small_outlined(RETRY_NOW, Some(BrowserMessage::Sync(Message::Retry(None))));
        page = page.push(alert_error(
            Icon::SyncProblem,
            outage_text(outage),
            Some(retry),
        ));
    }
    page = page.push(local_folder_card(status, stacked));
    page = page.push(own_settings_card(status, stacked));
    if !status.problems.is_empty() {
        page = page.push(problems_card(status));
    }
    scrollable(page).height(Length::Fill).into()
}

fn card<'a>(
    title: impl text::IntoFragment<'a>,
    note: impl text::IntoFragment<'a>,
    action: Option<Element<'a, BrowserMessage>>,
    rows: Vec<Element<'a, BrowserMessage>>,
) -> Element<'a, BrowserMessage> {
    let head = row![
        column![
            text(title).font(theme::MEDIUM),
            text(note).size(NOTE_SIZE).style(theme::muted_text)
        ]
        .spacing(CARD_TITLE_GAP)
        .width(Length::Fill)
    ]
    .push(action)
    .spacing(SPACING)
    .align_y(Alignment::Center);
    let mut card = column![container(head).padding(CARD_PADDING)];
    for row in rows {
        card = card
            .push(divider())
            .push(container(row).padding(CARD_PADDING));
    }
    container(card)
        .width(Length::Fill)
        .style(theme::card)
        .into()
}

/// A row of a card: an icon and text, then what can be done about it.
fn card_row<'a>(
    icon: Element<'a, BrowserMessage>,
    text: Element<'a, BrowserMessage>,
    actions: Row<'a, BrowserMessage>,
    stacked: bool,
) -> Element<'a, BrowserMessage> {
    let line = row![icon, text].spacing(SPACING).align_y(Alignment::Center);
    let actions = actions.spacing(ACTION_GAP).align_y(Alignment::Center);
    if stacked {
        column![line, actions].spacing(SPACING).into()
    } else {
        row![line.width(Length::Fill), actions]
            .spacing(SPACING)
            .align_y(Alignment::Center)
            .into()
    }
}

/// Where Home syncs on this computer.
fn local_folder_card(status: &Status, stacked: bool) -> Element<'_, BrowserMessage> {
    let open = |message: Message| BrowserMessage::Sync(message);
    let actions = match status.mapping(None).map(|mapping| &mapping.local) {
        None => row![outlined(
            None,
            "Choose folder…",
            unless_locked(status, Message::Pick(None))
        )],
        Some(None) => row![ghost(
            None,
            SYNC_AGAIN,
            unless_locked(status, Message::Unmap(None))
        )],
        Some(Some(local)) => row![
            ghost(
                Some(Icon::Web),
                "Open local folder",
                Some(open(Message::OpenLocal(local.clone())))
            ),
            ghost(
                None,
                STOP_SYNCING,
                unless_locked(status, Message::Unmap(None))
            ),
            outlined(
                None,
                "Change local folder…",
                unless_locked(status, Message::Pick(None))
            ),
        ],
    };
    let where_it_is: Element<'_, BrowserMessage> =
        match status.mapping(None).map(|mapping| mapping.local.as_deref()) {
            Some(Some(local)) => text(display_path(local))
                .size(PATH_SIZE)
                .font(theme::MONO)
                .width(Length::Fill)
                .into(),
            Some(None) => text(SET_TO_NOT_SYNC)
                .style(theme::muted_text)
                .width(Length::Fill)
                .into(),
            None => text("Not synced")
                .style(theme::muted_text)
                .width(Length::Fill)
                .into(),
        };
    card(
        "Local folder",
        format!("{HOME} syncs into this folder on this computer."),
        None,
        vec![card_row(
            Icon::FolderOpen.view(ICON_SIZE, Tint::Accent),
            where_it_is,
            actions,
            stacked,
        )],
    )
}

/// The folders that sync somewhere else than through Home, or not at all.
fn own_settings_card(status: &Status, stacked: bool) -> Element<'_, BrowserMessage> {
    let mut mappings: Vec<(String, &Mapping)> = status
        .mappings
        .iter()
        .filter_map(|mapping| mapping.remote.map(|id| (folder_name(status, id), mapping)))
        .collect();
    mappings.sort_by(|(a, _), (b, _)| a.cmp(b));
    let rows = mappings
        .into_iter()
        .map(|(name, mapping)| own_setting_row(name, mapping, status, stacked))
        .collect();
    card(
        "Folders with their own setting",
        "Right-click a folder to sync it to a location of its own, or to leave it out.",
        None,
        rows,
    )
}

fn own_setting_row<'a>(
    name: String,
    mapping: &'a Mapping,
    status: &'a Status,
    stacked: bool,
) -> Element<'a, BrowserMessage> {
    let remote = mapping.remote;
    let open = |message: Message| Some(BrowserMessage::Sync(message));
    let (icon, target, actions) = match &mapping.local {
        Some(local) => {
            let verifying = status.is_verifying(remote);
            (
                Icon::Folder.view(ICON_SIZE, Tint::Accent),
                format!("Syncs to {}", display_path(local)),
                row![
                    ghost(None, "Open", open(Message::OpenLocal(local.clone()))),
                    ghost(
                        None,
                        verify_label(verifying),
                        (!verifying).then_some(verify(remote))
                    ),
                    ghost(
                        None,
                        "Change…",
                        unless_locked(status, Message::Pick(remote))
                    ),
                    ghost(
                        None,
                        STOP_SYNCING,
                        unless_locked(status, Message::Unmap(remote))
                    ),
                ],
            )
        }
        None => (
            Icon::FolderOutline.view(ICON_SIZE, Tint::AccentFaded),
            SET_TO_NOT_SYNC.to_owned(),
            row![ghost(
                None,
                SYNC_AGAIN,
                unless_locked(status, Message::Unmap(remote))
            )],
        ),
    };
    let text = column![
        text(name),
        text(target).size(NOTE_SIZE).style(theme::muted_text)
    ]
    .width(Length::Fill)
    .into();
    card_row(icon, text, actions, stacked)
}

/// How many paths could not be synced, with the way to the queue that lists them.
fn problems_card(status: &Status) -> Element<'_, BrowserMessage> {
    let actions = row![
        ghost(
            Some(Icon::Refresh),
            RETRY_ALL,
            Some(BrowserMessage::Sync(Message::Retry(None)))
        ),
        outlined(None, SHOW_ALL, Some(BrowserMessage::OpenSyncQueue)),
    ]
    .spacing(ACTION_GAP);
    card(
        format!("{} could not be synced", plural(status.problems.len())),
        "The sync queue lists them with what went wrong.",
        Some(actions.into()),
        Vec::new(),
    )
}

fn verify(remote: Option<NodeId>) -> BrowserMessage {
    BrowserMessage::Sync(Message::Verify(remote))
}

fn verify_label(verifying: bool) -> &'static str {
    if verifying { VERIFYING } else { VERIFY }
}

/// "Cannot reach the server since …: why. Trying again at …".
fn outage_text(outage: &Outage) -> String {
    format!(
        "Cannot reach the server since {}: {}. Trying again at {}.",
        short_date(outage.since),
        outage.reason,
        short_date(outage.retry_at)
    )
}

fn folder_name(status: &Status, id: NodeId) -> String {
    status
        .names
        .get(&id)
        .cloned()
        .unwrap_or_else(|| "A removed folder".to_owned())
}

fn plural(count: usize) -> String {
    if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{count} items")
    }
}

/// `path` for display, with the home folder shortened to `~`.
pub fn display_path(path: &Path) -> String {
    match std::env::home_dir()
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(rest) if rest.as_os_str().is_empty() => HOME_SHORT.to_owned(),
        Some(rest) => Path::new(HOME_SHORT).join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

/// Opens `path` in the system's file manager.
pub fn reveal(path: &Path) -> Result<(), String> {
    open_external(path.as_os_str(), &path.display().to_string())
}

/// Opens `url` in the default web browser.
pub fn open_url(url: &str) -> Result<(), String> {
    open_external(OsStr::new(url), url)
}

/// Hands `target` to the system to open; `name` is what an error calls it.
fn open_external(target: &OsStr, name: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    const OPENER: &str = "open";
    #[cfg(target_os = "windows")]
    const OPENER: &str = "explorer";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    const OPENER: &str = "xdg-open";
    std::process::Command::new(OPENER)
        .arg(target)
        .spawn()
        .map(drop)
        .map_err(|err| format!("could not open {name}: {err}"))
}

/// Asks for the local folder to sync with.
pub async fn pick_folder(dialog: rfd::AsyncFileDialog) -> Option<PathBuf> {
    // A single pick reads the panel's URL, which on macOS can be the parent of a folder that
    // was just created in the panel; the list of selected folders is reliable.
    dialog
        .pick_folders()
        .await?
        .into_iter()
        .next()
        .map(|folder| folder.path().to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use time::OffsetDateTime;
    use uuid::Uuid;

    use super::*;

    fn folder(n: u128) -> Node {
        Node {
            id: NodeId(Uuid::from_u128(n)),
            parent_id: None,
            kind: NodeKind::Folder,
            name: format!("f{n}"),
            size: 0,
            sha256: None,
            mime: "inode/directory".to_owned(),
            version: 1,
            created_at: OffsetDateTime::UNIX_EPOCH,
            updated_at: OffsetDateTime::UNIX_EPOCH,
            edited_on: None,
        }
    }

    fn syncing(mappings: Vec<Mapping>, badges: Vec<(Node, Badge)>) -> Syncing {
        Syncing {
            status: Arc::new(Status {
                mappings,
                badges: badges
                    .into_iter()
                    .map(|(node, badge)| (Some(node.id), badge))
                    .collect(),
                names: HashMap::new(),
                ..Status::default()
            }),
            ..Syncing::default()
        }
    }

    fn labels(syncing: &Syncing, node: &Node) -> Vec<&'static str> {
        syncing
            .entries(&[node])
            .into_iter()
            .map(|entry| entry.label)
            .collect()
    }

    #[test]
    fn an_unsynced_folder_can_only_be_synced() {
        let node = folder(1);
        assert_eq!(
            labels(&syncing(vec![], vec![]), &node),
            ["Sync to local folder…"]
        );
    }

    #[test]
    fn a_folder_synced_through_its_parent_can_be_left_out() {
        let node = folder(1);
        let syncing = syncing(vec![], vec![(node.clone(), Badge::Synced)]);
        assert_eq!(
            labels(&syncing, &node),
            ["Sync to local folder…", "Don't sync"]
        );
    }

    #[test]
    fn a_folder_synced_through_its_parent_can_be_opened() {
        let node = folder(1);
        let mut syncing = checking(syncing(vec![], vec![(node.clone(), Badge::Synced)]));
        let mut status = (*syncing.status).clone();
        status
            .locations
            .insert(Some(node.id), PathBuf::from("/sync/f1"));
        syncing.status = Arc::new(status);

        let open = syncing.open_entry(&[&node]).expect("opens");

        // Opening changes nothing, so it stays on while the server is checked.
        assert!(matches!(
            &open.message,
            Some(BrowserMessage::Sync(Message::OpenLocal(path))) if path == Path::new("/sync/f1")
        ));
    }

    #[test]
    fn a_mapped_folder_can_be_opened_moved_or_stopped() {
        let node = folder(1);
        let mapping = Mapping {
            remote: Some(node.id),
            local: Some(PathBuf::from("/sync")),
        };
        let syncing = syncing(vec![mapping], vec![]);
        assert!(syncing.open_entry(&[&node]).is_some());
        assert_eq!(
            labels(&syncing, &node),
            ["Change local folder…", "Stop syncing"]
        );
    }

    #[test]
    fn a_folder_set_to_not_sync_can_sync_again() {
        let node = folder(1);
        let mapping = Mapping {
            remote: Some(node.id),
            local: None,
        };
        let syncing = syncing(vec![mapping], vec![]);
        assert!(syncing.open_entry(&[&node]).is_none());
        assert_eq!(labels(&syncing, &node), ["Sync again"]);
    }

    fn checking(syncing: Syncing) -> Syncing {
        let status = Status {
            activity: Activity::Checking,
            ..(*syncing.status).clone()
        };
        Syncing {
            status: Arc::new(status),
            ..syncing
        }
    }

    #[test]
    fn what_syncs_where_cannot_change_while_the_server_is_checked() {
        let node = folder(1);
        let syncing = checking(syncing(vec![], vec![(node.clone(), Badge::Synced)]));

        let entries = syncing.entries(&[&node]);

        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| entry.message.is_none()));
    }

    #[test]
    fn a_synced_folder_can_still_be_opened_while_the_server_is_checked() {
        let node = folder(1);
        let mapping = Mapping {
            remote: Some(node.id),
            local: Some(PathBuf::from("/sync")),
        };
        let syncing = checking(syncing(vec![mapping], vec![]));

        let open = syncing.open_entry(&[&node]).expect("opens");
        assert!(open.message.is_some());
        let entries = syncing.entries(&[&node]);
        assert!(entries.iter().all(|entry| entry.message.is_none()));
    }

    #[test]
    fn dont_sync_asks_about_the_local_copy() {
        let node = folder(1);
        let mut syncing = syncing(vec![], vec![(node.clone(), Badge::Synced)]);
        let mut status = (*syncing.status).clone();
        status
            .locations
            .insert(Some(node.id), PathBuf::from("/sync/f1"));
        syncing.status = Arc::new(status);

        let _ = syncing.update(Message::Exclude(node.id), |_| Some("Photos".to_owned()));

        let leaving = syncing.leaving.clone().expect("asks");
        assert_eq!(leaving.name, "Photos");
        assert_eq!(leaving.local.as_deref(), Some(Path::new("/sync/f1")));
        let mut ui = iced_test::simulator(leave(&leaving, syncing.status()));
        assert!(ui.find(KEEP_LOCAL).is_ok());
        assert!(ui.find(TRASH_LOCAL).is_ok());
        let _ = syncing.update(Message::Excluded(Some(LocalFiles::Keep)), |_| None);
        assert!(syncing.leaving.is_none());
    }

    #[test]
    fn dont_sync_can_be_cancelled() {
        let node = folder(1);
        let mut syncing = syncing(vec![], vec![(node.clone(), Badge::Synced)]);
        let _ = syncing.update(Message::Exclude(node.id), |_| None);

        let _ = syncing.update(Message::Excluded(None), |_| None);

        assert!(syncing.leaving.is_none());
    }

    #[test]
    fn nothing_is_set_to_not_sync_while_the_server_is_checked() {
        let node = folder(1);
        let mut syncing = checking(syncing(vec![], vec![(node.clone(), Badge::Synced)]));

        let _ = syncing.update(Message::Exclude(node.id), |_| None);

        assert!(syncing.leaving.is_none());
    }

    #[test]
    fn the_settings_say_why_they_are_off_while_the_server_is_checked() {
        let mut status = Status {
            mappings: vec![Mapping {
                remote: None,
                local: Some(PathBuf::from("/sync")),
            }],
            ..Status::default()
        };
        assert!(!page_shows(&status, LOCKED_NOTE));
        status.activity = Activity::Checking;
        assert!(page_shows(&status, LOCKED_NOTE));
    }

    #[test]
    fn several_selected_nodes_have_no_sync_entries() {
        let (a, b) = (folder(1), folder(2));
        assert!(syncing(vec![], vec![]).entries(&[&a, &b]).is_empty());
    }

    fn page_shows(status: &Status, label: &str) -> bool {
        iced_test::simulator(settings(status, false, None, false))
            .find(label)
            .is_ok()
    }

    #[test]
    fn an_unsynced_home_offers_to_choose_a_folder() {
        let status = Status::default();
        assert!(page_shows(&status, "Not synced"));
        assert!(page_shows(&status, "Choose folder…"));
    }

    #[test]
    fn a_synced_home_can_be_opened_changed_or_stopped() {
        let status = Status {
            mappings: vec![Mapping {
                remote: None,
                local: Some(PathBuf::from("/sync")),
            }],
            ..Status::default()
        };
        assert!(page_shows(&status, "/sync"));
        assert!(page_shows(&status, "Open local folder"));
        assert!(page_shows(&status, "Change local folder…"));
        assert!(page_shows(&status, STOP_SYNCING));
        assert!(
            iced_test::simulator(settings_action(&status, false))
                .find(VERIFY)
                .is_ok()
        );
    }

    #[test]
    fn verify_needs_a_synced_home() {
        let status = Status::default();
        assert!(
            iced_test::simulator(settings_action(&status, false))
                .find(VERIFY)
                .is_err()
        );
    }

    fn synced_home() -> Status {
        Status {
            mappings: vec![Mapping {
                remote: None,
                local: Some(PathBuf::from("/sync")),
            }],
            ..Status::default()
        }
    }

    #[test]
    fn a_running_sync_can_be_paused_and_a_paused_one_resumed() {
        let status = synced_home();
        let mut ui = iced_test::simulator(settings_action(&status, false));
        ui.click(PAUSE).expect("pause is offered");
        assert!(
            ui.into_messages()
                .any(|message| matches!(message, BrowserMessage::Sync(Message::Pause(true))))
        );
        let mut ui = iced_test::simulator(settings_action(&status, true));
        ui.click(RESUME).expect("resume is offered");
        assert!(
            ui.into_messages()
                .any(|message| matches!(message, BrowserMessage::Sync(Message::Pause(false))))
        );
        assert!(
            iced_test::simulator(settings(&status, true, None, false))
                .find(PAUSED_NOTE)
                .is_ok()
        );
    }

    #[test]
    fn nothing_to_pause_while_nothing_syncs() {
        let status = Status::default();
        assert!(
            iced_test::simulator(settings_action(&status, false))
                .find(PAUSE)
                .is_err()
        );
    }

    #[test]
    fn the_tray_tells_how_the_sync_is_doing() {
        let mut syncing = Syncing::default();
        assert_eq!(syncing.tray_look().sync, tray::SyncControl::None);

        syncing.status = Arc::new(Status {
            pending: 3,
            ..synced_home()
        });
        let look = syncing.tray_look();
        assert_eq!(look.status, "Syncing · 3 items left");
        assert_eq!(look.badge, tray::Badge::None);
        assert_eq!(look.sync, tray::SyncControl::Running);

        let _ = syncing.update(Message::Pause(true), |_| None);
        assert!(syncing.is_paused());
        assert!(syncing.gate().is_closed());
        let look = syncing.tray_look();
        assert_eq!(look.status, "Sync paused · 3 items waiting");
        assert_eq!(look.badge, tray::Badge::Paused);
        assert_eq!(look.sync, tray::SyncControl::Paused);

        let _ = syncing.update(Message::Pause(false), |_| None);
        syncing.status = Arc::new(Status {
            problems: vec![(PathBuf::from("/sync/a"), sync::Fault::now("502", "boom"))],
            ..synced_home()
        });
        let look = syncing.tray_look();
        assert_eq!(look.status, "Sync problem · 1 item could not be synced");
        assert_eq!(look.badge, tray::Badge::Problem);
    }

    #[test]
    fn a_folder_left_out_can_sync_again_and_a_synced_one_can_stop() {
        let (left_out, own) = (folder(1), folder(2));
        let status = Status {
            mappings: vec![
                Mapping {
                    remote: Some(left_out.id),
                    local: None,
                },
                Mapping {
                    remote: Some(own.id),
                    local: Some(PathBuf::from("/photos")),
                },
            ],
            names: HashMap::from([
                (left_out.id, "Skip".to_owned()),
                (own.id, "Images".to_owned()),
            ]),
            ..Status::default()
        };
        assert!(page_shows(&status, SET_TO_NOT_SYNC));
        assert!(page_shows(&status, SYNC_AGAIN));
        assert!(page_shows(&status, "Syncs to /photos"));
        assert!(page_shows(&status, STOP_SYNCING));
    }

    #[test]
    fn what_failed_leads_to_the_queue() {
        let status = Status {
            problems: vec![(PathBuf::from("/sync/a"), sync::Fault::now("502", "boom"))],
            ..Status::default()
        };
        assert!(page_shows(&status, "1 item could not be synced"));
        let mut ui = iced_test::simulator(settings(&status, false, None, false));
        ui.click(SHOW_ALL).expect("the button is shown");
        assert!(
            ui.into_messages()
                .any(|message| matches!(message, BrowserMessage::OpenSyncQueue))
        );
    }

    #[test]
    fn the_overall_state_is_the_worst_one() {
        let mapped = vec![Mapping {
            remote: None,
            local: Some(PathBuf::from("/sync")),
        }];
        let mut status = Status::default();
        assert_eq!(status.overall(), None);
        status.mappings = mapped;
        assert_eq!(status.overall(), Some(Badge::Synced));
        status.pending = 2;
        assert_eq!(status.overall(), Some(Badge::Pending));
        status.problems = vec![(PathBuf::from("/sync/a"), sync::Fault::now("local", "boom"))];
        assert_eq!(status.overall(), Some(Badge::Problem));
    }

    #[test]
    fn paths_in_the_home_folder_are_shortened() {
        let home = std::env::home_dir().expect("a home folder");
        let short = Path::new(HOME_SHORT).join("Sync").join("Photos");
        assert_eq!(
            display_path(&home.join("Sync").join("Photos")),
            short.display().to_string()
        );
        assert_eq!(display_path(&home), "~");
        assert_eq!(display_path(Path::new("/Volumes/Ext")), "/Volumes/Ext");
    }
}
