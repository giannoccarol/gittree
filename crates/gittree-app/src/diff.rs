//! A patch prepared for the diff view.

use gittree_core::git::patch::{FilePatch, LineKind};
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Hunk,
    Added,
    Removed,
    Context,
    /// `\ No newline at end of file`
    Note,
    Binary,
}

/// A diff can have hundreds of thousands of rows, so each one only says where
/// its text is.
#[derive(Debug, Clone)]
pub struct DiffRow {
    pub kind: RowKind,
    /// Its place in the text of the file, without the leading `+`, `-` or space.
    text: Range<u32>,
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// Bytes of the shown text that differ from the line on the other side.
    pub changed: Option<Range<u32>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Added,
    Removed,
    Modified,
    Renamed,
}

#[derive(Debug, Clone)]
pub struct DiffFile {
    pub path: String,
    pub old_path: Option<String>,
    pub state: FileState,
    pub additions: usize,
    pub deletions: usize,
    /// The permissions before and after.
    pub mode_change: Option<(String, String)>,
    pub rows: Vec<DiffRow>,
    /// The text of the rows, shared by all the files of a patch.
    text: Arc<String>,
    /// Identifier of each hunk row, to stage it alone.
    pub hunks: Vec<String>,
}

impl DiffFile {
    fn new(path: String, text: Arc<String>) -> Self {
        Self {
            text,
            path,
            old_path: None,
            state: FileState::Modified,
            additions: 0,
            deletions: 0,
            mode_change: None,
            rows: Vec::new(),
            hunks: Vec::new(),
        }
    }

    /// Lock files and generated output start closed.
    pub fn is_generated(&self) -> bool {
        let name = self.path.rsplit('/').next().unwrap_or_default();
        let lock = [
            "package-lock.json",
            "yarn.lock",
            "pnpm-lock.yaml",
            "Cargo.lock",
        ];
        let more = [
            "composer.lock",
            "Gemfile.lock",
            "poetry.lock",
            "uv.lock",
            "go.sum",
            "bun.lock",
            "bun.lockb",
            "npm-shrinkwrap.json",
            "Pipfile.lock",
            "flake.lock",
            "packages.lock.json",
        ];
        lock.contains(&name)
            || more.contains(&name)
            || name.ends_with(".min.js")
            || name.ends_with(".min.css")
            || name.ends_with(".map")
    }

    /// The line as it is in the file.
    pub fn text(&self, row: &DiffRow) -> &str {
        let place = row.text.start as usize..row.text.end as usize;
        self.text.get(place).unwrap_or_default()
    }

    /// The line as it is drawn: the text system has no tab stops.
    pub fn shown(&self, row: &DiffRow) -> Cow<'_, str> {
        without_tabs(self.text(row))
    }

    pub fn of_patch(patch: &FilePatch) -> Self {
        let headers = patch.hunks.iter().map(|hunk| hunk.header.len());
        let lines = patch.hunks.iter().flat_map(|hunk| &hunk.lines);
        let size = headers.sum::<usize>() + lines.map(|line| line.content.len()).sum::<usize>();
        let mut text = String::with_capacity(size);
        let mut file = Self::new(patch.path.clone(), Arc::default());
        if patch.prelude.contains("\nnew file mode ") {
            file.state = FileState::Added;
        } else if patch.prelude.contains("\ndeleted file mode ") {
            file.state = FileState::Removed;
        }
        for hunk in &patch.hunks {
            let mut counter = Counter {
                old: hunk.old_range.as_ref().map_or(0, |range| range.start),
                new: hunk.new_range.as_ref().map_or(0, |range| range.start),
            };
            file.push(RowKind::Hunk, &hunk.header, text.len(), &mut counter);
            text.push_str(&hunk.header);
            file.hunks.push(hunk.id.clone());
            for line in &hunk.lines {
                let kind = match line.kind {
                    LineKind::Added => RowKind::Added,
                    LineKind::Deleted => RowKind::Removed,
                    LineKind::Context => RowKind::Context,
                    LineKind::NoNewline => RowKind::Note,
                };
                file.push(kind, &line.content, text.len(), &mut counter);
                text.push_str(&line.content);
            }
        }
        file.text = Arc::new(text);
        file.mark_words();
        file
    }

    /// Adds a line that starts at `at` in the text.
    fn push(&mut self, kind: RowKind, line: &str, at: usize, counter: &mut Counter) {
        let (mut old, mut new) = (None, None);
        if matches!(kind, RowKind::Removed | RowKind::Context) {
            old = Some(counter.old);
            counter.old += 1;
        }
        if matches!(kind, RowKind::Added | RowKind::Context) {
            new = Some(counter.new);
            counter.new += 1;
        }
        match kind {
            RowKind::Added => self.additions += 1,
            RowKind::Removed => self.deletions += 1,
            _ => {}
        }
        let sign = match kind {
            RowKind::Added | RowKind::Removed | RowKind::Context => line.len().min(1),
            _ => 0,
        };
        let end = line.trim_end_matches('\r').len().max(sign);
        self.rows.push(DiffRow {
            kind,
            text: small(at + sign)..small(at + end),
            old,
            new,
            changed: None,
        });
    }

    /// Marks what changed inside lines that replace each other.
    fn mark_words(&mut self) {
        let mut index = 0;
        while index < self.rows.len() {
            let run = |kind: RowKind, start: usize| {
                self.rows[start..]
                    .iter()
                    .take_while(|row| row.kind == kind)
                    .count()
            };
            let removed = run(RowKind::Removed, index);
            let added = run(RowKind::Added, index + removed);
            for offset in 0..removed.min(added) {
                let (left, right) = (index + offset, index + removed + offset);
                let (old, new) = (&self.rows[left], &self.rows[right]);
                let (a, b) = changed_ranges(&self.shown(old), &self.shown(new));
                let short = |range: Range<usize>| small(range.start)..small(range.end);
                self.rows[left].changed = a.map(short);
                self.rows[right].changed = b.map(short);
            }
            index += (removed + added).max(1);
        }
    }
}

fn without_tabs(line: &str) -> Cow<'_, str> {
    if line.contains('\t') {
        line.replace('\t', "    ").into()
    } else {
        line.into()
    }
}

/// Git is stopped long before a diff reaches 4 GB.
fn small(place: usize) -> u32 {
    u32::try_from(place).unwrap_or(u32::MAX)
}

struct Counter {
    old: u32,
    new: u32,
}

/// What is left of two lines without their common start and end. Nothing is
/// marked if they have nothing in common.
fn changed_ranges(left: &str, right: &str) -> (Option<Range<usize>>, Option<Range<usize>>) {
    let same = |(a, b): &(char, char)| a == b;
    let prefix: usize = left
        .chars()
        .zip(right.chars())
        .take_while(same)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let (left_rest, right_rest) = (&left[prefix..], &right[prefix..]);
    let suffix: usize = left_rest
        .chars()
        .rev()
        .zip(right_rest.chars().rev())
        .take_while(same)
        .map(|(a, _)| a.len_utf8())
        .sum();
    if left[..prefix].trim().is_empty() && left[left.len() - suffix..].trim().is_empty() {
        return (None, None);
    }
    let range = |text: &str| {
        let range = prefix..text.len() - suffix;
        (!range.is_empty()).then_some(range)
    };
    (range(left), range(right))
}

/// Splits the output of `git diff` into files.
pub fn parse_patch(patch: Arc<String>) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    let mut counter = Counter { old: 0, new: 0 };
    // Lines still expected in the hunk, so that a removed line `-- a` is not
    // taken for a header.
    let (mut old_left, mut new_left) = (0_u32, 0_u32);
    let mut next = 0;
    for line in patch.split_inclusive('\n') {
        let at = next;
        next += line.len();
        let line = line.strip_suffix('\n').unwrap_or(line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if old_left > 0 || new_left > 0 {
            let Some(file) = files.last_mut() else {
                continue;
            };
            let kind = match line.as_bytes().first() {
                Some(b'+') => RowKind::Added,
                Some(b'-') => RowKind::Removed,
                Some(b'\\') => RowKind::Note,
                _ => RowKind::Context,
            };
            if matches!(kind, RowKind::Removed | RowKind::Context) {
                old_left = old_left.saturating_sub(1);
            }
            if matches!(kind, RowKind::Added | RowKind::Context) {
                new_left = new_left.saturating_sub(1);
            }
            file.push(kind, line, at, &mut counter);
        } else if let Some(paths) = line.strip_prefix("diff --git ") {
            files.push(DiffFile::new(path_of_header(paths), patch.clone()));
        } else if let Some(file) = files.last_mut() {
            if line.starts_with("@@") {
                if let Some((old, new)) = hunk_ranges(line) {
                    (counter.old, old_left) = old;
                    (counter.new, new_left) = new;
                }
                file.push(RowKind::Hunk, line, at, &mut counter);
            } else if line.starts_with('\\') {
                file.push(RowKind::Note, line, at, &mut counter);
            } else if line.starts_with("new file mode ") {
                file.state = FileState::Added;
            } else if line.starts_with("deleted file mode ") {
                file.state = FileState::Removed;
            } else if let Some(path) = line.strip_prefix("rename from ") {
                file.state = FileState::Renamed;
                file.old_path = Some(unquote(path));
            } else if let Some(path) = line.strip_prefix("rename to ") {
                file.path = unquote(path);
            } else if let Some(path) = line.strip_prefix("+++ ") {
                if let Some(path) = unquote(path.trim_end_matches('\t')).strip_prefix("b/") {
                    file.path = path.to_owned();
                }
            } else if let Some(mode) = line.strip_prefix("old mode ") {
                file.mode_change = Some((mode.to_owned(), String::new()));
            } else if let Some(mode) = line.strip_prefix("new mode ") {
                if let Some((_, new)) = &mut file.mode_change {
                    *new = mode.to_owned();
                }
            } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
                file.push(RowKind::Binary, "", at, &mut counter);
            }
        }
    }
    for file in &mut files {
        file.rows.shrink_to_fit();
        file.mark_words();
    }
    files
}

/// Start and number of lines of both sides.
fn hunk_ranges(header: &str) -> Option<((u32, u32), (u32, u32))> {
    let mut parts = header.split(' ').skip(1);
    let mut range = |sign: char| {
        let part = parts.next()?.strip_prefix(sign)?;
        let (start, count) = part.split_once(',').unwrap_or((part, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    Some((range('-')?, range('+')?))
}

/// `a/src/x.rs b/src/x.rs`; both halves are the same unless the file is
/// renamed, and then a later line says the name.
fn path_of_header(paths: &str) -> String {
    if paths.starts_with('"') {
        let path = unquote(paths.split("\" ").next().unwrap_or(paths));
        return path.strip_prefix("a/").unwrap_or(&path).to_owned();
    }
    let half = paths.len() / 2;
    let path = paths.get(half + 1..).unwrap_or(paths);
    path.strip_prefix("b/").unwrap_or(path).to_owned()
}

/// Git quotes names with special characters like C strings.
fn unquote(name: &str) -> String {
    let Some(inner) = name.strip_prefix('"') else {
        return name.to_owned();
    };
    let inner = inner.strip_suffix('"').unwrap_or(inner);
    let mut bytes = Vec::with_capacity(inner.len());
    let mut rest = inner.bytes().peekable();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match rest.next() {
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            Some(digit @ b'0'..=b'7') => {
                let mut value = u32::from(digit - b'0');
                while let Some(digit @ b'0'..=b'7') = rest.peek().copied().filter(|_| value < 32) {
                    value = value * 8 + u32::from(digit - b'0');
                    rest.next();
                }
                bytes.push(u8::try_from(value).unwrap_or(b'?'));
            }
            Some(other) => bytes.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A line of the side by side view, with the places of its rows in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitRow {
    Full(u32),
    Pair(Option<u32>, Option<u32>),
}

/// Puts removed and added lines next to each other.
pub fn split_rows(rows: &[DiffRow]) -> Vec<SplitRow> {
    let mut result = Vec::with_capacity(rows.len());
    let mut index = 0;
    while let Some(row) = rows.get(index) {
        let place = small(index);
        match row.kind {
            RowKind::Context => result.push(SplitRow::Pair(Some(place), Some(place))),
            RowKind::Removed | RowKind::Added => {
                let run = |kind: RowKind, start: usize| {
                    let same = rows[start..].iter().take_while(|row| row.kind == kind);
                    small(start)..small(start + same.count())
                };
                let mut removed = run(RowKind::Removed, index);
                let mut added = run(RowKind::Added, index + removed.len());
                index += removed.len() + added.len();
                for _ in 0..removed.len().max(added.len()) {
                    result.push(SplitRow::Pair(removed.next(), added.next()));
                }
                continue;
            }
            _ => result.push(SplitRow::Full(place)),
        }
        index += 1;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,4 +1,4 @@ fn main\n one\n-let a = 1;\n--- gone\n+let b = 1;\n+more\n last\ndiff --git a/old name.txt b/new name.txt\nsimilarity index 100%\nrename from old name.txt\nrename to new name.txt\ndiff --git a/logo.png b/logo.png\nnew file mode 100644\nindex 0..1\nBinary files /dev/null and b/logo.png differ\ndiff --git \"a/caff\\303\\250.txt\" \"b/caff\\303\\250.txt\"\ndeleted file mode 100644\n";

    #[test]
    fn files_and_line_numbers() {
        let files = parse_patch(PATCH.to_owned().into());
        let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["src/a.rs", "new name.txt", "logo.png", "caffè.txt"]);
        let first = &files[0];
        assert_eq!((first.additions, first.deletions), (2, 2));
        let numbers: Vec<_> = first.rows.iter().map(|row| (row.old, row.new)).collect();
        assert_eq!(numbers[1], (Some(1), Some(1)));
        assert_eq!(numbers[3], (Some(3), None));
        assert_eq!(numbers[6], (Some(4), Some(4)));
        assert_eq!(first.text(&first.rows[3]), "-- gone");
        assert_eq!(first.rows[2].changed, Some(4..5));
        assert_eq!(files[1].old_path.as_deref(), Some("old name.txt"));
        assert_eq!(files[2].rows[0].kind, RowKind::Binary);
        assert_eq!(
            (files[2].state, files[3].state),
            (FileState::Added, FileState::Removed)
        );
    }

    #[test]
    fn split_view_pairs_the_changes() {
        let files = parse_patch(PATCH.to_owned().into());
        let rows = split_rows(&files[0].rows);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0], SplitRow::Full(0));
        let SplitRow::Pair(Some(old), Some(new)) = rows[3] else {
            panic!("the third change has two sides: {:?}", rows[3]);
        };
        let text = |row: u32| files[0].text(&files[0].rows[row as usize]);
        assert_eq!((text(old), text(new)), ("-- gone", "more"));
    }

    #[test]
    fn tabs_are_drawn_as_spaces_but_copied_as_they_are() {
        let patch =
            "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-\tone two\r\n+\tone three\r\n";
        let files = parse_patch(patch.to_owned().into());
        let (old, new) = (&files[0].rows[1], &files[0].rows[2]);
        assert_eq!(files[0].text(old), "\tone two");
        assert_eq!(files[0].shown(old), "    one two");
        let changed = new.changed.clone().unwrap();
        let shown = files[0].shown(new);
        assert_eq!(&shown[changed.start as usize..changed.end as usize], "hree");
    }

    #[test]
    fn a_row_is_small_and_its_text_is_not_copied() {
        assert!(size_of::<DiffRow>() <= 40, "{}", size_of::<DiffRow>());
        let patch = Arc::new(PATCH.to_owned());
        let files = parse_patch(patch.clone());
        assert!(std::ptr::eq(files[0].text.as_str(), patch.as_str()));
    }

    #[test]
    fn unrelated_lines_have_no_marks() {
        assert_eq!(changed_ranges("alpha", "beta"), (Some(0..4), Some(0..3)));
        assert_eq!(changed_ranges("  foo", "  bar"), (None, None));
        assert_eq!(changed_ranges("è a", "è ab"), (None, Some(4..5)));
    }
}
