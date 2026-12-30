use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::DIFF_FORMAT;
use super::exec::GitRunner;
use super::graph::GraphIndex;
use super::queue::RepositoryQueue;
use super::status::{STATUS_ARGS, Status, parse_status};
use crate::error::{Error, Result};
use crate::validate::{self, Symlinks};

/// One working tree. Every public operation takes its turn in the queue it
/// shares with the linked worktrees of the same repository (ADR-0001).
///
/// Calls block until Git answers: run them on a worker thread.
#[derive(Debug)]
pub struct Repository {
    pub(super) git: GitRunner,
    queue: Arc<RepositoryQueue>,
    pub(super) graph: Mutex<GraphIndex>,
    git_paths: Mutex<GitPaths>,
}

/// Answers of `rev-parse --git-path`, valid while `.git` keeps its location.
#[derive(Debug, Default)]
struct GitPaths {
    location: Option<String>,
    known: HashMap<String, PathBuf>,
}

/// Where the checked-out branch is. `branch` is `HEAD` when it is detached.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Position {
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
}

impl Repository {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::with_queue(path, Arc::default())
    }

    pub fn with_queue(path: impl Into<PathBuf>, queue: Arc<RepositoryQueue>) -> Self {
        Self {
            git: GitRunner::new(path),
            queue,
            graph: Mutex::default(),
            git_paths: Mutex::default(),
        }
    }

    pub fn path(&self) -> &Path {
        self.git.root()
    }

    /// Runs several operations without letting another one in between.
    pub fn exclusive<T>(&self, operation: impl FnOnce() -> T) -> T {
        self.queue.run_exclusive(operation)
    }

    pub(super) fn queue(&self) -> Arc<RepositoryQueue> {
        self.queue.clone()
    }

    pub fn status(&self) -> Result<Status> {
        self.exclusive(|| Ok(parse_status(&self.git.run(&STATUS_ARGS)?)))
    }

    /// The checked-out branch and how far it is from its upstream, without a
    /// look at the files.
    pub fn position(&self) -> Result<Position> {
        self.exclusive(|| {
            let Some(branch) = self.current_branch() else {
                return Ok(Position {
                    branch: "HEAD".to_owned(),
                    ..Position::default()
                });
            };
            let name = format!("refs/heads/{branch}");
            let format = "--format=%(upstream:track,nobracket)";
            let track = self.git.run(&["for-each-ref", format, &name])?;
            let count = |side: &str| {
                let part = track
                    .trim()
                    .split(", ")
                    .find_map(|it| it.strip_prefix(side));
                part.and_then(|it| it.trim().parse().ok()).unwrap_or(0)
            };
            Ok(Position {
                ahead: count("ahead"),
                behind: count("behind"),
                branch,
            })
        })
    }

    pub(super) fn relative_path(&self, path: &str, symlinks: Symlinks) -> Result<String> {
        validate::repository_path(self.path(), path, symlinks)
    }

    /// `git diff` in a fixed format. `--literal-pathspecs` keeps a file named
    /// like a pattern from matching other files.
    pub(super) fn diff_args<'a>(&self, options: &[&'a str], paths: &[&'a str]) -> Vec<&'a str> {
        let mut args = vec!["--literal-pathspecs", "-c", "core.quotePath=false", "diff"];
        args.extend(DIFF_FORMAT);
        args.extend(options);
        args.push("--");
        args.extend(paths);
        args
    }

    /// Sends paths through stdin, so a large selection never exceeds the
    /// command-line limit of the system.
    pub(super) fn run_with_paths(&self, args: &[&str], paths: &[String]) -> Result<()> {
        let mut full = vec!["--literal-pathspecs"];
        full.extend(args);
        full.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        let mut input = paths.join("\0");
        input.push('\0');
        self.git.run_with_input(&full, &input).map(drop)
    }

    pub(super) fn head_exists(&self) -> Result<bool> {
        self.git.test(&["rev-parse", "--verify", "--quiet", "HEAD"])
    }

    pub(super) fn head(&self) -> Result<String> {
        Ok(self
            .git
            .run(&["rev-parse", "--verify", "HEAD"])?
            .trim()
            .to_owned())
    }

    /// Checked-out branch, also when it has no commits. None when detached.
    pub(super) fn current_branch(&self) -> Option<String> {
        let name = self
            .git
            .run(&["symbolic-ref", "--quiet", "--short", "HEAD"])
            .ok()?;
        Some(name.trim().to_owned()).filter(|name| !name.is_empty())
    }

    pub(super) fn assert_commit(&self, revision: &str) -> Result<()> {
        validate::safe_ref(revision)?;
        let peeled = format!("{revision}^{{commit}}");
        self.git
            .run(&["rev-parse", "--verify", "--quiet", &peeled])
            .map(drop)
            .map_err(|_| Error::rejected(format!("Git ref not found: {revision}")))
    }

    pub(super) fn assert_branch_name(&self, name: &str) -> Result<()> {
        let invalid = || Error::rejected(format!("Invalid branch name: {name}"));
        validate::safe_ref(name).map_err(|_| invalid())?;
        // `--branch` also expands `@{-1}`, which is not a name.
        match self.git.run(&["check-ref-format", "--branch", name]) {
            Ok(expanded) if expanded.trim() == name => Ok(()),
            _ => Err(invalid()),
        }
    }

    pub(super) fn assert_local_branch(&self, name: &str) -> Result<()> {
        if validate::safe_ref(name).is_ok() && self.ref_exists(&format!("refs/heads/{name}"))? {
            return Ok(());
        }
        Err(Error::rejected(format!("Local branch not found: {name}")))
    }

    pub(super) fn assert_remote_branch(&self, name: &str) -> Result<()> {
        if validate::safe_ref(name).is_ok() && self.ref_exists(&format!("refs/remotes/{name}"))? {
            return Ok(());
        }
        Err(Error::rejected(format!("Remote branch not found: {name}")))
    }

    pub(super) fn assert_remote(&self, name: &str) -> Result<()> {
        if self
            .git
            .run(&["remote"])?
            .lines()
            .any(|remote| remote == name)
        {
            return Ok(());
        }
        Err(Error::rejected(format!("Remote not found: {name}")))
    }

    pub(super) fn ref_exists(&self, full_name: &str) -> Result<bool> {
        self.git
            .test(&["show-ref", "--verify", "--quiet", full_name])
    }

    /// Resolves `--git-path` names with one Git process and remembers them.
    pub(super) fn git_paths(&self, names: &[&str]) -> Result<Vec<PathBuf>> {
        let location = self.git_location();
        let mut cache = self
            .git_paths
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if location.is_none() || cache.location != location {
            *cache = GitPaths {
                location,
                known: HashMap::new(),
            };
        }
        let known: Option<Vec<_>> = names
            .iter()
            .map(|name| cache.known.get(*name).cloned())
            .collect();
        if let Some(paths) = known {
            return Ok(paths);
        }
        let mut args = vec!["rev-parse"];
        for name in names {
            args.extend(["--git-path", name]);
        }
        let raw = self.git.run(&args)?;
        let paths: Vec<PathBuf> = super::lines(&raw)
            .map(|line| self.path().join(line))
            .collect();
        if paths.len() != names.len() {
            return Err(Error::rejected(
                "Could not resolve the Git operation state paths",
            ));
        }
        if cache.location.is_some() {
            for (name, path) in names.iter().zip(&paths) {
                cache.known.insert((*name).to_owned(), path.clone());
            }
        }
        Ok(paths)
    }

    /// Where `.git` points. A linked worktree keeps it in a file that changes
    /// when the worktree is created again or repaired.
    fn git_location(&self) -> Option<String> {
        let dot_git = self.path().join(".git");
        let kind = dot_git.symlink_metadata().ok()?.file_type();
        if kind.is_dir() {
            Some("directory".to_owned())
        } else if kind.is_file() {
            std::fs::read_to_string(dot_git).ok()
        } else {
            None
        }
    }
}

/// True when `path` is the top directory of a working tree.
pub fn is_repository_root(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_dir() {
        return false;
    }
    GitRunner::new(path)
        .run(&["rev-parse", "--is-inside-work-tree", "--show-prefix"])
        .is_ok_and(|answer| {
            let mut answer = answer.lines();
            answer.next() == Some("true") && answer.next().unwrap_or("").is_empty()
        })
}
