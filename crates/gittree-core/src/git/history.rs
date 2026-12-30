use std::sync::Arc;

use super::DIFF_FORMAT;
use super::blame::{BlameRow, parse_blame};
use super::exec::BoundedText;
use super::graph::{COMMIT_FORMAT, GraphCommit, parse_commits};
use super::patch::{FilePatch, parse_file_patch};
use super::repository::Repository;
use crate::error::{Error, Result, ResultExt};
use crate::validate::{self, Symlinks};

/// A long-lived branch can differ by hundreds of megabytes.
const COMPARISON_DIFF_LIMIT: usize = 1024 * 1024;
const COMMIT_DIFF_LIMIT: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetail {
    pub hash: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub date: i64,
    pub subject: String,
    /// The message after the subject.
    pub body: String,
    /// Changes against the first parent, or the empty tree for a root commit.
    pub diff: BoundedText,
}

#[derive(Debug, Clone)]
pub struct BranchComparison {
    /// Changes of the compared branch since it left the base.
    pub diff: BoundedText,
    pub commits: Vec<Arc<GraphCommit>>,
    pub total_commits: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub old_path: Option<String>,
    /// Status letter: `A`, `M`, `D`, `R`, `C`, `T`.
    pub status: char,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitComparison {
    pub files: Vec<FileChange>,
    pub diff: BoundedText,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflogEntry {
    pub hash: String,
    /// `HEAD@{0}`
    pub selector: String,
    pub message: String,
    /// Commit date in seconds since the epoch.
    pub date: i64,
}

impl Repository {
    /// The newest commits reachable from `revision`, or from HEAD.
    pub fn log(&self, revision: Option<&str>, max_count: usize) -> Result<Vec<Arc<GraphCommit>>> {
        self.exclusive(|| {
            let revision = revision.unwrap_or("HEAD");
            validate::safe_ref(revision)?;
            let max = format!("--max-count={}", max_count.clamp(1, 1000));
            let raw = self
                .git
                .run(&["log", "-z", &max, COMMIT_FORMAT, revision, "--"])
                .context("Failed to get log")?;
            Ok(parse_commits(&raw))
        })
    }

    pub fn commit_detail(&self, hash: &str) -> Result<CommitDetail> {
        self.exclusive(|| {
            validate::safe_ref(hash)?;
            let revision = format!("{hash}^{{commit}}");
            let mut args = vec!["-c", "core.quotePath=false", "show"];
            args.extend(DIFF_FORMAT);
            args.extend([
                "--diff-merges=first-parent",
                "--patch",
                "--format=%H%x00%P%x00%aN%x00%aE%x00%at%x00%s%x00%b%x00",
                &revision,
                "--",
            ]);
            let output = self
                .git
                .run_bounded(&args, COMMIT_DIFF_LIMIT)
                .context("Failed to get commit detail")?;
            parse_commit_detail(output)
                .ok_or_else(|| Error::rejected(format!("Unexpected output for commit {hash}")))
        })
    }

    pub fn compare_branches(
        &self,
        base: &str,
        compare: &str,
        max_commits: usize,
    ) -> Result<BranchComparison> {
        self.exclusive(|| {
            validate::safe_ref(base)?;
            validate::safe_ref(compare)?;
            let read = || -> Result<BranchComparison> {
                let range = format!("{base}..{compare}");
                let changes = format!("{base}...{compare}");
                let count = self.git.run(&["rev-list", "--count", &range, "--"])?;
                Ok(BranchComparison {
                    diff: self
                        .git
                        .run_bounded(&self.diff_args(&[&changes], &[]), COMPARISON_DIFF_LIMIT)?,
                    commits: self.log(Some(&range), max_commits)?,
                    total_commits: count.trim().parse().unwrap_or(0),
                })
            };
            read().context("Failed to compare branches")
        })
    }

    pub fn compare_commits(&self, from: &str, to: &str) -> Result<CommitComparison> {
        self.exclusive(|| {
            self.assert_commit(from)?;
            self.assert_commit(to)?;
            let read = || -> Result<CommitComparison> {
                let names = self
                    .git
                    .run(&self.diff_args(&["--name-status", "-z", from, to], &[]))?;
                Ok(CommitComparison {
                    files: parse_name_status(&names),
                    diff: self
                        .git
                        .run_bounded(&self.diff_args(&[from, to], &[]), COMMIT_DIFF_LIMIT)?,
                })
            };
            read().context("Failed to compare commits")
        })
    }

    pub fn commit_file_diff(&self, from: &str, to: &str, path: &str) -> Result<FilePatch> {
        self.exclusive(|| {
            self.assert_commit(from)?;
            self.assert_commit(to)?;
            let path = self.relative_path(path, Symlinks::Allow)?;
            let patch = self
                .git
                .run(&self.diff_args(&["--unified=3", from, to], &[&path]))
                .context("Failed to get commit file diff")?;
            Ok(parse_file_patch(&path, false, &patch))
        })
    }

    pub fn blame(&self, path: &str, revision: &str) -> Result<Vec<BlameRow>> {
        self.exclusive(|| {
            let path = self.relative_path(path, Symlinks::Allow)?;
            validate::safe_ref(revision)?;
            let raw = self
                .git
                .run(&["blame", "--line-porcelain", revision, "--", &path])
                .context("Failed to get blame")?;
            Ok(parse_blame(&raw))
        })
    }

    pub fn reflog(&self, max_count: usize) -> Result<Vec<ReflogEntry>> {
        self.exclusive(|| {
            let max = format!("--max-count={}", max_count.clamp(1, 500));
            let raw = self
                .git
                .run(&["reflog", "-z", &max, "--format=%H%x1f%gd%x1f%ct%x1f%gs"])
                .context("Failed to get reflog")?;
            Ok(super::nul_separated(&raw)
                .filter_map(|record| {
                    let mut fields = record.splitn(4, '\x1f');
                    Some(ReflogEntry {
                        hash: fields.next()?.to_owned(),
                        selector: fields.next()?.to_owned(),
                        date: fields.next()?.parse().ok()?,
                        message: fields.next()?.to_owned(),
                    })
                })
                .collect())
        })
    }

    pub fn file_tree(&self, revision: &str) -> Result<Vec<String>> {
        self.exclusive(|| {
            validate::safe_ref(revision)?;
            let raw = self
                .git
                .run(&[
                    "ls-tree",
                    "-r",
                    "--name-only",
                    "-z",
                    "--full-tree",
                    revision,
                ])
                .context("Failed to get file tree")?;
            Ok(super::nul_separated(&raw).map(str::to_owned).collect())
        })
    }

    /// Overwrites the file in the working tree with its version in `commit`.
    pub fn restore_file(&self, commit: &str, path: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_commit(commit)?;
            let path = self.relative_path(path, Symlinks::Reject)?;
            self.git
                .run(&[
                    "--literal-pathspecs",
                    "restore",
                    "--source",
                    commit,
                    "--worktree",
                    "--",
                    &path,
                ])
                .map(drop)
                .context("Failed to restore file")
        })
    }
}

fn parse_commit_detail(output: BoundedText) -> Option<CommitDetail> {
    let mut fields = output.text.splitn(8, '\0');
    let mut detail = CommitDetail {
        hash: fields.next().filter(|hash| !hash.is_empty())?.to_owned(),
        parents: fields
            .next()?
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        author_name: fields.next()?.to_owned(),
        author_email: fields.next()?.to_owned(),
        date: fields.next()?.parse().unwrap_or(0),
        subject: fields.next()?.to_owned(),
        body: fields.next()?.trim().to_owned(),
        diff: BoundedText {
            text: Arc::default(),
            truncated: output.truncated,
        },
    };
    let diff = fields.next()?.trim_start_matches('\n').len();
    // The diff stays where it is, without a second copy of it.
    let mut text = Arc::unwrap_or_clone(output.text);
    text.drain(..text.len() - diff);
    detail.diff.text = Arc::new(text);
    Some(detail)
}

fn parse_name_status(raw: &str) -> Vec<FileChange> {
    let mut fields = super::nul_separated(raw);
    let mut files = Vec::new();
    while let (Some(status), Some(first)) =
        (fields.next().and_then(|s| s.chars().next()), fields.next())
    {
        let (old_path, path) = match status {
            'R' | 'C' => (
                Some(first.to_owned()),
                fields.next().unwrap_or("").to_owned(),
            ),
            _ => (None, first.to_owned()),
        };
        files.push(FileChange {
            path,
            old_path,
            status,
        });
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_status_keeps_both_names_of_a_rename() {
        let files = parse_name_status("M\0a b.txt\0R087\0old.txt\0new.txt\0D\0gone\0");
        assert_eq!(files.len(), 3);
        assert_eq!(
            files[0],
            FileChange {
                path: "a b.txt".into(),
                old_path: None,
                status: 'M'
            }
        );
        assert_eq!(
            files[1],
            FileChange {
                path: "new.txt".into(),
                old_path: Some("old.txt".into()),
                status: 'R'
            }
        );
        assert_eq!(files[2].status, 'D');
    }
}
