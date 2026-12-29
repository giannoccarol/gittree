//! Parser for the patch of one file, with ids that identify single hunks.

use regex::Regex;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

static BINARY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^(?:GIT binary patch|Binary files .* differ)$").unwrap());
static HUNK_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^@@ ").unwrap());
static HUNK_RANGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").unwrap());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffRange {
    pub start: u32,
    pub lines: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Added,
    Deleted,
    Context,
    /// `\ No newline at end of file`
    NoNewline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// The line with its leading marker.
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// Changes with the side, the path and the text of the hunk.
    pub id: String,
    pub header: String,
    pub old_range: Option<DiffRange>,
    pub new_range: Option<DiffRange>,
    pub lines: Vec<DiffLine>,
    /// Exact text, used to apply the hunk on its own.
    pub raw: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilePatch {
    pub path: String,
    pub staged: bool,
    pub binary: bool,
    /// Everything before the first hunk.
    pub prelude: String,
    pub hunks: Vec<Hunk>,
}

pub fn parse_file_patch(path: &str, staged: bool, patch: &str) -> FilePatch {
    let starts: Vec<usize> = HUNK_START
        .find_iter(patch)
        .map(|found| found.start())
        .collect();
    let prelude = &patch[..starts.first().copied().unwrap_or(patch.len())];
    let hunks = starts
        .iter()
        .enumerate()
        .map(|(index, start)| {
            let end = starts.get(index + 1).copied().unwrap_or(patch.len());
            parse_hunk(path, staged, &patch[*start..end])
        })
        .collect();
    FilePatch {
        path: path.to_owned(),
        staged,
        // Only the prelude can say so: a hunk line always starts with a marker.
        binary: BINARY.is_match(prelude),
        prelude: prelude.to_owned(),
        hunks,
    }
}

fn parse_hunk(path: &str, staged: bool, raw: &str) -> Hunk {
    let mut lines = raw.strip_suffix('\n').unwrap_or(raw).split('\n');
    let header = lines.next().unwrap_or("").to_owned();
    let range = HUNK_RANGE.captures(&header);
    let side = |start: usize| {
        let captures = range.as_ref()?;
        Some(DiffRange {
            start: captures.get(start)?.as_str().parse().ok()?,
            lines: captures
                .get(start + 1)
                .map_or(Some(1), |count| count.as_str().parse().ok())?,
        })
    };
    let (old_range, new_range) = (side(1), side(3));
    let mut hash = Sha256::new();
    hash.update(if staged { "staged" } else { "unstaged" });
    hash.update([0]);
    hash.update(path);
    hash.update([0]);
    hash.update(raw);
    Hunk {
        id: format!("{:x}", hash.finalize()),
        old_range,
        new_range,
        lines: lines
            .map(|line| DiffLine {
                kind: match line.as_bytes().first() {
                    Some(b'+') => LineKind::Added,
                    Some(b'-') => LineKind::Deleted,
                    Some(b'\\') => LineKind::NoNewline,
                    _ => LineKind::Context,
                },
                content: line.to_owned(),
            })
            .collect(),
        header,
        raw: raw.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n\
        @@ -1,2 +1,3 @@ fn main\n one\n-two\n+2\n+3\n@@ -10 +11 @@\n-x\n+y\n\\ No newline at end of file\n";

    #[test]
    fn splits_hunks_and_ranges() {
        let patch = parse_file_patch("a.txt", false, PATCH);
        assert!(!patch.binary);
        assert!(patch.prelude.ends_with("+++ b/a.txt\n"));
        assert_eq!(patch.hunks.len(), 2);
        assert_eq!(patch.hunks[0].header, "@@ -1,2 +1,3 @@ fn main");
        assert_eq!(
            patch.hunks[0].old_range,
            Some(DiffRange { start: 1, lines: 2 })
        );
        assert_eq!(
            patch.hunks[0].new_range,
            Some(DiffRange { start: 1, lines: 3 })
        );
        assert_eq!(
            patch.hunks[1].old_range,
            Some(DiffRange {
                start: 10,
                lines: 1
            })
        );
        let kinds: Vec<_> = patch.hunks[1].lines.iter().map(|line| line.kind).collect();
        assert_eq!(
            kinds,
            [LineKind::Deleted, LineKind::Added, LineKind::NoNewline]
        );
    }

    #[test]
    fn the_parts_rebuild_the_patch() {
        let patch = parse_file_patch("a.txt", false, PATCH);
        let hunks: String = patch.hunks.iter().map(|hunk| hunk.raw.as_str()).collect();
        assert_eq!(format!("{}{hunks}", patch.prelude), PATCH);
    }

    #[test]
    fn hunk_ids_depend_on_side_and_path() {
        let id = |path, staged| parse_file_patch(path, staged, PATCH).hunks[0].id.clone();
        assert_eq!(id("a.txt", false), id("a.txt", false));
        assert_ne!(id("a.txt", false), id("a.txt", true));
        assert_ne!(id("a.txt", false), id("b.txt", false));
    }

    #[test]
    fn recognizes_binary_files() {
        assert!(parse_file_patch("a", false, "GIT binary patch\nliteral 1\n").binary);
        assert!(parse_file_patch("a", false, "Binary files a/a and b/a differ\n").binary);
        assert!(!parse_file_patch("a", false, "@@ -1 +1 @@\n GIT binary patch\n").binary);
    }
}
