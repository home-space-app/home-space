use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use protocol::{NodeId, NodeKind};

use client_core::format::sanitize_component;

use super::{
    ignore::IgnoreRules,
    model::{Base, Mapping, RemoteNode},
};

pub const MAX_NAME_BYTES: usize = 255;

#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub entries: HashMap<PathBuf, RemoteNode>,
    pub paths: HashMap<NodeId, PathBuf>,
    pub folders: HashMap<PathBuf, Option<NodeId>>,
    pub roots: Vec<PathBuf>,
    pub file_roots: HashSet<PathBuf>,
    pub skipped: HashSet<PathBuf>,
    pub disabled: HashSet<NodeId>,
}

impl Layout {
    pub fn new(
        nodes: &HashMap<NodeId, RemoteNode>,
        mappings: &[Mapping],
        ignore: &IgnoreRules,
    ) -> Self {
        let mut children: HashMap<Option<NodeId>, Vec<&RemoteNode>> = HashMap::new();
        for node in nodes.values() {
            children.entry(node.parent).or_default().push(node);
        }
        for siblings in children.values_mut() {
            siblings.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.0.cmp(&b.id.0)));
        }
        let mapped: HashSet<Option<NodeId>> = mappings.iter().map(|m| m.remote).collect();
        let mut layout = Self::default();
        for mapping in mappings {
            let Some(root) = &mapping.local else {
                layout.disabled.extend(mapping.remote);
                continue;
            };
            let node = mapping.remote.and_then(|id| nodes.get(&id));
            match (mapping.remote, node.map(|node| node.kind)) {
                (Some(_), Some(NodeKind::File)) => {
                    layout.place_file(node.expect("the kind came from it"), root, ignore);
                }
                (None, _) | (Some(_), Some(NodeKind::Folder)) => {
                    layout.roots.push(root.clone());
                    layout.folders.insert(root.clone(), mapping.remote);
                    layout.place(&children, &mapped, mapping.remote, root, ignore);
                }
                (Some(_), None) => {}
            }
        }
        layout
    }

    fn place_file(&mut self, node: &RemoteNode, root: &Path, ignore: &IgnoreRules) {
        let name = local_name(&node.name);
        if ignore.ignores(Path::new(&name), NodeKind::File) {
            return;
        }
        let path = root.join(name);
        self.roots.push(root.to_path_buf());
        self.file_roots.insert(root.to_path_buf());
        self.paths.insert(node.id, path.clone());
        self.entries.insert(path, node.clone());
    }

    fn place(
        &mut self,
        children: &HashMap<Option<NodeId>, Vec<&RemoteNode>>,
        mapped: &HashSet<Option<NodeId>>,
        top: Option<NodeId>,
        root: &Path,
        ignore: &IgnoreRules,
    ) {
        let mut pending = vec![(top, root.to_path_buf())];
        while let Some((parent, dir)) = pending.pop() {
            for child in children.get(&parent).into_iter().flatten() {
                let path = dir.join(local_name(&child.name));
                let relative = path.strip_prefix(root).unwrap_or(&path);
                if ignore.ignores(relative, child.kind) {
                    continue;
                }
                if mapped.contains(&Some(child.id)) {
                    self.skipped.insert(path);
                    continue;
                }
                if self.entries.contains_key(&path) || self.paths.contains_key(&child.id) {
                    continue;
                }
                self.paths.insert(child.id, path.clone());
                self.entries.insert(path.clone(), (*child).clone());
                if child.kind == NodeKind::Folder {
                    self.folders.insert(path.clone(), Some(child.id));
                    pending.push((Some(child.id), path));
                }
            }
        }
    }

    pub fn folder_of(&self, remote: Option<NodeId>) -> Option<&Path> {
        self.folders
            .iter()
            .find(|(_, id)| **id == remote)
            .map(|(path, _)| path.as_path())
    }

    pub fn files(&self) -> HashMap<NodeId, PathBuf> {
        self.entries
            .iter()
            .filter(|(_, node)| node.kind == NodeKind::File)
            .map(|(path, node)| (node.id, path.clone()))
            .collect()
    }

    pub fn in_file_root(&self, path: &Path) -> bool {
        path.parent()
            .is_some_and(|parent| self.file_roots.contains(parent))
    }

    /// Splits the sync records into those still synced and those under a path the rules now
    /// ignore, which are to be forgotten without touching either copy.
    pub fn split_ignored(&self, bases: Vec<Base>, ignore: &IgnoreRules) -> (Vec<Base>, Vec<Base>) {
        bases.into_iter().partition(|base| {
            self.root_of(&base.path)
                .and_then(|root| base.path.strip_prefix(root).ok())
                .is_none_or(|relative| !ignore.ignores_path_or_parent(relative, base.kind))
        })
    }

    fn root_of(&self, path: &Path) -> Option<&Path> {
        self.roots
            .iter()
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
            .map(PathBuf::as_path)
    }

    pub fn covers(&self, path: &Path) -> bool {
        self.roots
            .iter()
            .any(|root| path.starts_with(root) && path != root)
            && !self.skipped.iter().any(|skipped| path.starts_with(skipped))
    }
}

pub fn local_name(name: &str) -> String {
    let name = sanitize_component(name);
    if name.len() <= MAX_NAME_BYTES {
        return name;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && extension.len() < MAX_NAME_BYTES / 2 => {
            (stem, format!(".{extension}"))
        }
        _ => (name.as_str(), String::new()),
    };
    let end = stem.floor_char_boundary(MAX_NAME_BYTES - extension.len());
    format!("{}{extension}", &stem[..end])
}

pub fn conflict(local: &Path, others: &[&Path], data_dir: Option<&Path>) -> Option<String> {
    if !local.is_absolute() {
        return Some("choose an absolute folder".to_owned());
    }
    if data_dir.is_some_and(|data| local.starts_with(data) || data.starts_with(local)) {
        return Some("this folder holds the app's own data".to_owned());
    }
    others
        .iter()
        .find(|other| local.starts_with(other) || other.starts_with(local))
        .map(|other| format!("overlaps the synced folder {}", other.display()))
}

#[cfg(test)]
pub(super) mod tests {
    use time::OffsetDateTime;
    use uuid::Uuid;

    use super::*;

    pub fn id(n: u128) -> NodeId {
        NodeId(Uuid::from_u128(n))
    }

    pub fn node(n: u128, parent: Option<u128>, kind: NodeKind, name: &str) -> RemoteNode {
        RemoteNode {
            id: id(n),
            parent: parent.map(id),
            kind,
            name: name.to_owned(),
            size: 1,
            sha256: (kind == NodeKind::File).then(|| format!("sha-{n}")),
            updated_at: OffsetDateTime::UNIX_EPOCH,
        }
    }

    pub fn tree(nodes: Vec<RemoteNode>) -> HashMap<NodeId, RemoteNode> {
        nodes.into_iter().map(|node| (node.id, node)).collect()
    }

    fn map(remote: Option<u128>, local: Option<&str>) -> Mapping {
        Mapping {
            remote: remote.map(id),
            local: local.map(PathBuf::from),
        }
    }

    fn home() -> HashMap<NodeId, RemoteNode> {
        tree(vec![
            node(1, None, NodeKind::Folder, "Docs"),
            node(2, Some(1), NodeKind::File, "a.txt"),
            node(3, None, NodeKind::Folder, "Photos"),
            node(4, Some(3), NodeKind::File, "p.jpg"),
            node(5, Some(3), NodeKind::Folder, "Raw"),
            node(6, Some(5), NodeKind::File, "r.raw"),
        ])
    }

    #[test]
    fn home_places_every_node_under_its_folder() {
        let layout = Layout::new(
            &home(),
            &[map(None, Some("/sync"))],
            IgnoreRules::defaults(),
        );
        assert_eq!(layout.paths[&id(2)], Path::new("/sync/Docs/a.txt"));
        assert_eq!(layout.paths[&id(6)], Path::new("/sync/Photos/Raw/r.raw"));
        assert_eq!(layout.folders[Path::new("/sync")], None);
        assert_eq!(layout.folders[Path::new("/sync/Photos")], Some(id(3)));
    }

    #[test]
    fn files_holds_only_the_synced_files() {
        let layout = Layout::new(
            &home(),
            &[map(None, Some("/sync")), map(Some(5), None)],
            IgnoreRules::defaults(),
        );
        let files = layout.files();
        assert_eq!(files.len(), 2);
        assert_eq!(files[&id(2)], Path::new("/sync/Docs/a.txt"));
        assert_eq!(files[&id(4)], Path::new("/sync/Photos/p.jpg"));
    }

    #[test]
    fn a_folder_mapped_elsewhere_lives_only_at_its_own_location() {
        let layout = Layout::new(
            &home(),
            &[map(None, Some("/sync")), map(Some(3), Some("/photos"))],
            IgnoreRules::defaults(),
        );
        assert_eq!(layout.paths[&id(4)], Path::new("/photos/p.jpg"));
        assert_eq!(layout.paths[&id(6)], Path::new("/photos/Raw/r.raw"));
        assert!(!layout.paths.contains_key(&id(3)));
        assert!(layout.skipped.contains(Path::new("/sync/Photos")));
        assert!(!layout.covers(Path::new("/sync/Photos/p.jpg")));
        assert!(layout.covers(Path::new("/photos/p.jpg")));
    }

    #[test]
    fn a_folder_set_to_not_sync_is_left_out() {
        let layout = Layout::new(
            &home(),
            &[map(None, Some("/sync")), map(Some(5), None)],
            IgnoreRules::defaults(),
        );
        assert!(layout.paths.contains_key(&id(4)));
        assert!(!layout.paths.contains_key(&id(5)));
        assert!(!layout.paths.contains_key(&id(6)));
        assert!(layout.disabled.contains(&id(5)));
        assert!(!layout.covers(Path::new("/sync/Photos/Raw/new.txt")));
    }

    #[test]
    fn the_mapped_folders_themselves_are_not_covered() {
        let layout = Layout::new(
            &home(),
            &[map(Some(1), Some("/docs"))],
            IgnoreRules::defaults(),
        );
        assert!(!layout.covers(Path::new("/docs")));
        assert!(layout.covers(Path::new("/docs/a.txt")));
        assert!(!layout.covers(Path::new("/elsewhere/a.txt")));
    }

    #[test]
    fn a_mapped_file_sits_alone_in_its_folder() {
        let layout = Layout::new(
            &home(),
            &[map(Some(2), Some("/pins/2"))],
            IgnoreRules::defaults(),
        );
        assert_eq!(layout.paths[&id(2)], Path::new("/pins/2/a.txt"));
        assert_eq!(layout.paths.len(), 1);
        assert!(layout.covers(Path::new("/pins/2/a.txt")));
        assert!(layout.in_file_root(Path::new("/pins/2/a.txt")));
        assert!(layout.folders.is_empty(), "it stands for no remote folder");
    }

    #[test]
    fn a_file_mapped_on_its_own_is_left_out_of_its_folder() {
        let layout = Layout::new(
            &home(),
            &[map(Some(1), Some("/docs")), map(Some(2), Some("/pins/2"))],
            IgnoreRules::defaults(),
        );
        assert_eq!(layout.paths[&id(2)], Path::new("/pins/2/a.txt"));
        assert!(layout.skipped.contains(Path::new("/docs/a.txt")));
    }

    #[test]
    fn a_mapping_of_a_node_not_known_places_nothing() {
        let layout = Layout::new(
            &home(),
            &[map(Some(99), Some("/pins/99"))],
            IgnoreRules::defaults(),
        );
        assert!(layout.roots.is_empty());
    }

    #[test]
    fn local_names_fit_the_file_system_and_keep_their_extension() {
        assert_eq!(local_name("a/b.txt"), "a_b.txt");
        let long = format!("{}.pdf", "é".repeat(200));
        let name = local_name(&long);
        assert!(name.len() <= MAX_NAME_BYTES, "{}", name.len());
        assert!(name.ends_with(".pdf"));
        assert!(local_name(&"x".repeat(300)).len() <= MAX_NAME_BYTES);
    }

    #[test]
    fn local_folders_may_not_overlap() {
        let others = [Path::new("/sync")];
        assert!(conflict(Path::new("/sync/inner"), &others, None).is_some());
        assert!(conflict(Path::new("/"), &others, None).is_some());
        assert!(conflict(Path::new("/photos"), &others, None).is_none());
        assert!(conflict(Path::new("relative"), &[], None).is_some());
        let data = Path::new("/home/me/.local/share/home-space");
        assert!(conflict(Path::new("/home/me"), &[], Some(data)).is_some());
    }

    #[test]
    fn files_with_names_the_scan_ignores_are_not_placed() {
        let nodes = tree(vec![
            node(1, None, NodeKind::File, "notes.tmp"),
            node(2, None, NodeKind::File, "notes.txt"),
        ]);
        let layout = Layout::new(&nodes, &[map(None, Some("/sync"))], IgnoreRules::defaults());
        assert!(!layout.paths.contains_key(&id(1)));
        assert!(layout.paths.contains_key(&id(2)));
    }

    #[test]
    fn ignored_folders_on_the_server_are_not_placed_with_their_content() {
        let nodes = tree(vec![
            node(1, None, NodeKind::Folder, "code"),
            node(2, Some(1), NodeKind::Folder, ".git"),
            node(3, Some(2), NodeKind::File, "HEAD"),
            node(4, Some(1), NodeKind::File, "main.rs"),
            node(5, None, NodeKind::File, ".bashrc"),
        ]);
        let layout = Layout::new(&nodes, &[map(None, Some("/sync"))], IgnoreRules::defaults());
        assert!(!layout.paths.contains_key(&id(2)));
        assert!(!layout.paths.contains_key(&id(3)));
        assert_eq!(layout.paths[&id(4)], Path::new("/sync/code/main.rs"));
        assert_eq!(layout.paths[&id(5)], Path::new("/sync/.bashrc"));
    }

    #[test]
    fn server_paths_match_relative_to_the_synced_folder() {
        let nodes = tree(vec![
            node(1, None, NodeKind::Folder, "build"),
            node(2, None, NodeKind::Folder, "app"),
            node(3, Some(2), NodeKind::Folder, "build"),
        ]);
        let rules = IgnoreRules::parse("/build/").expect("rules");
        let layout = Layout::new(&nodes, &[map(None, Some("/sync"))], &rules);
        assert!(!layout.paths.contains_key(&id(1)));
        assert_eq!(layout.paths[&id(3)], Path::new("/sync/app/build"));
    }

    #[test]
    fn records_under_newly_ignored_paths_are_split_off() {
        let base = |n: u128, path: &str, kind: NodeKind| Base {
            node: id(n),
            path: PathBuf::from(path),
            kind,
            sha256: None,
            size: 0,
            mtime: 0,
        };
        let layout = Layout::new(
            &home(),
            &[map(Some(1), Some("/docs"))],
            IgnoreRules::defaults(),
        );
        let rules = IgnoreRules::parse("/build/\n*.bak").expect("rules");
        let bases = vec![
            base(10, "/docs/build", NodeKind::Folder),
            base(11, "/docs/build/out.o", NodeKind::File),
            base(12, "/docs/old.bak", NodeKind::File),
            base(13, "/docs/a.txt", NodeKind::File),
            base(14, "/docs/app/build", NodeKind::Folder),
        ];

        let (kept, ignored) = layout.split_ignored(bases, &rules);

        let nodes = |bases: &[Base]| bases.iter().map(|base| base.node).collect::<Vec<_>>();
        assert_eq!(nodes(&kept), [id(13), id(14)]);
        assert_eq!(nodes(&ignored), [id(10), id(11), id(12)]);
    }

    #[test]
    fn clashing_names_sync_only_one_node() {
        let nodes = tree(vec![
            node(1, None, NodeKind::File, "a:b"),
            node(2, None, NodeKind::File, "a?b"),
        ]);
        let layout = Layout::new(&nodes, &[map(None, Some("/sync"))], IgnoreRules::defaults());
        assert_eq!(layout.entries.len(), 1);
    }
}
