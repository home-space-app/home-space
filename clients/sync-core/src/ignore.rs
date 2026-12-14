use std::{fmt, path::Path, sync::LazyLock};

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use protocol::NodeKind;

/// The rules a user starts with, in `.gitignore` syntax, until they edit their own.
pub const DEFAULT_IGNORE_RULES: &str = "\
# System files
.DS_Store
Thumbs.db
desktop.ini
.localized
._*

# Lock files of open documents
~$*
.~lock.*

# Temporary files
*.tmp
*.swp

# Other sync apps
.nextcloudsync.log
.owncloudsync.log
.sync_*.db
.sync_*.db-wal
.sync_*.db-shm
.sync_*.db-journal

# Version control
.git/
";

/// Rules the user cannot turn off: the sync's own partial downloads.
pub const REQUIRED_IGNORE_RULES: &str = "*.part";

const MATCH_ROOT: &str = "";

static DEFAULTS: LazyLock<IgnoreRules> = LazyLock::new(|| {
    IgnoreRules::parse(DEFAULT_IGNORE_RULES).expect("the built-in rules are tested to be valid")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Casing {
    Sensitive,
    Insensitive,
}

impl Casing {
    const fn of_this_system() -> Self {
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            Self::Insensitive
        } else {
            Self::Sensitive
        }
    }
}

/// A rule that is not valid `.gitignore` syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidRule {
    /// The 1-based line of the rule in the text it came from.
    pub line: usize,
    pub reason: String,
}

impl fmt::Display for InvalidRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.reason)
    }
}

impl std::error::Error for InvalidRule {}

/// Which files and folders the sync leaves alone, on this computer and on the server.
///
/// Paths are matched relative to the synced folder they are in, so `/build` means a `build`
/// at the top of each synced folder. Case is ignored where the file system ignores it
/// (Windows and macOS).
#[derive(Debug, Clone)]
pub struct IgnoreRules {
    required: Gitignore,
    chosen: Gitignore,
}

impl IgnoreRules {
    /// Reads rules in `.gitignore` syntax, one per line.
    ///
    /// # Errors
    ///
    /// The first line that is not a valid rule.
    pub fn parse(text: &str) -> Result<Self, InvalidRule> {
        Self::parse_with(text, Casing::of_this_system())
    }

    fn parse_with(text: &str, casing: Casing) -> Result<Self, InvalidRule> {
        Ok(Self {
            required: matcher(REQUIRED_IGNORE_RULES, casing)?,
            chosen: matcher(text, casing)?,
        })
    }

    /// The rules of a user who has not edited them.
    pub fn defaults() -> &'static Self {
        &DEFAULTS
    }

    /// Whether the entry at `relative` is ignored by a rule naming it; the caller has already
    /// left out the folders above it that are ignored.
    pub fn ignores(&self, relative: &Path, kind: NodeKind) -> bool {
        let is_dir = kind == NodeKind::Folder;
        [&self.required, &self.chosen]
            .iter()
            .any(|rules| rules.matched(relative, is_dir).is_ignore())
    }

    /// Whether the entry at `relative`, or any folder above it, is ignored.
    pub fn ignores_path_or_parent(&self, relative: &Path, kind: NodeKind) -> bool {
        if relative.has_root() {
            return false;
        }
        let is_dir = kind == NodeKind::Folder;
        [&self.required, &self.chosen].iter().any(|rules| {
            rules
                .matched_path_or_any_parents(relative, is_dir)
                .is_ignore()
        })
    }
}

impl Default for IgnoreRules {
    fn default() -> Self {
        Self::defaults().clone()
    }
}

fn matcher(text: &str, casing: Casing) -> Result<Gitignore, InvalidRule> {
    let mut builder = GitignoreBuilder::new(MATCH_ROOT);
    builder
        .case_insensitive(casing == Casing::Insensitive)
        .map_err(|err| InvalidRule {
            line: 0,
            reason: err.to_string(),
        })?;
    for (index, line) in text.lines().enumerate() {
        builder.add_line(None, line).map_err(|err| InvalidRule {
            line: index + 1,
            reason: err.to_string(),
        })?;
    }
    builder.build().map_err(|err| InvalidRule {
        line: 0,
        reason: err.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(rules: &IgnoreRules, path: &str) -> bool {
        rules.ignores(Path::new(path), NodeKind::File)
    }

    fn folder(rules: &IgnoreRules, path: &str) -> bool {
        rules.ignores(Path::new(path), NodeKind::Folder)
    }

    fn rules(text: &str) -> IgnoreRules {
        IgnoreRules::parse_with(text, Casing::Sensitive).expect("valid rules")
    }

    #[test]
    fn the_built_in_rules_are_valid() {
        assert!(IgnoreRules::parse(DEFAULT_IGNORE_RULES).is_ok());
    }

    #[test]
    fn the_defaults_leave_out_system_clutter_locks_and_temporary_files() {
        let defaults = IgnoreRules::defaults();
        for name in [
            ".DS_Store",
            "Thumbs.db",
            "desktop.ini",
            "._photo.jpg",
            "~$report.docx",
            ".~lock.report.odt#",
            "notes.tmp",
            ".notes.txt.swp",
            ".sync_4e7c4ad26ee7.db",
            ".sync_4e7c4ad26ee7.db-wal",
            ".sync_journal.db-journal",
            ".nextcloudsync.log",
        ] {
            assert!(file(defaults, name), "{name}");
        }
    }

    #[test]
    fn the_defaults_keep_dotfiles_and_ordinary_files() {
        let defaults = IgnoreRules::defaults();
        for name in [
            ".bashrc",
            ".config/nvim/init.lua",
            ".sync_notes.txt",
            "photos.db",
            "report.docx",
            ".gitignore",
        ] {
            assert!(!file(defaults, name), "{name}");
        }
    }

    #[test]
    fn the_defaults_leave_out_git_folders_at_any_depth() {
        let defaults = IgnoreRules::defaults();
        assert!(folder(defaults, ".git"));
        assert!(folder(defaults, "projects/app/.git"));
        assert!(
            !file(defaults, ".git"),
            "a worktree's .git file is not a folder"
        );
    }

    #[test]
    fn partial_downloads_are_ignored_whatever_the_rules() {
        assert!(file(&rules(""), "movie.mkv.part"));
        assert!(file(&rules("!*.part"), "movie.mkv.part"));
    }

    #[test]
    fn rules_removed_by_the_user_no_longer_apply() {
        let without_git = rules(".DS_Store");
        assert!(!folder(&without_git, ".git"));
        assert!(file(&without_git, ".DS_Store"));
    }

    #[test]
    fn a_slash_at_the_end_matches_only_folders() {
        let only_folders = rules("node_modules/");
        assert!(folder(&only_folders, "web/node_modules"));
        assert!(!file(&only_folders, "web/node_modules"));
    }

    #[test]
    fn a_slash_at_the_start_matches_only_at_the_top_of_the_synced_folder() {
        let anchored = rules("/build");
        assert!(folder(&anchored, "build"));
        assert!(!folder(&anchored, "app/build"));
    }

    #[test]
    fn double_stars_and_negations_follow_gitignore() {
        let rules = rules("*.bak\n!keep.bak\nlogs/**/*.log");
        assert!(file(&rules, "a/b/old.bak"));
        assert!(!file(&rules, "keep.bak"));
        assert!(file(&rules, "logs/2026/12/app.log"));
        assert!(!file(&rules, "app.log"));
    }

    #[test]
    fn comments_and_blank_lines_match_nothing() {
        let rules = rules("# a comment\n\n");
        assert!(!file(&rules, "# a comment"));
        assert!(!file(&rules, "anything"));
    }

    #[test]
    fn case_counts_only_where_the_file_system_respects_it() {
        let sensitive = IgnoreRules::parse_with("*.BAK", Casing::Sensitive).expect("valid");
        let insensitive = IgnoreRules::parse_with("*.BAK", Casing::Insensitive).expect("valid");
        assert!(!file(&sensitive, "old.bak"));
        assert!(file(&insensitive, "old.bak"));
    }

    #[test]
    fn everything_under_an_ignored_folder_is_ignored() {
        let defaults = IgnoreRules::defaults();
        let object = Path::new("code/.git/objects/ab/cdef");
        assert!(defaults.ignores_path_or_parent(object, NodeKind::File));
        assert!(!defaults.ignores_path_or_parent(Path::new("code/main.rs"), NodeKind::File));
    }

    #[test]
    fn an_invalid_rule_names_its_line() {
        let invalid = IgnoreRules::parse("*.tmp\n\nfile[z-a]").expect_err("a range backwards");
        assert_eq!(invalid.line, 3);
        assert!(invalid.to_string().starts_with("line 3: "), "{invalid}");
    }
}
