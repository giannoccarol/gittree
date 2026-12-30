use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::time::UNIX_EPOCH;

use super::operations::OperationState;
use super::patch::{FilePatch, Hunk, parse_file_patch};
use super::repository::Repository;
use super::status::{NO_LOCKS, STATUS_ARGS, Status, StatusFile, parse_status};
use super::submodules::Submodule;
use crate::error::{Error, Result};
use crate::validate::Symlinks;

pub type ChangedFile = StatusFile;

/// The changes of a working tree and the fingerprint that identifies them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingTree {
    /// Every mutation has to name the snapshot it was decided on.
    pub snapshot: String,
    /// `HEAD` when detached.
    pub branch: String,
    pub files: Vec<ChangedFile>,
    pub submodules: Vec<Submodule>,
}

/// How a repository is besides its references and its history.
#[derive(Debug, Clone)]
pub struct RepositoryState {
    pub status: Status,
    pub operation: Option<OperationState>,
    /// None while an operation waits, or if the changes cannot be read.
    pub worktree: Option<WorkingTree>,
}

impl WorkingTree {
    pub fn staged(&self) -> impl Iterator<Item = &ChangedFile> {
        self.files.iter().filter(|file| file.staged())
    }

    pub fn unstaged(&self) -> impl Iterator<Item = &ChangedFile> {
        self.files.iter().filter(|file| file.unstaged())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Staged,
    Unstaged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkingFileDiff {
    Patch(FilePatch),
    /// Status reports the file, but its content equals the index.
    MatchesIndex,
}

const STALE: &str = "Working tree changed; refresh Changes and try again";
const MAX_HUNKS: usize = 200;

impl Repository {
    pub fn working_tree(&self) -> Result<WorkingTree> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.tree_of(self.status()?)
        })
    }

    /// The changes and the status they come from, for a look that nobody asked
    /// for: it leaves the index alone, so that a command given elsewhere at the
    /// same moment does not find it locked.
    pub fn look_at_changes(&self) -> Result<(WorkingTree, Status)> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            let mut args = vec![NO_LOCKS];
            args.extend(STATUS_ARGS);
            let status = parse_status(&self.git.run(&args)?);
            Ok((self.tree_of(status.clone())?, status))
        })
    }

    /// Asks for the status once: on a large working tree it is the slow part.
    pub fn state(&self) -> Result<RepositoryState> {
        self.exclusive(|| {
            let operation = self.operation_state()?;
            let status = self.status()?;
            let free = operation.is_none();
            Ok(RepositoryState {
                worktree: free.then(|| self.tree_of(status.clone()).ok()).flatten(),
                operation,
                status,
            })
        })
    }

    fn tree_of(&self, mut status: Status) -> Result<WorkingTree> {
        self.exclusive(|| {
            let mut hash = Sha256::new();
            let mut add = |part: &str| {
                hash.update(part.len().to_string());
                hash.update([0]);
                hash.update(part);
            };
            add(&status.current);
            for file in &mut status.files {
                // Git marks a nested repository with a trailing slash.
                file.path = self.relative_path(&file.path, Symlinks::Allow)?;
                add(&file.path);
                add(&format!("{}{}", file.index, file.worktree));
                if let Ok(metadata) = self.path().join(&file.path).symlink_metadata() {
                    let modified = metadata
                        .modified()
                        .ok()
                        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |time| time.as_nanos());
                    add(&format!("{}:{modified}", metadata.len()));
                }
            }
            add(&self
                .git
                .run(&["diff", "--cached", "--raw", "-z", "--no-abbrev"])?);
            Ok(WorkingTree {
                snapshot: format!("{:x}", hash.finalize()),
                branch: status.current,
                files: status.files,
                // Knowing the submodules is a bonus, never a reason to fail.
                submodules: self.submodules().unwrap_or_default(),
            })
        })
    }

    pub fn stage(&self, snapshot: &str, paths: &[String]) -> Result<WorkingTree> {
        self.exclusive(|| {
            let paths = self.selection(snapshot, paths)?;
            self.run_with_paths(&["add"], &paths)?;
            self.working_tree()
        })
    }

    pub fn unstage(&self, snapshot: &str, paths: &[String]) -> Result<WorkingTree> {
        self.exclusive(|| {
            let paths = self.selection(snapshot, paths)?;
            if self.head_exists()? {
                self.run_with_paths(&["restore", "--staged"], &paths)?;
            } else {
                self.run_with_paths(&["rm", "--cached", "--force", "--ignore-unmatch"], &paths)?;
            }
            self.working_tree()
        })
    }

    /// Restores tracked files from the index and deletes untracked ones.
    pub fn discard(&self, snapshot: &str, paths: &[String]) -> Result<WorkingTree> {
        self.exclusive(|| {
            let paths = self.selection(snapshot, paths)?;
            let tree = self.working_tree()?;
            let mut tracked = Vec::new();
            let mut untracked = Vec::new();
            for path in paths {
                let file = tree.files.iter().find(|file| file.path == path);
                if file.is_some_and(|file| file.conflicted) {
                    return Err(Error::rejected(format!(
                        "Resolve the conflict in {path} before discarding it"
                    )));
                }
                if !file.is_some_and(StatusFile::untracked) {
                    tracked.push(path);
                } else if self.path().join(&path).join(".git").exists() {
                    return Err(Error::rejected(format!(
                        "{path} is another Git repository; delete it yourself if you no longer need it"
                    )));
                } else {
                    untracked.push(path);
                }
            }
            if !tracked.is_empty() {
                self.run_with_paths(&["restore", "--worktree"], &tracked)?;
            }
            for path in untracked {
                let absolute = self.path().join(path);
                match absolute.symlink_metadata() {
                    Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(absolute)?,
                    Ok(_) => std::fs::remove_file(absolute)?,
                    Err(_) => {}
                }
            }
            self.working_tree()
        })
    }

    pub fn working_diff(&self, path: &str, side: Side) -> Result<WorkingFileDiff> {
        self.exclusive(|| {
            let path = self.relative_path(path, Symlinks::AllowLast)?;
            let mut options = vec!["--binary", "--no-textconv", "--unified=3"];
            if side == Side::Staged {
                options.push("--cached");
            }
            let mut patch = self.git.run(&self.diff_args(&options, &[&path]))?;
            if side == Side::Unstaged && patch.is_empty() {
                let status = self.status()?;
                match status.files.iter().find(|file| file.path == path) {
                    Some(file) if file.untracked() => patch = self.untracked_diff(&path)?,
                    Some(_) => return Ok(WorkingFileDiff::MatchesIndex),
                    None => {}
                }
            }
            Ok(WorkingFileDiff::Patch(parse_file_patch(
                &path,
                side == Side::Staged,
                &patch,
            )))
        })
    }

    /// The whole file as an addition.
    fn untracked_diff(&self, path: &str) -> Result<String> {
        let args = self.diff_args(
            &["--no-index", "--binary", "--unified=3"],
            &["/dev/null", path],
        );
        let output = self.git.output(&args, &[])?;
        match output.code {
            // With `--no-index`, 1 means that the files differ.
            Some(0 | 1) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
            code => Err(Error::Git {
                code,
                message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            }),
        }
    }

    /// All staged or unstaged changes as text, cut at `max_bytes`.
    pub fn changes_diff(&self, side: Side, max_bytes: usize) -> Result<super::exec::BoundedText> {
        self.exclusive(|| {
            let options: &[&str] = if side == Side::Staged {
                &["--cached"]
            } else {
                &[]
            };
            self.git
                .run_bounded(&self.diff_args(options, &[]), max_bytes)
        })
    }

    pub fn stage_hunks(&self, snapshot: &str, path: &str, hunks: &[String]) -> Result<WorkingTree> {
        self.apply_hunks(snapshot, path, hunks, Side::Unstaged)
    }

    pub fn unstage_hunks(
        &self,
        snapshot: &str,
        path: &str,
        hunks: &[String],
    ) -> Result<WorkingTree> {
        self.apply_hunks(snapshot, path, hunks, Side::Staged)
    }

    fn apply_hunks(
        &self,
        snapshot: &str,
        path: &str,
        ids: &[String],
        side: Side,
    ) -> Result<WorkingTree> {
        self.exclusive(|| {
            self.assert_snapshot(snapshot)?;
            if ids.is_empty() || ids.len() > MAX_HUNKS {
                return Err(Error::rejected("Select between 1 and 200 diff hunks"));
            }
            let WorkingFileDiff::Patch(diff) = self.working_diff(path, side)? else {
                return Err(Error::rejected(STALE));
            };
            if diff.binary {
                return Err(Error::rejected(
                    "Binary files can only be staged as a whole",
                ));
            }
            let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
            // File order, whatever the order of the selection was.
            let selected: Vec<&Hunk> = diff
                .hunks
                .iter()
                .filter(|hunk| wanted.contains(hunk.id.as_str()))
                .collect();
            if selected.len() != wanted.len() {
                return Err(Error::rejected(STALE));
            }
            let mut patch = diff.prelude.clone();
            patch.extend(selected.iter().map(|hunk| hunk.raw.as_str()));
            let mut args = vec!["apply", "--cached", "--recount", "--whitespace=nowarn"];
            if side == Side::Staged {
                args.push("--reverse");
            }
            args.push("-");
            self.git.run_with_input(&args, &patch)?;
            self.working_tree()
        })
    }

    fn assert_snapshot(&self, snapshot: &str) -> Result<()> {
        if self.working_tree()?.snapshot == snapshot {
            return Ok(());
        }
        Err(Error::rejected(STALE))
    }

    /// Checks the snapshot and every path, and drops repeated paths.
    fn selection(&self, snapshot: &str, paths: &[String]) -> Result<Vec<String>> {
        if paths.is_empty() {
            return Err(Error::rejected("Select at least one repository path"));
        }
        self.assert_snapshot(snapshot)?;
        let mut seen = HashSet::new();
        let mut selected = Vec::with_capacity(paths.len());
        for path in paths {
            let path = self.relative_path(path, Symlinks::AllowLast)?;
            if seen.insert(path.clone()) {
                selected.push(path);
            }
        }
        Ok(selected)
    }
}
