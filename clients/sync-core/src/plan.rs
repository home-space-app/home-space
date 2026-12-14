use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

use protocol::{NodeId, NodeKind};

use super::{
    layout::Layout,
    model::{Base, LocalEntry, RemoteNode, rebased},
    scan::Scan,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    MoveLocal {
        node: NodeId,
        from: PathBuf,
        to: PathBuf,
    },
    MoveRemote {
        node: NodeId,
        from: PathBuf,
        to: PathBuf,
    },
    CreateLocalDir {
        node: NodeId,
        path: PathBuf,
    },
    CreateRemoteDir {
        path: PathBuf,
    },
    Download {
        node: RemoteNode,
        path: PathBuf,
        expect: Option<LocalEntry>,
    },
    Upload {
        node: Option<NodeId>,
        path: PathBuf,
        local: LocalEntry,
    },
    Adopt {
        node: NodeId,
        path: PathBuf,
        local: LocalEntry,
    },
    DeleteRemote {
        node: NodeId,
        path: PathBuf,
    },
    TrashLocal {
        node: NodeId,
        path: PathBuf,
        expect: LocalEntry,
    },
    RemoveLocalDir {
        node: NodeId,
        path: PathBuf,
    },
    Forget {
        node: NodeId,
    },
    Blocked {
        path: PathBuf,
        reason: String,
    },
}

impl Action {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::MoveLocal { to, .. } | Self::MoveRemote { to, .. } => Some(to),
            Self::CreateLocalDir { path, .. }
            | Self::CreateRemoteDir { path }
            | Self::Download { path, .. }
            | Self::Upload { path, .. }
            | Self::Adopt { path, .. }
            | Self::DeleteRemote { path, .. }
            | Self::TrashLocal { path, .. }
            | Self::RemoveLocalDir { path, .. }
            | Self::Blocked { path, .. } => Some(path),
            Self::Forget { .. } => None,
        }
    }

    pub fn phase(&self) -> Phase {
        match self {
            Self::MoveLocal { .. } | Self::MoveRemote { .. } => Phase::Move,
            Self::CreateLocalDir { .. } | Self::CreateRemoteDir { .. } => Phase::Create,
            Self::Download { .. }
            | Self::Upload { .. }
            | Self::Adopt { .. }
            | Self::Forget { .. }
            | Self::Blocked { .. } => Phase::Transfer,
            Self::DeleteRemote { .. } | Self::TrashLocal { .. } | Self::RemoveLocalDir { .. } => {
                Phase::Delete
            }
        }
    }

    fn keeps(&self) -> bool {
        !matches!(
            self,
            Self::DeleteRemote { .. }
                | Self::TrashLocal { .. }
                | Self::RemoveLocalDir { .. }
                | Self::Forget { .. }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Move,
    Create,
    Transfer,
    Delete,
}

#[cfg(test)]
pub fn plan(layout: &Layout, scan: &Scan, bases: &[Base]) -> Vec<Action> {
    plan_with(layout, scan, bases, false)
}

pub fn plan_with(
    layout: &Layout,
    scan: &Scan,
    bases: &[Base],
    restore_missing: bool,
) -> Vec<Action> {
    let mut work = Work {
        restore_missing,
        layout,
        scan,
        remote: layout.entries.clone(),
        local: scan.entries.clone(),
        bases: bases.iter().map(|base| (base.node, base.clone())).collect(),
        actions: Vec::new(),
    };
    work.remote_moves();
    if !restore_missing {
        work.local_folder_moves();
        work.local_moves();
    }
    work.compare();
    work.create_missing_parents();
    work.keep_needed_folders();
    let mut actions = work.actions;
    actions.sort_by(|a, b| {
        let depth = |action: &Action| action.path().map_or(0, |path| path.components().count());
        let order = match a.phase() {
            Phase::Delete => depth(b).cmp(&depth(a)),
            _ => depth(a).cmp(&depth(b)),
        };
        a.phase()
            .cmp(&b.phase())
            .then(order)
            .then_with(|| a.path().cmp(&b.path()))
    });
    actions
}

struct Work<'a> {
    restore_missing: bool,
    layout: &'a Layout,
    scan: &'a Scan,
    remote: HashMap<PathBuf, RemoteNode>,
    local: HashMap<PathBuf, LocalEntry>,
    bases: HashMap<NodeId, Base>,
    actions: Vec<Action>,
}

impl Work<'_> {
    fn in_scope(&self, path: &Path) -> bool {
        self.layout.covers(path) && !self.scan.is_blind(path)
    }

    fn bases_by_depth(&self) -> Vec<NodeId> {
        let mut bases: Vec<&Base> = self.bases.values().collect();
        bases.sort_by(|a, b| {
            a.path
                .components()
                .count()
                .cmp(&b.path.components().count())
                .then_with(|| a.path.cmp(&b.path))
        });
        bases.into_iter().map(|base| base.node).collect()
    }

    fn remote_moves(&mut self) {
        for id in self.bases_by_depth() {
            let Some(base) = self.bases.get(&id) else {
                continue;
            };
            let from = base.path.clone();
            let Some(to) = self.layout.paths.get(&id).cloned() else {
                continue;
            };
            if to == from || !self.in_scope(&from) || !self.in_scope(&to) {
                continue;
            }
            let Some(local) = self.local.get(&from) else {
                continue;
            };
            if local.kind != base.kind || self.local.contains_key(&to) {
                continue;
            }
            self.actions.push(Action::MoveLocal {
                node: id,
                from: from.clone(),
                to: to.clone(),
            });
            self.local = std::mem::take(&mut self.local)
                .into_iter()
                .map(|(path, entry)| (rebased(&path, &from, &to).unwrap_or(path), entry))
                .collect();
            for base in self.bases.values_mut() {
                if let Some(path) = rebased(&base.path, &from, &to) {
                    base.path = path;
                }
            }
        }
    }

    fn local_folder_moves(&mut self) {
        let unknown = self.unknown_files();
        for id in self.bases_by_depth() {
            let Some(base) = self.bases.get(&id) else {
                continue;
            };
            let from = base.path.clone();
            let unchanged_remote = self
                .remote
                .get(&from)
                .is_some_and(|remote| remote.id == id && remote.kind == NodeKind::Folder);
            let holds_mapped = self
                .layout
                .skipped
                .iter()
                .any(|skipped| skipped.starts_with(&from));
            if base.kind != NodeKind::Folder
                || self.local.contains_key(&from)
                || !unchanged_remote
                || holds_mapped
                || !self.in_scope(&from)
            {
                continue;
            }
            let inside: Vec<(PathBuf, &Base)> = self
                .bases
                .values()
                .filter(|inner| inner.kind == NodeKind::File)
                .filter_map(|inner| Some((inner.path.strip_prefix(&from).ok()?.to_owned(), inner)))
                .collect();
            let targets: BTreeSet<PathBuf> = inside
                .iter()
                .filter_map(|(rest, inner)| {
                    Some((rest, unknown.get(&(inner.sha256.clone()?, inner.size))?))
                })
                .flat_map(|(rest, found)| {
                    found
                        .iter()
                        .filter(move |path| path.ends_with(rest))
                        .filter_map(move |path| path.ancestors().nth(rest.components().count()))
                        .map(Path::to_path_buf)
                })
                .filter(|to| self.is_new_folder(to))
                .filter(|to| {
                    inside.iter().all(|(rest, _)| {
                        self.local
                            .get(&to.join(rest))
                            .is_some_and(|entry| entry.kind == NodeKind::File)
                    })
                })
                .collect();
            let Some(to) = targets.first().filter(|_| targets.len() == 1).cloned() else {
                continue;
            };
            self.actions.push(Action::MoveRemote {
                node: id,
                from: from.clone(),
                to: to.clone(),
            });
            self.remote = std::mem::take(&mut self.remote)
                .into_iter()
                .map(|(path, node)| (rebased(&path, &from, &to).unwrap_or(path), node))
                .collect();
            for base in self.bases.values_mut() {
                if let Some(path) = rebased(&base.path, &from, &to) {
                    base.path = path;
                }
            }
        }
    }

    fn is_new_folder(&self, path: &Path) -> bool {
        let recorded = self.bases.values().any(|base| base.path == path);
        self.local
            .get(path)
            .is_some_and(|entry| entry.kind == NodeKind::Folder)
            && !recorded
            && !self.remote.contains_key(path)
            && self.in_scope(path)
            && path
                .parent()
                .is_some_and(|parent| self.layout.folders.contains_key(parent))
    }

    fn unknown_files(&self) -> HashMap<(String, u64), Vec<PathBuf>> {
        let base_paths: HashSet<&PathBuf> = self.bases.values().map(|base| &base.path).collect();
        let mut found: HashMap<(String, u64), Vec<PathBuf>> = HashMap::new();
        for (path, entry) in &self.local {
            if let Some(sha) = &entry.sha256
                && !base_paths.contains(path)
                && !self.remote.contains_key(path)
                && self.in_scope(path)
            {
                found
                    .entry((sha.clone(), entry.size))
                    .or_default()
                    .push(path.clone());
            }
        }
        found
    }

    fn local_moves(&mut self) {
        let mut candidates = self.unknown_files();
        for id in self.bases_by_depth() {
            let base = &self.bases[&id];
            let (Some(sha), NodeKind::File) = (&base.sha256, base.kind) else {
                continue;
            };
            let from = base.path.clone();
            let unchanged_remote = self
                .remote
                .get(&from)
                .is_some_and(|remote| remote.id == id && remote.sha256 == base.sha256);
            if self.local.contains_key(&from) || !unchanged_remote || !self.in_scope(&from) {
                continue;
            }
            let key = (sha.clone(), base.size);
            let Some([to]) = candidates.get(&key).map(Vec::as_slice) else {
                continue;
            };
            let to = to.clone();
            if !to
                .parent()
                .is_some_and(|parent| self.layout.folders.contains_key(parent))
            {
                continue;
            }
            candidates.remove(&key);
            self.actions.push(Action::MoveRemote {
                node: id,
                from: from.clone(),
                to: to.clone(),
            });
            if let Some(remote) = self.remote.remove(&from) {
                self.remote.insert(to.clone(), remote);
            }
            if let Some(base) = self.bases.get_mut(&id) {
                base.path = to;
            }
        }
    }

    fn compare(&mut self) {
        let base_at: HashMap<PathBuf, NodeId> = self
            .bases
            .values()
            .map(|base| (base.path.clone(), base.node))
            .collect();
        let paths: BTreeSet<PathBuf> = self
            .remote
            .keys()
            .chain(self.local.keys())
            .chain(base_at.keys())
            .cloned()
            .collect();
        for path in paths {
            let base = base_at.get(&path).map(|id| self.bases[id].clone());
            if !self.layout.covers(&path) {
                if let Some(base) = base
                    && !self.layout.paths.contains_key(&base.node)
                {
                    self.actions.push(Action::Forget { node: base.node });
                }
                continue;
            }
            if self.scan.is_blind(&path) {
                continue;
            }
            let remote = self.remote.get(&path).cloned();
            let local = self.local.get(&path).cloned();
            if remote.is_none() && base.is_none() && self.layout.in_file_root(&path) {
                continue;
            }
            let (same, other) = match (&base, &remote) {
                (Some(base), Some(remote)) if base.node != remote.id => (None, Some(base.clone())),
                _ => (base, None),
            };
            if let Some(other) = &other
                && !self.layout.paths.contains_key(&other.node)
            {
                self.actions.push(Action::Forget { node: other.node });
            }
            let kinds = [
                remote.as_ref().map(|remote| remote.kind),
                local.as_ref().map(|local| local.kind),
                same.as_ref().map(|base| base.kind),
            ];
            let mut present = kinds.iter().flatten();
            let Some(kind) = present.next().copied() else {
                continue;
            };
            if present.any(|other| *other != kind) {
                self.actions.push(Action::Blocked {
                    path,
                    reason: "a file and a folder share this name".to_owned(),
                });
                continue;
            }
            match kind {
                NodeKind::File => self.file(path, remote, local, same, other),
                NodeKind::Folder => self.folder(path, remote, local, same),
            }
        }
    }

    fn file(
        &mut self,
        path: PathBuf,
        remote: Option<RemoteNode>,
        local: Option<LocalEntry>,
        base: Option<Base>,
        other: Option<Base>,
    ) {
        if local.as_ref().is_some_and(LocalEntry::is_unreadable) {
            self.actions.push(Action::Blocked {
                path,
                reason: "the file could not be read".to_owned(),
            });
            return;
        }
        let action = match (remote, local, base) {
            (Some(remote), Some(local), Some(base)) => {
                let local_changed = local.sha256 != base.sha256;
                let remote_changed = remote.sha256 != base.sha256;
                match (local_changed, remote_changed) {
                    (false, false) if local.size == base.size && local.mtime == base.mtime => {
                        return;
                    }
                    (false, false) => Action::Adopt {
                        node: remote.id,
                        path,
                        local,
                    },
                    (false, true) => Action::Download {
                        node: remote,
                        path,
                        expect: Some(local),
                    },
                    (true, _) if local.sha256 == remote.sha256 => Action::Adopt {
                        node: remote.id,
                        path,
                        local,
                    },
                    (true, _) => Action::Upload {
                        node: Some(remote.id),
                        path,
                        local,
                    },
                }
            }
            (Some(remote), Some(local), None) => {
                if local.sha256 == remote.sha256 {
                    Action::Adopt {
                        node: remote.id,
                        path,
                        local,
                    }
                } else if other.is_some_and(|other| other.sha256 == local.sha256) {
                    Action::Download {
                        node: remote,
                        path,
                        expect: Some(local),
                    }
                } else {
                    Action::Upload {
                        node: Some(remote.id),
                        path,
                        local,
                    }
                }
            }
            (Some(remote), None, Some(base))
                if remote.sha256 == base.sha256 && !self.restore_missing =>
            {
                Action::DeleteRemote {
                    node: remote.id,
                    path,
                }
            }
            (Some(remote), None, _) => Action::Download {
                node: remote,
                path,
                expect: None,
            },
            (None, Some(local), Some(base)) if local.sha256 == base.sha256 => Action::TrashLocal {
                node: base.node,
                path,
                expect: local,
            },
            (None, Some(local), _) => Action::Upload {
                node: None,
                path,
                local,
            },
            (None, None, Some(base)) => Action::Forget { node: base.node },
            (None, None, None) => return,
        };
        self.actions.push(action);
    }

    fn folder(
        &mut self,
        path: PathBuf,
        remote: Option<RemoteNode>,
        local: Option<LocalEntry>,
        base: Option<Base>,
    ) {
        let action = match (remote, local, base) {
            (Some(remote), Some(local), None) => Action::Adopt {
                node: remote.id,
                path,
                local,
            },
            (Some(_), Some(_), Some(_)) | (None, None, None) => return,
            (Some(remote), None, Some(_)) if !self.restore_missing => Action::DeleteRemote {
                node: remote.id,
                path,
            },
            (Some(remote), None, _) => Action::CreateLocalDir {
                node: remote.id,
                path,
            },
            (None, Some(_), Some(base)) => Action::RemoveLocalDir {
                node: base.node,
                path,
            },
            (None, Some(_), None) => Action::CreateRemoteDir { path },
            (None, None, Some(base)) => Action::Forget { node: base.node },
        };
        self.actions.push(action);
    }

    fn create_missing_parents(&mut self) {
        let planned: HashSet<PathBuf> = self
            .actions
            .iter()
            .filter_map(|action| match action {
                Action::CreateRemoteDir { path } => Some(path.clone()),
                _ => None,
            })
            .collect();
        let mut missing = BTreeSet::new();
        for action in &self.actions {
            let path = match action {
                Action::Upload {
                    node: None, path, ..
                }
                | Action::CreateRemoteDir { path } => path,
                _ => continue,
            };
            for parent in path.ancestors().skip(1) {
                let exists = self.layout.roots.iter().any(|root| root == parent)
                    || self
                        .remote
                        .get(parent)
                        .is_some_and(|remote| remote.kind == NodeKind::Folder);
                if exists || !self.layout.covers(parent) {
                    break;
                }
                if !planned.contains(parent) {
                    missing.insert(parent.to_path_buf());
                }
            }
        }
        self.actions.extend(
            missing
                .into_iter()
                .map(|path| Action::CreateRemoteDir { path }),
        );
    }

    fn keep_needed_folders(&mut self) {
        let kept: Vec<PathBuf> = self
            .actions
            .iter()
            .filter(|action| action.keeps())
            .filter_map(|action| action.path().map(Path::to_path_buf))
            .collect();
        let deleted_remote: HashSet<NodeId> = self
            .actions
            .iter()
            .filter_map(|action| match action {
                Action::DeleteRemote { node, .. } => Some(*node),
                _ => None,
            })
            .collect();
        let recreated: HashSet<PathBuf> = self
            .actions
            .iter()
            .filter_map(|action| match action {
                Action::CreateRemoteDir { path } => Some(path.clone()),
                _ => None,
            })
            .collect();
        let keeps_inside =
            |dir: &Path| kept.iter().any(|path| path != dir && path.starts_with(dir));
        let remote = &self.remote;
        let layout = self.layout;
        self.actions = std::mem::take(&mut self.actions)
            .into_iter()
            .filter_map(|action| match &action {
                Action::DeleteRemote { path, .. } => {
                    let is_folder = remote
                        .get(path)
                        .is_some_and(|remote| remote.kind == NodeKind::Folder);
                    let blocked = is_folder
                        && (keeps_inside(path)
                            || layout
                                .skipped
                                .iter()
                                .any(|skipped| skipped.starts_with(path))
                            || remote.iter().any(|(inner, node)| {
                                inner != path
                                    && inner.starts_with(path)
                                    && !deleted_remote.contains(&node.id)
                            }));
                    (!blocked).then_some(action)
                }
                Action::RemoveLocalDir { node, path } => {
                    if recreated.contains(path) {
                        Some(Action::Forget { node: *node })
                    } else {
                        (!keeps_inside(path)).then_some(action)
                    }
                }
                _ => Some(action),
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use protocol::NodeKind::{File, Folder};

    use super::*;
    use crate::{
        layout::tests::{id, node, tree},
        model::Mapping,
    };

    const ROOT: &str = "/sync";

    fn p(rel: &str) -> PathBuf {
        Path::new(ROOT).join(rel)
    }

    fn home(nodes: Vec<RemoteNode>) -> Layout {
        Layout::new(
            &tree(nodes),
            &[Mapping {
                remote: None,
                local: Some(PathBuf::from(ROOT)),
            }],
            crate::ignore::IgnoreRules::defaults(),
        )
    }

    fn with_sha(mut node: RemoteNode, sha: &str) -> RemoteNode {
        node.sha256 = Some(sha.to_owned());
        node
    }

    fn file(sha: &str, mtime: i64) -> LocalEntry {
        LocalEntry {
            kind: File,
            size: 1,
            mtime,
            sha256: Some(sha.to_owned()),
            unhashed: false,
        }
    }

    fn base(n: u128, rel: &str, sha: &str) -> Base {
        Base {
            node: id(n),
            path: p(rel),
            kind: File,
            sha256: Some(sha.to_owned()),
            size: 1,
            mtime: 0,
        }
    }

    fn folder_base(n: u128, rel: &str) -> Base {
        Base {
            node: id(n),
            path: p(rel),
            kind: Folder,
            sha256: None,
            size: 0,
            mtime: 0,
        }
    }

    fn scan(entries: Vec<(&str, LocalEntry)>) -> Scan {
        Scan {
            entries: entries
                .into_iter()
                .map(|(rel, entry)| (p(rel), entry))
                .collect(),
            ..Scan::default()
        }
    }

    #[test]
    fn nothing_changed_plans_nothing() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "x")]);
        let actions = plan(
            &layout,
            &scan(vec![("a.txt", file("x", 0))]),
            &[base(1, "a.txt", "x")],
        );
        assert_eq!(actions, []);
    }

    #[test]
    fn a_remote_change_is_downloaded() {
        let remote = with_sha(node(1, None, File, "a.txt"), "new");
        let layout = home(vec![remote.clone()]);
        let actions = plan(
            &layout,
            &scan(vec![("a.txt", file("old", 0))]),
            &[base(1, "a.txt", "old")],
        );
        assert_eq!(
            actions,
            [Action::Download {
                node: remote,
                path: p("a.txt"),
                expect: Some(file("old", 0)),
            }]
        );
    }

    #[test]
    fn a_local_change_is_uploaded_into_the_node() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "old")]);
        let actions = plan(
            &layout,
            &scan(vec![("a.txt", file("new", 5))]),
            &[base(1, "a.txt", "old")],
        );
        assert_eq!(
            actions,
            [Action::Upload {
                node: Some(id(1)),
                path: p("a.txt"),
                local: file("new", 5),
            }]
        );
    }

    #[test]
    fn both_sides_changed_uploads_with_the_local_time() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "theirs")]);
        let actions = plan(
            &layout,
            &scan(vec![("a.txt", file("mine", 5))]),
            &[base(1, "a.txt", "old")],
        );
        assert_eq!(
            actions,
            [Action::Upload {
                node: Some(id(1)),
                path: p("a.txt"),
                local: file("mine", 5),
            }]
        );
    }

    #[test]
    fn both_sides_made_the_same_change_only_records_it() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "same")]);
        let actions = plan(
            &layout,
            &scan(vec![("a.txt", file("same", 5))]),
            &[base(1, "a.txt", "old")],
        );
        assert_eq!(
            actions,
            [Action::Adopt {
                node: id(1),
                path: p("a.txt"),
                local: file("same", 5),
            }]
        );
    }

    #[test]
    fn a_file_created_on_both_sides_is_merged_into_the_remote_one() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "theirs")]);
        let actions = plan(&layout, &scan(vec![("a.txt", file("mine", 5))]), &[]);
        assert_eq!(
            actions,
            [Action::Upload {
                node: Some(id(1)),
                path: p("a.txt"),
                local: file("mine", 5),
            }]
        );
    }

    #[test]
    fn identical_files_on_both_sides_are_adopted() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "x")]);
        let actions = plan(&layout, &scan(vec![("a.txt", file("x", 5))]), &[]);
        assert!(matches!(actions.as_slice(), [Action::Adopt { .. }]));
    }

    #[test]
    fn a_local_change_to_a_remotely_deleted_file_is_uploaded_anew() {
        let layout = home(vec![]);
        let actions = plan(
            &layout,
            &scan(vec![("a.txt", file("mine", 5))]),
            &[base(1, "a.txt", "old")],
        );
        assert_eq!(
            actions,
            [Action::Upload {
                node: None,
                path: p("a.txt"),
                local: file("mine", 5),
            }]
        );
    }

    #[test]
    fn an_unchanged_file_deleted_on_the_server_is_trashed_locally() {
        let layout = home(vec![]);
        let actions = plan(
            &layout,
            &scan(vec![("a.txt", file("x", 0))]),
            &[base(1, "a.txt", "x")],
        );
        assert_eq!(
            actions,
            [Action::TrashLocal {
                node: id(1),
                path: p("a.txt"),
                expect: file("x", 0),
            }]
        );
    }

    #[test]
    fn an_unchanged_file_deleted_locally_is_deleted_on_the_server() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "x")]);
        let actions = plan(&layout, &scan(vec![]), &[base(1, "a.txt", "x")]);
        assert_eq!(
            actions,
            [Action::DeleteRemote {
                node: id(1),
                path: p("a.txt"),
            }]
        );
    }

    #[test]
    fn a_remote_change_to_a_locally_deleted_file_is_downloaded() {
        let remote = with_sha(node(1, None, File, "a.txt"), "theirs");
        let layout = home(vec![remote.clone()]);
        let actions = plan(&layout, &scan(vec![]), &[base(1, "a.txt", "old")]);
        assert_eq!(
            actions,
            [Action::Download {
                node: remote,
                path: p("a.txt"),
                expect: None,
            }]
        );
    }

    #[test]
    fn a_file_gone_from_both_sides_is_forgotten() {
        let actions = plan(&home(vec![]), &scan(vec![]), &[base(1, "a.txt", "x")]);
        assert_eq!(actions, [Action::Forget { node: id(1) }]);
    }

    #[test]
    fn a_new_local_file_in_a_new_folder_creates_the_folder_first() {
        let actions = plan(
            &home(vec![]),
            &scan(vec![
                ("dir", LocalEntry::folder()),
                ("dir/a.txt", file("x", 0)),
            ]),
            &[],
        );
        assert_eq!(
            actions,
            [
                Action::CreateRemoteDir { path: p("dir") },
                Action::Upload {
                    node: None,
                    path: p("dir/a.txt"),
                    local: file("x", 0),
                },
            ]
        );
    }

    #[test]
    fn a_new_remote_folder_is_created_before_its_files_download() {
        let remote = node(2, Some(1), File, "a.txt");
        let layout = home(vec![node(1, None, Folder, "dir"), remote.clone()]);
        let actions = plan(&layout, &scan(vec![]), &[]);
        assert_eq!(
            actions,
            [
                Action::CreateLocalDir {
                    node: id(1),
                    path: p("dir"),
                },
                Action::Download {
                    node: remote,
                    path: p("dir/a.txt"),
                    expect: None,
                },
            ]
        );
    }

    #[test]
    fn a_remote_rename_moves_the_local_file() {
        let layout = home(vec![with_sha(node(1, None, File, "b.txt"), "x")]);
        let actions = plan(
            &layout,
            &scan(vec![("a.txt", file("x", 0))]),
            &[base(1, "a.txt", "x")],
        );
        assert_eq!(
            actions,
            [Action::MoveLocal {
                node: id(1),
                from: p("a.txt"),
                to: p("b.txt"),
            }]
        );
    }

    #[test]
    fn a_remote_folder_move_moves_its_content_along() {
        let layout = home(vec![
            node(1, None, Folder, "new"),
            with_sha(node(2, Some(1), File, "a.txt"), "x"),
        ]);
        let actions = plan(
            &layout,
            &scan(vec![
                ("old", LocalEntry::folder()),
                ("old/a.txt", file("x", 0)),
            ]),
            &[folder_base(1, "old"), base(2, "old/a.txt", "x")],
        );
        assert_eq!(
            actions,
            [Action::MoveLocal {
                node: id(1),
                from: p("old"),
                to: p("new"),
            }]
        );
    }

    #[test]
    fn a_local_rename_moves_the_remote_file() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "x")]);
        let actions = plan(
            &layout,
            &scan(vec![("b.txt", file("x", 0))]),
            &[base(1, "a.txt", "x")],
        );
        assert_eq!(
            actions,
            [Action::MoveRemote {
                node: id(1),
                from: p("a.txt"),
                to: p("b.txt"),
            }]
        );
    }

    fn folder_with_files() -> (Layout, Vec<Base>) {
        let layout = home(vec![
            node(1, None, Folder, "old"),
            with_sha(node(2, Some(1), File, "a.txt"), "x"),
            with_sha(node(3, Some(1), File, "b.txt"), "y"),
        ]);
        let bases = vec![
            folder_base(1, "old"),
            base(2, "old/a.txt", "x"),
            base(3, "old/b.txt", "y"),
        ];
        (layout, bases)
    }

    fn moves_folder_1(actions: &[Action]) -> bool {
        actions
            .iter()
            .any(|action| matches!(action, Action::MoveRemote { node, .. } if *node == id(1)))
    }

    #[test]
    fn a_local_folder_move_moves_the_remote_folder() {
        let (layout, bases) = folder_with_files();
        let actions = plan(
            &layout,
            &scan(vec![
                ("new", LocalEntry::folder()),
                ("new/a.txt", file("x", 0)),
                ("new/b.txt", file("y", 0)),
            ]),
            &bases,
        );
        assert_eq!(
            actions,
            [Action::MoveRemote {
                node: id(1),
                from: p("old"),
                to: p("new"),
            }]
        );
    }

    #[test]
    fn a_file_changed_in_a_moved_folder_is_uploaded_after_the_move() {
        let (layout, bases) = folder_with_files();
        let actions = plan(
            &layout,
            &scan(vec![
                ("new", LocalEntry::folder()),
                ("new/a.txt", file("x", 0)),
                ("new/b.txt", file("z", 5)),
            ]),
            &bases,
        );
        assert_eq!(
            actions,
            [
                Action::MoveRemote {
                    node: id(1),
                    from: p("old"),
                    to: p("new"),
                },
                Action::Upload {
                    node: Some(id(3)),
                    path: p("new/b.txt"),
                    local: file("z", 5),
                },
            ]
        );
    }

    #[test]
    fn a_folder_missing_a_recorded_file_is_not_taken_for_a_move() {
        let (layout, bases) = folder_with_files();
        let actions = plan(
            &layout,
            &scan(vec![
                ("new", LocalEntry::folder()),
                ("new/a.txt", file("x", 0)),
            ]),
            &bases,
        );
        assert!(!moves_folder_1(&actions));
    }

    #[test]
    fn two_copies_of_a_vanished_folder_are_not_taken_for_a_move() {
        let (layout, bases) = folder_with_files();
        let actions = plan(
            &layout,
            &scan(vec![
                ("one", LocalEntry::folder()),
                ("one/a.txt", file("x", 0)),
                ("one/b.txt", file("y", 0)),
                ("two", LocalEntry::folder()),
                ("two/a.txt", file("x", 0)),
                ("two/b.txt", file("y", 0)),
            ]),
            &bases,
        );
        assert!(!moves_folder_1(&actions));
    }

    #[test]
    fn a_folder_moved_into_a_new_folder_is_uploaded_anew() {
        let (layout, bases) = folder_with_files();
        let actions = plan(
            &layout,
            &scan(vec![
                ("parent", LocalEntry::folder()),
                ("parent/new", LocalEntry::folder()),
                ("parent/new/a.txt", file("x", 0)),
                ("parent/new/b.txt", file("y", 0)),
            ]),
            &bases,
        );
        assert!(!moves_folder_1(&actions));
    }

    #[test]
    fn a_folder_deleted_locally_is_deleted_on_the_server_after_its_files() {
        let layout = home(vec![
            node(1, None, Folder, "dir"),
            with_sha(node(2, Some(1), File, "a.txt"), "x"),
        ]);
        let actions = plan(
            &layout,
            &scan(vec![]),
            &[folder_base(1, "dir"), base(2, "dir/a.txt", "x")],
        );
        assert_eq!(
            actions,
            [
                Action::DeleteRemote {
                    node: id(2),
                    path: p("dir/a.txt"),
                },
                Action::DeleteRemote {
                    node: id(1),
                    path: p("dir"),
                },
            ]
        );
    }

    #[test]
    fn a_folder_deleted_locally_stays_on_the_server_when_a_file_in_it_changed() {
        let remote = with_sha(node(2, Some(1), File, "a.txt"), "theirs");
        let layout = home(vec![node(1, None, Folder, "dir"), remote.clone()]);
        let actions = plan(
            &layout,
            &scan(vec![]),
            &[folder_base(1, "dir"), base(2, "dir/a.txt", "old")],
        );
        assert_eq!(
            actions,
            [Action::Download {
                node: remote,
                path: p("dir/a.txt"),
                expect: None,
            }]
        );
    }

    #[test]
    fn a_folder_deleted_on_the_server_keeps_a_locally_changed_file_and_is_recreated() {
        let actions = plan(
            &home(vec![]),
            &scan(vec![
                ("dir", LocalEntry::folder()),
                ("dir/a.txt", file("mine", 5)),
            ]),
            &[folder_base(1, "dir"), base(2, "dir/a.txt", "old")],
        );
        assert_eq!(
            actions,
            [
                Action::CreateRemoteDir { path: p("dir") },
                Action::Forget { node: id(1) },
                Action::Upload {
                    node: None,
                    path: p("dir/a.txt"),
                    local: file("mine", 5),
                },
            ]
        );
    }

    #[test]
    fn a_folder_with_a_mapping_of_its_own_is_never_deleted_with_its_parent() {
        let nodes = tree(vec![
            node(1, None, Folder, "dir"),
            node(2, Some(1), Folder, "mapped"),
        ]);
        let layout = Layout::new(
            &nodes,
            &[
                Mapping {
                    remote: None,
                    local: Some(PathBuf::from(ROOT)),
                },
                Mapping {
                    remote: Some(id(2)),
                    local: Some(PathBuf::from("/elsewhere")),
                },
            ],
            crate::ignore::IgnoreRules::defaults(),
        );
        let actions = plan(&layout, &scan(vec![]), &[folder_base(1, "dir")]);
        assert_eq!(actions, []);
    }

    #[test]
    fn nothing_is_deleted_under_a_missing_mapped_folder() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "x")]);
        let blind = Scan {
            entries: HashMap::new(),
            blind: vec![PathBuf::from(ROOT)],
            ..Scan::default()
        };
        assert_eq!(plan(&layout, &blind, &[base(1, "a.txt", "x")]), []);
    }

    #[test]
    fn removing_a_mapping_forgets_its_files_without_touching_them() {
        let layout = Layout::new(&tree(vec![]), &[], crate::ignore::IgnoreRules::defaults());
        let actions = plan(
            &layout,
            &scan(vec![("a.txt", file("x", 0))]),
            &[base(1, "a.txt", "x")],
        );
        assert_eq!(actions, [Action::Forget { node: id(1) }]);
    }

    #[test]
    fn a_file_and_a_folder_of_the_same_name_are_blocked() {
        let layout = home(vec![node(1, None, Folder, "a")]);
        let actions = plan(&layout, &scan(vec![("a", file("x", 0))]), &[]);
        assert!(matches!(actions.as_slice(), [Action::Blocked { .. }]));
    }

    #[test]
    fn an_unreadable_file_is_blocked_rather_than_deleted() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "x")]);
        let unreadable = LocalEntry {
            sha256: None,
            ..file("x", 5)
        };
        let actions = plan(
            &layout,
            &scan(vec![("a.txt", unreadable)]),
            &[base(1, "a.txt", "x")],
        );
        assert!(matches!(actions.as_slice(), [Action::Blocked { .. }]));
    }

    fn unhashed() -> LocalEntry {
        LocalEntry {
            sha256: None,
            unhashed: true,
            ..file("", 5)
        }
    }

    #[test]
    fn a_new_unhashed_file_is_uploaded() {
        let actions = plan(&home(vec![]), &scan(vec![("a.txt", unhashed())]), &[]);
        assert_eq!(
            actions,
            [Action::Upload {
                node: None,
                path: p("a.txt"),
                local: unhashed(),
            }]
        );
    }

    #[test]
    fn an_unhashed_file_meeting_a_remote_one_is_uploaded_into_it() {
        let layout = home(vec![with_sha(node(1, None, File, "a.txt"), "x")]);
        let actions = plan(&layout, &scan(vec![("a.txt", unhashed())]), &[]);
        assert_eq!(
            actions,
            [Action::Upload {
                node: Some(id(1)),
                path: p("a.txt"),
                local: unhashed(),
            }]
        );
    }

    fn scan_of(entries: Vec<(PathBuf, LocalEntry)>) -> Scan {
        Scan {
            entries: entries.into_iter().collect(),
            ..Scan::default()
        }
    }

    #[test]
    fn with_restore_a_missing_file_downloads_instead_of_deleting() {
        let layout = home(vec![node(1, None, File, "a.txt")]);
        let actions = plan_with(
            &layout,
            &Scan::default(),
            &[base(1, "a.txt", "sha-1")],
            true,
        );
        assert!(
            matches!(actions.as_slice(), [Action::Download { expect: None, .. }]),
            "{actions:?}"
        );
    }

    #[test]
    fn with_restore_a_missing_folder_is_created_instead_of_deleted() {
        let layout = home(vec![node(1, None, Folder, "dir")]);
        let actions = plan_with(&layout, &Scan::default(), &[folder_base(1, "dir")], true);
        assert!(
            matches!(actions.as_slice(), [Action::CreateLocalDir { .. }]),
            "{actions:?}"
        );
    }

    #[test]
    fn with_restore_an_identical_file_elsewhere_is_not_a_move() {
        let layout = home(vec![node(1, None, File, "a.txt")]);
        let scan = scan_of(vec![(p("b.txt"), file("sha-1", 0))]);
        let actions = plan_with(&layout, &scan, &[base(1, "a.txt", "sha-1")], true);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::MoveRemote { .. })),
            "{actions:?}"
        );
    }

    fn pinned(name: &str) -> Layout {
        Layout::new(
            &tree(vec![node(1, None, File, name)]),
            &[Mapping {
                remote: Some(id(1)),
                local: Some(PathBuf::from("/pins/1")),
            }],
            crate::ignore::IgnoreRules::defaults(),
        )
    }

    fn pin_base(rel: &str, sha: &str) -> Base {
        Base {
            path: Path::new("/pins/1").join(rel),
            ..base(1, rel, sha)
        }
    }

    #[test]
    fn an_edit_to_a_pinned_file_moves_along_with_a_rename_and_goes_to_the_node() {
        let edited = file("edited", 5);
        let scan = scan_of(vec![(PathBuf::from("/pins/1/old.txt"), edited)]);
        let actions = plan_with(
            &pinned("new.txt"),
            &scan,
            &[pin_base("old.txt", "sha-1")],
            true,
        );
        assert!(
            matches!(
                actions.as_slice(),
                [
                    Action::MoveLocal { .. },
                    Action::Upload { node: Some(_), .. }
                ]
            ),
            "{actions:?}"
        );
    }

    #[test]
    fn an_edit_in_a_folder_moves_along_with_a_rename_and_goes_to_the_node() {
        let edited = file("edited", 5);
        let actions = plan(
            &home(vec![with_sha(node(2, None, File, "new.txt"), "sha-1")]),
            &scan(vec![("old.txt", edited.clone())]),
            &[base(2, "old.txt", "sha-1")],
        );
        assert_eq!(
            actions,
            [
                Action::MoveLocal {
                    node: id(2),
                    from: p("old.txt"),
                    to: p("new.txt"),
                },
                Action::Upload {
                    node: Some(id(2)),
                    path: p("new.txt"),
                    local: edited,
                },
            ]
        );
    }

    #[test]
    fn an_edit_stays_where_it_is_if_the_new_name_is_taken_here() {
        let actions = plan(
            &home(vec![with_sha(node(2, None, File, "new.txt"), "sha-1")]),
            &scan(vec![
                ("old.txt", file("edited", 5)),
                ("new.txt", file("mine", 6)),
            ]),
            &[base(2, "old.txt", "sha-1")],
        );
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, Action::MoveLocal { .. })),
            "{actions:?}"
        );
    }

    #[test]
    fn a_stray_file_beside_a_pinned_file_is_left_alone() {
        let scan = scan_of(vec![
            (PathBuf::from("/pins/1/a.txt"), file("sha-1", 0)),
            (PathBuf::from("/pins/1/stray.txt"), file("other", 0)),
        ]);
        let actions = plan_with(&pinned("a.txt"), &scan, &[pin_base("a.txt", "sha-1")], true);
        assert!(actions.is_empty(), "{actions:?}");
    }
}
