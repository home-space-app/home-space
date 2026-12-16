use db::{FileState, NewContent, Node, NodeKind};
use protocol::rules::MAX_NODE_NAME_CHARS;
use time::OffsetDateTime;

use crate::content::FALLBACK_MIME;

const MAX_NUMBERED_EXTENSION: usize = 32;

pub(crate) fn numbered_file_name(name: &str, number: u32) -> String {
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= MAX_NUMBERED_EXTENSION => name.split_at(dot),
        _ => (name, ""),
    };
    let suffix = format!(" ({number}){extension}");
    let room = MAX_NODE_NAME_CHARS.saturating_sub(suffix.chars().count());
    let stem: String = stem.chars().take(room).collect();
    format!("{stem}{suffix}")
}

pub(crate) fn numbered_folder_name(name: &str, number: usize) -> String {
    if number == 0 {
        name.to_owned()
    } else {
        format!("{name} ({number})")
    }
}

/// The type to store instead of a file's current one, when the file only has the fallback type
/// and `candidate` (declared by a new upload, or guessed from a new name) says more.
pub(crate) fn sharper_mime(file: &Node, candidate: &str) -> Option<String> {
    (file.kind == NodeKind::File && file.mime == FALLBACK_MIME && candidate != FALLBACK_MIME)
        .then(|| candidate.to_owned())
}

/// The type to store when an upload repeats a file's content: the upload's type whenever it
/// differs, e.g. text/plain re-uploaded as text/markdown. A fallback type tells nothing, so it
/// never replaces a known one.
pub(crate) fn uploaded_mime(file: &Node, uploaded: &str) -> Option<String> {
    (file.kind == NodeKind::File && file.mime != uploaded && uploaded != FALLBACK_MIME)
        .then(|| uploaded.to_owned())
}

pub(crate) fn same_content(file: &Node, size: i64, sha256: Option<&[u8]>) -> bool {
    file.size == size && file.sha256.as_deref() == sha256
}

pub(crate) fn not_after(content: NewContent, now: OffsetDateTime) -> NewContent {
    NewContent {
        modified_at: content.modified_at.map(|at| at.min(now)),
        ..content
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContentFate {
    Unchanged,
    Older(OffsetDateTime),
    Current,
}

impl ContentFate {
    pub(crate) fn of(file: &Node, content: &NewContent) -> Self {
        if same_content(file, content.size, Some(&content.sha256)) {
            Self::Unchanged
        } else {
            match content.modified_at {
                Some(at) if at < file.updated_at => Self::Older(at),
                _ => Self::Current,
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileMerge {
    pub(crate) identical: bool,
    pub(crate) version_offset: i32,
    pub(crate) state: FileState,
}

impl FileMerge {
    pub(crate) fn of(source: &Node, dest: &Node) -> Self {
        let identical = same_content(dest, source.size, source.sha256.as_deref());
        let (version_offset, version, current) = if identical {
            (dest.version - 1, dest.version + source.version - 1, dest)
        } else {
            (dest.version, dest.version + source.version, source)
        };
        Self {
            identical,
            version_offset,
            state: FileState {
                blob_id: current.blob_id,
                size: current.size,
                sha256: current.sha256.clone(),
                mime: current.mime.clone(),
                version,
                created_at: dest.created_at.min(source.created_at),
                updated_at: dest.updated_at.max(source.updated_at),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use db::{NodeId, UserId};
    use time::Duration;

    use super::*;

    fn file(version: i32, sha: u8, updated_at: OffsetDateTime) -> Node {
        Node {
            id: NodeId::new(),
            owner_id: UserId(uuid::Uuid::nil()),
            parent_id: None,
            kind: NodeKind::File,
            name: "a.txt".to_owned(),
            size: 1,
            sha256: Some(vec![sha; 32]),
            mime: format!("text/{sha}"),
            version,
            created_at: updated_at,
            updated_at,
            edited_on: None,
            blob_id: None,
        }
    }

    fn content(sha: u8, modified_at: Option<OffsetDateTime>) -> NewContent {
        NewContent {
            blob_id: uuid::Uuid::now_v7(),
            size: 1,
            sha256: vec![sha; 32],
            mime: "text/plain".to_owned(),
            modified_at,
        }
    }

    #[test]
    fn the_number_goes_before_the_extension() {
        assert_eq!(numbered_file_name("IMG_0001.HEIC", 1), "IMG_0001 (1).HEIC");
        assert_eq!(numbered_file_name("a.tar.gz", 2), "a.tar (2).gz");
        assert_eq!(numbered_file_name("notes", 3), "notes (3)");
        assert_eq!(numbered_folder_name("Photos", 0), "Photos");
        assert_eq!(numbered_folder_name("Photos", 2), "Photos (2)");
    }

    #[test]
    fn a_leading_dot_or_an_overlong_extension_is_not_an_extension() {
        assert_eq!(numbered_file_name(".bashrc", 1), ".bashrc (1)");
        let long = format!("a.{}", "x".repeat(40));
        assert_eq!(numbered_file_name(&long, 1), format!("{long} (1)"));
    }

    #[test]
    fn a_numbered_name_stays_within_the_limit_on_names() {
        let name = format!("{}.jpg", "é".repeat(MAX_NODE_NAME_CHARS - 4));
        let numbered = numbered_file_name(&name, 12);
        assert_eq!(numbered.chars().count(), MAX_NODE_NAME_CHARS);
        assert!(numbered.ends_with(" (12).jpg"));
    }

    #[test]
    fn content_is_unchanged_older_or_current() {
        let now = OffsetDateTime::now_utc();
        let current = file(3, 1, now);
        let cases = [
            (content(1, None), ContentFate::Unchanged),
            (
                content(1, Some(now - Duration::days(1))),
                ContentFate::Unchanged,
            ),
            (content(2, None), ContentFate::Current),
            (content(2, Some(now)), ContentFate::Current),
            (
                content(2, Some(now - Duration::days(1))),
                ContentFate::Older(now - Duration::days(1)),
            ),
        ];
        for (content, fate) in cases {
            assert_eq!(ContentFate::of(&current, &content), fate, "{content:?}");
        }
    }

    #[test]
    fn a_time_in_the_future_counts_as_now() {
        let now = OffsetDateTime::now_utc();
        let later = not_after(content(1, Some(now + Duration::hours(1))), now);
        let earlier = not_after(content(1, Some(now - Duration::hours(1))), now);
        assert_eq!(later.modified_at, Some(now));
        assert_eq!(earlier.modified_at, Some(now - Duration::hours(1)));
        assert_eq!(not_after(content(1, None), now).modified_at, None);
    }

    #[test]
    fn merging_different_content_makes_the_source_current_after_the_history_of_both() {
        let old = OffsetDateTime::UNIX_EPOCH;
        let new = old + Duration::days(1);
        let (source, dest) = (file(2, 1, new), file(3, 2, old));
        let merge = FileMerge::of(&source, &dest);
        assert!(!merge.identical);
        assert_eq!((merge.version_offset, merge.state.version), (3, 5));
        assert_eq!(merge.state.sha256, source.sha256);
        assert_eq!(merge.state.mime, source.mime);
        assert_eq!((merge.state.created_at, merge.state.updated_at), (old, new));
    }

    #[test]
    fn merging_identical_content_adds_only_the_older_versions_of_the_source() {
        let at = OffsetDateTime::UNIX_EPOCH;
        let (source, dest) = (file(2, 1, at), file(3, 1, at));
        let merge = FileMerge::of(&source, &dest);
        assert!(merge.identical);
        assert_eq!((merge.version_offset, merge.state.version), (2, 4));
        assert_eq!(merge.state.mime, dest.mime);
    }

    #[test]
    fn only_a_fallback_type_is_replaced_by_a_sharper_one() {
        let mut stored = file(1, 1, OffsetDateTime::UNIX_EPOCH);
        stored.mime = FALLBACK_MIME.to_owned();
        assert_eq!(
            sharper_mime(&stored, "text/plain").as_deref(),
            Some("text/plain")
        );
        assert_eq!(sharper_mime(&stored, FALLBACK_MIME), None);
        stored.mime = "text/markdown".to_owned();
        assert_eq!(sharper_mime(&stored, "text/plain"), None);
    }

    #[test]
    fn a_repeated_upload_sets_any_known_type_it_brings() {
        let mut stored = file(1, 1, OffsetDateTime::UNIX_EPOCH);
        stored.mime = "text/plain".to_owned();
        assert_eq!(
            uploaded_mime(&stored, "text/markdown").as_deref(),
            Some("text/markdown")
        );
        assert_eq!(uploaded_mime(&stored, "text/plain"), None);
        assert_eq!(uploaded_mime(&stored, FALLBACK_MIME), None);
    }

    #[test]
    fn folders_keep_their_type() {
        let mut folder = file(1, 1, OffsetDateTime::UNIX_EPOCH);
        folder.kind = NodeKind::Folder;
        folder.mime = FALLBACK_MIME.to_owned();
        assert_eq!(sharper_mime(&folder, "text/plain"), None);
    }
}
