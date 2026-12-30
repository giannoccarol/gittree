use std::path::{Component, Path, PathBuf};

use super::repository::Repository;
use super::status::{Status, parse_status};
use crate::error::{Error, Result, ResultExt};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: String,
    /// None when detached.
    pub branch: Option<String>,
    /// The reason, possibly empty, when the worktree is locked.
    pub locked: Option<String>,
    /// The reason when Git considers the worktree stale.
    pub prunable: Option<String>,
    /// None when the directory cannot be read.
    pub status: Option<WorktreeStatus>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorktreeStatus {
    pub changes: usize,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone)]
pub struct WorktreeRequest<'a> {
    pub directory: &'a Path,
    pub branch: &'a str,
    /// Creates `branch` from this revision. None checks out an existing branch.
    pub new_branch_from: Option<&'a str>,
}

impl From<&Status> for WorktreeStatus {
    fn from(status: &Status) -> Self {
        Self {
            changes: status.files.len(),
            ahead: status.ahead,
            behind: status.behind,
        }
    }
}

impl Repository {
    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        self.worktrees_knowing(None)
    }

    /// `known` is the status of this worktree, when it was read a moment ago.
    pub fn worktrees_knowing(&self, known: Option<&Status>) -> Result<Vec<Worktree>> {
        self.exclusive(|| {
            let list = ["worktree", "list", "--porcelain", "-z"];
            // Git before 2.36 does not know `-z` here.
            let raw = self
                .git
                .run(&list)
                .or_else(|_| Ok(self.git.run(&list[..3])?.replace('\n', "\0")))
                .context("Failed to get worktrees")?;
            let mut worktrees = parse_worktrees(&raw);
            for worktree in &mut worktrees {
                worktree.status = match known {
                    Some(status) if worktree.path == self.path() => Some(status.into()),
                    _ => self.worktree_status(&worktree.path),
                };
            }
            Ok(worktrees)
        })
    }

    fn worktree_status(&self, path: &Path) -> Option<WorktreeStatus> {
        let args = [
            "-C",
            path.to_str()?,
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
        ];
        Some((&parse_status(&self.git.run(&args).ok()?)).into())
    }

    pub fn create_worktree(&self, request: &WorktreeRequest<'_>) -> Result<PathBuf> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            let directory = worktree_directory(request.directory)?;
            self.assert_branch_name(request.branch)?;
            let args = match request.new_branch_from {
                Some(base) => {
                    self.assert_commit(base)?;
                    vec!["worktree", "add", "-b", request.branch, directory, base]
                }
                None => vec!["worktree", "add", directory, request.branch],
            };
            self.git.run(&args).context("Failed to create worktree")?;
            Ok(PathBuf::from(directory))
        })
    }

    /// Git refuses when the worktree has changes or is locked.
    pub fn remove_worktree(&self, directory: &Path) -> Result<()> {
        self.worktree_command(
            directory,
            &["worktree", "remove"],
            "Failed to remove worktree",
        )
    }

    pub fn lock_worktree(&self, directory: &Path, reason: &str) -> Result<()> {
        if reason.chars().count() > 200 || reason.contains(['\0', '\r', '\n']) {
            return Err(Error::rejected("Invalid worktree lock reason"));
        }
        let mut args = vec!["worktree", "lock"];
        if !reason.trim().is_empty() {
            args.extend(["--reason", reason.trim()]);
        }
        self.worktree_command(directory, &args, "Failed to lock worktree")
    }

    pub fn unlock_worktree(&self, directory: &Path) -> Result<()> {
        self.worktree_command(
            directory,
            &["worktree", "unlock"],
            "Failed to unlock worktree",
        )
    }

    fn worktree_command(&self, directory: &Path, args: &[&str], action: &str) -> Result<()> {
        self.exclusive(|| {
            let mut args = args.to_vec();
            args.push(worktree_directory(directory)?);
            self.git.run(&args).map(drop).context(action)
        })
    }
}

fn worktree_directory(directory: &Path) -> Result<&str> {
    directory
        .to_str()
        .filter(|text| directory.is_absolute() && !text.contains(['\0', '\r', '\n']))
        .filter(|_| {
            !directory
                .components()
                .any(|part| part == Component::ParentDir)
        })
        .ok_or_else(|| Error::rejected("Invalid worktree directory"))
}

fn parse_worktrees(raw: &str) -> Vec<Worktree> {
    let mut worktrees: Vec<Worktree> = Vec::new();
    for line in super::nul_separated(raw) {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            worktrees.push(Worktree {
                path: value.into(),
                ..Default::default()
            });
            continue;
        }
        let Some(current) = worktrees.last_mut() else {
            continue;
        };
        match key {
            "HEAD" => current.head = value.to_owned(),
            "branch" => {
                current.branch = Some(
                    value
                        .strip_prefix("refs/heads/")
                        .unwrap_or(value)
                        .to_owned(),
                );
            }
            "locked" => current.locked = Some(value.to_owned()),
            "prunable" => current.prunable = Some(value.to_owned()),
            _ => {}
        }
    }
    worktrees
}
