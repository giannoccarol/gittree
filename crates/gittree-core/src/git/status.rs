//! Parser for `git status --porcelain=v2 --branch -z`.

use std::collections::HashSet;

/// For looks that nobody asked for: without it Git may write the index down
/// again, and a command of the user at the same moment would find it locked.
pub const NO_LOCKS: &str = "--no-optional-locks";

/// Arguments whose output `parse_status` reads.
pub const STATUS_ARGS: [&str; 5] = [
    "status",
    "--porcelain=v2",
    "--branch",
    "-z",
    "--untracked-files=all",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusFile {
    pub path: String,
    /// Previous path of a renamed or copied file.
    pub old_path: Option<String>,
    /// Status letter in the index, a space when unchanged, `?` when untracked.
    pub index: char,
    /// Status letter in the working tree, with the same conventions.
    pub worktree: char,
    pub conflicted: bool,
    pub submodule: bool,
}

impl StatusFile {
    pub fn untracked(&self) -> bool {
        self.index == '?'
    }

    pub fn staged(&self) -> bool {
        !self.untracked() && self.index != ' '
    }

    pub fn unstaged(&self) -> bool {
        self.untracked() || self.worktree != ' '
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// Checked-out branch, `HEAD` when detached.
    pub current: String,
    pub detached: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<StatusFile>,
}

impl Status {
    pub fn is_clean(&self) -> bool {
        self.files.is_empty()
    }

    /// Local changes that stop a merge writing the `incoming` paths. When it
    /// makes a merge commit, Git also refuses anything already staged.
    pub fn blocking_merge(&self, incoming: &[String], merge_commit: bool) -> Vec<String> {
        let incoming: HashSet<&str> = incoming.iter().map(String::as_str).collect();
        let blocks = |file: &&StatusFile| {
            let old_path = file.old_path.as_deref();
            incoming.contains(file.path.as_str())
                || old_path.is_some_and(|path| incoming.contains(path))
                || (merge_commit && file.staged())
        };
        let files = self.files.iter().filter(blocks);
        files.map(|file| file.path.clone()).collect()
    }
}

pub fn parse_status(raw: &str) -> Status {
    let mut status = Status::default();
    let mut records = raw.split('\0');
    while let Some(record) = records.next() {
        let Some((kind, rest)) = record.split_once(' ') else {
            continue;
        };
        match kind {
            "#" => parse_header(rest, &mut status),
            "1" => push(&mut status, rest, 6, None, false),
            "2" => push(&mut status, rest, 7, records.next(), false),
            "u" => push(&mut status, rest, 8, None, true),
            "?" => status.files.push(StatusFile {
                path: rest.to_owned(),
                old_path: None,
                index: '?',
                worktree: '?',
                conflicted: false,
                submodule: false,
            }),
            _ => {}
        }
    }
    status
}

fn parse_header(header: &str, status: &mut Status) {
    if let Some(head) = header.strip_prefix("branch.head ") {
        status.detached = head == "(detached)";
        status.current = if status.detached {
            "HEAD".to_owned()
        } else {
            head.to_owned()
        };
    } else if let Some(upstream) = header.strip_prefix("branch.upstream ") {
        status.upstream = Some(upstream.to_owned());
    } else if let Some((ahead, behind)) = header
        .strip_prefix("branch.ab +")
        .and_then(|counts| counts.split_once(" -"))
    {
        status.ahead = ahead.parse().unwrap_or(0);
        status.behind = behind.parse().unwrap_or(0);
    }
}

/// `skipped` is the number of fields between the `XY` letters and the path.
fn push(status: &mut Status, rest: &str, skipped: usize, old: Option<&str>, conflicted: bool) {
    let mut fields = rest.splitn(skipped + 2, ' ');
    let mut letters = fields
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| if c == '.' { ' ' } else { c });
    let (index, worktree) = (letters.next().unwrap_or(' '), letters.next().unwrap_or(' '));
    let submodule = fields.next().is_some_and(|field| field.starts_with('S'));
    let Some(path) = fields.nth(skipped - 1) else {
        return;
    };
    status.files.push(StatusFile {
        path: path.to_owned(),
        old_path: old.map(str::to_owned),
        index,
        worktree,
        conflicted,
        submodule,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "1111111111111111111111111111111111111111";

    #[test]
    fn reads_branch_tracking() {
        let raw = format!(
            "# branch.oid {HASH}\0# branch.head feat/a\0# branch.upstream origin/feat/a\0# branch.ab +2 -3\0"
        );
        let status = parse_status(&raw);
        assert_eq!(status.current, "feat/a");
        assert_eq!(status.upstream.as_deref(), Some("origin/feat/a"));
        assert_eq!(
            (status.ahead, status.behind, status.detached),
            (2, 3, false)
        );
        assert!(status.is_clean());
    }

    #[test]
    fn a_detached_head_is_named_head() {
        let status = parse_status("# branch.head (detached)\0");
        assert!(status.detached);
        assert_eq!(status.current, "HEAD");
    }

    #[test]
    fn reads_every_kind_of_entry() {
        let raw = format!(
            "1 M. N... 100644 100644 100644 {HASH} {HASH} staged file.txt\0\
             1 .M S.M. 160000 160000 160000 {HASH} {HASH} vendor/lib\0\
             2 R. N... 100644 100644 100644 {HASH} {HASH} R100 new name.txt\0old name.txt\0\
             u UU N... 100644 100644 100644 100644 {HASH} {HASH} {HASH} conflict file.txt\0\
             ? untracked file.txt\0"
        );
        let files = parse_status(&raw).files;
        assert_eq!(files.len(), 5);
        assert_eq!(files[0].path, "staged file.txt");
        assert!(files[0].staged() && !files[0].unstaged());
        assert!(files[1].submodule && !files[1].staged() && files[1].unstaged());
        assert_eq!(files[2].path, "new name.txt");
        assert_eq!(files[2].old_path.as_deref(), Some("old name.txt"));
        assert_eq!(files[3].path, "conflict file.txt");
        assert!(files[3].conflicted);
        assert_eq!(files[4].path, "untracked file.txt");
        assert!(files[4].untracked() && !files[4].staged() && files[4].unstaged());
    }
}
