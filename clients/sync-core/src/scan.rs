use std::{
    collections::{HashMap, HashSet},
    fs, io,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use sha2::{Digest, Sha256};

use protocol::NodeKind;

use super::{
    ignore::IgnoreRules,
    model::{Base, LocalEntry, nanos},
};

const HASH_BUFFER: usize = 64 * 1024;
const HASHERS: usize = 8;

#[derive(Debug, Clone, Default)]
pub struct Scan {
    pub entries: HashMap<PathBuf, LocalEntry>,
    pub blind: Vec<PathBuf>,
    pub unreadable: Vec<(PathBuf, String)>,
}

impl Scan {
    pub fn is_blind(&self, path: &Path) -> bool {
        self.blind.iter().any(|blind| path.starts_with(blind))
    }
}

pub fn scan(
    roots: &[PathBuf],
    skipped: &HashSet<PathBuf>,
    known: &HashMap<PathBuf, Base>,
    remote: &HashSet<PathBuf>,
    rehashed: &[PathBuf],
    ignore: &IgnoreRules,
    stop: &AtomicBool,
) -> Scan {
    let stopped = || Scan {
        blind: roots.to_vec(),
        ..Scan::default()
    };
    let Some(mut scan) = walk(roots, skipped, known, rehashed, ignore, stop) else {
        return stopped();
    };
    let gone_sizes: HashSet<u64> = known
        .values()
        .filter(|base| base.kind == NodeKind::File)
        .filter(|base| {
            scan.entries
                .get(&base.path)
                .is_none_or(|entry| entry.kind != NodeKind::File)
        })
        .map(|base| base.size)
        .collect();
    let to_hash: Vec<PathBuf> = scan
        .entries
        .iter()
        .filter(|(path, entry)| {
            entry.unhashed
                && (remote.contains(*path)
                    || known.contains_key(*path)
                    || gone_sizes.contains(&entry.size))
        })
        .map(|(path, _)| path.clone())
        .collect();
    let hashed = hash_all(to_hash, stop);
    if stop.load(Ordering::Relaxed) {
        return stopped();
    }
    for (path, sha256) in hashed {
        if let Some(entry) = scan.entries.get_mut(&path) {
            entry.sha256 = sha256.ok();
            entry.unhashed = false;
        }
    }
    scan
}

fn hash_all(paths: Vec<PathBuf>, stop: &AtomicBool) -> Vec<(PathBuf, io::Result<String>)> {
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .clamp(1, HASHERS)
        .min(paths.len());
    if threads <= 1 {
        return paths
            .into_iter()
            .map(|path| {
                let sha256 = hash_file(&path, stop);
                (path, sha256)
            })
            .collect();
    }
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut hashed = Vec::new();
                    loop {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        let Some(path) = paths.get(at) else { break };
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        hashed.push((path.clone(), hash_file(path, stop)));
                    }
                    hashed
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect()
    })
}

fn walk(
    roots: &[PathBuf],
    skipped: &HashSet<PathBuf>,
    known: &HashMap<PathBuf, Base>,
    rehashed: &[PathBuf],
    ignore: &IgnoreRules,
    stop: &AtomicBool,
) -> Option<Scan> {
    let mut scan = Scan::default();
    for root in roots {
        if !root.is_dir() {
            scan.blind.push(root.clone());
            scan.unreadable
                .push((root.clone(), "the folder is missing".to_owned()));
            continue;
        }
        let mut pending = vec![root.clone()];
        while let Some(dir) = pending.pop() {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let listing = match fs::read_dir(&dir) {
                Ok(listing) => listing,
                Err(err) => {
                    scan.unreadable
                        .push((dir.clone(), format!("cannot read the folder: {err}")));
                    scan.blind.push(dir);
                    continue;
                }
            };
            for entry in listing.flatten() {
                let path = entry.path();
                if skipped.contains(&path) || roots.contains(&path) {
                    continue;
                }
                let meta = entry.metadata();
                if is_left_out(&path, root, meta.as_ref().ok(), ignore) {
                    continue;
                }
                let meta = match meta {
                    Ok(meta) => meta,
                    Err(err) => {
                        scan.unreadable.push((path.clone(), err.to_string()));
                        scan.blind.push(path);
                        continue;
                    }
                };
                if meta.is_dir() {
                    scan.entries.insert(path.clone(), LocalEntry::folder());
                    pending.push(path);
                } else if meta.is_file() {
                    let recorded = known
                        .get(&path)
                        .filter(|_| !rehashed.iter().any(|folder| path.starts_with(folder)));
                    let entry = file_entry(&meta, recorded);
                    scan.entries.insert(path, entry);
                }
            }
        }
    }
    Some(scan)
}

fn is_left_out(
    path: &Path,
    root: &Path,
    meta: Option<&fs::Metadata>,
    ignore: &IgnoreRules,
) -> bool {
    let has_text_name = path.file_name().and_then(|name| name.to_str()).is_some();
    let kind = if meta.is_some_and(fs::Metadata::is_dir) {
        NodeKind::Folder
    } else {
        NodeKind::File
    };
    let relative = path.strip_prefix(root).unwrap_or(path);
    !has_text_name || ignore.ignores(relative, kind)
}

fn file_entry(meta: &fs::Metadata, known: Option<&Base>) -> LocalEntry {
    let size = meta.len();
    let mtime = meta.modified().map(nanos).unwrap_or(0);
    let recorded = known.and_then(|base| {
        let same = base.kind == NodeKind::File && base.size == size && base.mtime == mtime;
        same.then(|| base.sha256.clone()).flatten()
    });
    LocalEntry {
        kind: NodeKind::File,
        size,
        mtime,
        unhashed: recorded.is_none(),
        sha256: recorded,
    }
}

pub fn hash_file(path: &Path, stop: &AtomicBool) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; HASH_BUFFER];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("home-space-scan-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn scan_hashes_files_and_leaves_out_ignored_and_skipped_paths() {
        let dir = TempDir::new("basic");
        let root = dir.0.clone();
        fs::create_dir_all(root.join("docs")).expect("docs");
        fs::create_dir_all(root.join("skip")).expect("skip");
        fs::write(root.join("docs/a.txt"), "hello").expect("a");
        fs::write(root.join("skip/b.txt"), "b").expect("b");
        fs::write(root.join(".DS_Store"), "x").expect("ds");
        fs::write(root.join("c.txt.part"), "x").expect("part");
        let skipped = HashSet::from([root.join("skip")]);
        let remote = HashSet::from([root.join("docs/a.txt")]);

        let scan = scan(
            std::slice::from_ref(&root),
            &skipped,
            &HashMap::new(),
            &remote,
            &[],
            IgnoreRules::defaults(),
            &AtomicBool::new(false),
        );

        let mut paths: Vec<_> = scan.entries.keys().cloned().collect();
        paths.sort();
        assert_eq!(paths, [root.join("docs"), root.join("docs/a.txt")]);
        let a = &scan.entries[&root.join("docs/a.txt")];
        assert_eq!(
            a.sha256.as_deref(),
            Some("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
        );
        assert!(!a.unhashed);
    }

    #[test]
    fn new_files_are_left_unhashed_unless_they_may_be_moved() {
        let dir = TempDir::new("unhashed");
        let root = dir.0.clone();
        for (name, content) in [("new.txt", "hello"), ("moved.txt", "abc"), ("c.txt", "c")] {
            fs::write(root.join(name), content).expect("file");
        }
        let gone = |n: u128, name: &str, size: u64| Base {
            node: crate::layout::tests::id(n),
            path: root.join(name),
            kind: NodeKind::File,
            sha256: Some("old".to_owned()),
            size,
            mtime: 0,
        };
        let known = HashMap::from([
            (root.join("was.txt"), gone(1, "was.txt", 3)),
            (root.join("c.txt"), gone(2, "c.txt", 5)),
        ]);

        let scan = scan(
            std::slice::from_ref(&root),
            &HashSet::new(),
            &known,
            &HashSet::new(),
            &[],
            IgnoreRules::defaults(),
            &AtomicBool::new(false),
        );

        let new = &scan.entries[&root.join("new.txt")];
        assert!(new.unhashed && new.sha256.is_none() && !new.is_unreadable());
        let moved = &scan.entries[&root.join("moved.txt")];
        assert!(!moved.unhashed && moved.sha256.is_some());
        let changed = &scan.entries[&root.join("c.txt")];
        assert!(!changed.unhashed && changed.sha256.is_some());
    }

    #[test]
    fn many_files_are_hashed_in_parallel() {
        let dir = TempDir::new("parallel");
        let root = dir.0.clone();
        let names: Vec<String> = (0..50).map(|n| format!("f{n}.txt")).collect();
        for name in &names {
            fs::write(root.join(name), name).expect("file");
        }
        let remote = names.iter().map(|name| root.join(name)).collect();

        let scan = scan(
            std::slice::from_ref(&root),
            &HashSet::new(),
            &HashMap::new(),
            &remote,
            &[],
            IgnoreRules::defaults(),
            &AtomicBool::new(false),
        );

        let stop = AtomicBool::new(false);
        for name in &names {
            let path = root.join(name);
            assert_eq!(
                scan.entries[&path].sha256.as_ref().ok_or("unhashed"),
                hash_file(&path, &stop).as_ref().map_err(|_| "unreadable")
            );
        }
    }

    #[test]
    fn an_unchanged_file_keeps_the_recorded_hash() {
        let dir = TempDir::new("known");
        let path = dir.0.join("a.txt");
        fs::write(&path, "hello").expect("a");
        let meta = fs::metadata(&path).expect("meta");
        let base = Base {
            node: crate::layout::tests::id(1),
            path: path.clone(),
            kind: NodeKind::File,
            sha256: Some("recorded".to_owned()),
            size: meta.len(),
            mtime: nanos(meta.modified().expect("mtime")),
        };
        let known = HashMap::from([(path.clone(), base)]);

        let scan = scan(
            std::slice::from_ref(&dir.0),
            &HashSet::new(),
            &known,
            &HashSet::new(),
            &[],
            IgnoreRules::defaults(),
            &AtomicBool::new(false),
        );

        assert_eq!(scan.entries[&path].sha256.as_deref(), Some("recorded"));
    }

    #[test]
    fn a_rehashed_folder_ignores_the_recorded_hash() {
        let dir = TempDir::new("rehashed");
        let path = dir.0.join("a.txt");
        fs::write(&path, "hello").expect("a");
        let meta = fs::metadata(&path).expect("meta");
        let base = Base {
            node: crate::layout::tests::id(1),
            path: path.clone(),
            kind: NodeKind::File,
            sha256: Some("recorded".to_owned()),
            size: meta.len(),
            mtime: nanos(meta.modified().expect("mtime")),
        };
        let known = HashMap::from([(path.clone(), base)]);

        let scan = scan(
            std::slice::from_ref(&dir.0),
            &HashSet::new(),
            &known,
            &HashSet::new(),
            std::slice::from_ref(&dir.0),
            IgnoreRules::defaults(),
            &AtomicBool::new(false),
        );

        assert_eq!(
            scan.entries[&path].sha256.as_deref(),
            Some("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
        );
    }

    #[test]
    fn a_missing_root_is_blind() {
        let root = std::env::temp_dir().join("home-space-scan-missing-root");
        let scan = scan(
            std::slice::from_ref(&root),
            &HashSet::new(),
            &HashMap::new(),
            &HashSet::new(),
            &[],
            IgnoreRules::defaults(),
            &AtomicBool::new(false),
        );
        assert!(scan.entries.is_empty());
        assert!(scan.is_blind(&root.join("anything")));
    }

    #[test]
    fn a_stopped_scan_knows_nothing() {
        let dir = TempDir::new("stopped");
        fs::write(dir.0.join("a.txt"), "x").expect("a");

        let scan = scan(
            std::slice::from_ref(&dir.0),
            &HashSet::new(),
            &HashMap::new(),
            &HashSet::new(),
            &[],
            IgnoreRules::defaults(),
            &AtomicBool::new(true),
        );

        assert!(scan.entries.is_empty());
        assert!(scan.is_blind(&dir.0.join("a.txt")));
    }

    fn scanned_paths(root: &Path, ignore: &IgnoreRules) -> Vec<PathBuf> {
        let scan = scan(
            &[root.to_path_buf()],
            &HashSet::new(),
            &HashMap::new(),
            &HashSet::new(),
            &[],
            ignore,
            &AtomicBool::new(false),
        );
        let mut paths: Vec<PathBuf> = scan
            .entries
            .into_keys()
            .map(|path| {
                path.strip_prefix(root)
                    .expect("under the root")
                    .to_path_buf()
            })
            .collect();
        paths.sort();
        paths
    }

    #[test]
    fn dotfiles_are_scanned_and_git_folders_are_not() {
        let dir = TempDir::new("dotfiles");
        let root = dir.0.clone();
        fs::create_dir_all(root.join(".config/app")).expect("config");
        fs::create_dir_all(root.join("code/.git/objects")).expect("git");
        fs::write(root.join(".bashrc"), "x").expect("bashrc");
        fs::write(root.join(".config/app/settings.toml"), "x").expect("settings");
        fs::write(root.join("code/.git/HEAD"), "x").expect("head");

        let paths = scanned_paths(&root, IgnoreRules::defaults());

        let expected: Vec<PathBuf> = [
            ".bashrc",
            ".config",
            ".config/app",
            ".config/app/settings.toml",
            "code",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        assert_eq!(paths, expected);
    }

    #[test]
    fn user_rules_leave_out_matching_files_and_whole_folders() {
        let dir = TempDir::new("user-rules");
        let root = dir.0.clone();
        fs::create_dir_all(root.join("web/node_modules/lib")).expect("modules");
        fs::write(root.join("web/node_modules/lib/index.js"), "x").expect("js");
        fs::write(root.join("web/app.js"), "x").expect("app");
        fs::write(root.join("old.bak"), "x").expect("bak");
        let rules = IgnoreRules::parse("*.bak\nnode_modules/").expect("rules");

        let paths = scanned_paths(&root, &rules);

        assert_eq!(paths, [PathBuf::from("web"), PathBuf::from("web/app.js")]);
    }

    #[test]
    fn rules_match_relative_to_the_synced_folder() {
        let dir = TempDir::new("anchored");
        let root = dir.0.clone();
        fs::create_dir_all(root.join("build")).expect("top build");
        fs::create_dir_all(root.join("app/build")).expect("inner build");
        let rules = IgnoreRules::parse("/build/").expect("rules");

        let paths = scanned_paths(&root, &rules);

        assert_eq!(paths, [PathBuf::from("app"), PathBuf::from("app/build")]);
    }
}
