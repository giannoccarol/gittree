//! Opened repositories and the one `Repository` value each of them has.

use gittree_core::git::queue::RepositoryQueue;
use gittree_core::git::{Repository, clone_repository, is_repository_root};
use gittree_core::{Error, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::registry::{Registry, RepositoryEntry, path_key};

#[derive(Debug)]
pub struct Workspace {
    registry: Mutex<Registry>,
    opened: Mutex<Opened>,
}

#[derive(Debug, Default)]
struct Opened {
    repositories: HashMap<PathBuf, Arc<Repository>>,
    /// By common Git directory: linked worktrees share one queue (ADR-0001).
    queues: HashMap<PathBuf, Arc<RepositoryQueue>>,
}

/// Outcome of adding several folders at once.
#[derive(Debug, Default)]
pub struct Added {
    pub repositories: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, Error)>,
}

impl Workspace {
    pub fn new(registry: Registry) -> Self {
        Self {
            registry: Mutex::new(registry),
            opened: Mutex::default(),
        }
    }

    pub fn entries(&self) -> Vec<RepositoryEntry> {
        self.registry().entries().to_vec()
    }

    pub fn active(&self) -> Option<RepositoryEntry> {
        self.registry().active().cloned()
    }

    pub fn activate(&self, path: &Path) -> Result<()> {
        self.registry().activate(path)
    }

    pub fn reorder(&self, from: usize, to: usize) -> Result<()> {
        self.registry().reorder(from, to)
    }

    /// Adds the folders that are repositories and reports the others.
    pub fn add(&self, paths: &[PathBuf]) -> Result<Added> {
        let mut added = Added::default();
        for path in paths {
            match self.admit(path) {
                Ok(path) => added.repositories.push(path),
                Err(error) => added.failed.push((path.clone(), error)),
            }
        }
        if !added.repositories.is_empty() {
            self.registry().add(&added.repositories)?;
        }
        Ok(added)
    }

    /// Clones into a new folder of `parent` and opens the result.
    pub fn clone_repository(&self, url: &str, parent: &Path) -> Result<PathBuf> {
        let path = self.admit(&clone_repository(url, parent)?)?;
        self.registry().add(std::slice::from_ref(&path))?;
        Ok(path)
    }

    /// Forgets a repository; its files are not touched.
    pub fn remove(&self, path: &Path) -> Result<()> {
        self.registry().remove(path)?;
        self.opened().repositories.remove(&path_key(path));
        Ok(())
    }

    /// Only repositories the user opened are reachable.
    pub fn repository(&self, path: &Path) -> Result<Arc<Repository>> {
        if self.registry().position(path).is_none() {
            return Err(Error::rejected(
                "Repository is not opened in this workspace",
            ));
        }
        let key = path_key(path);
        let mut opened = self.opened();
        if let Some(repository) = opened.repositories.get(&key) {
            return Ok(repository.clone());
        }
        let queue = opened
            .queues
            .entry(path_key(&common_directory(path)?))
            .or_default()
            .clone();
        let repository = Arc::new(Repository::with_queue(path, queue));
        opened.repositories.insert(key, repository.clone());
        Ok(repository)
    }

    /// The path under which a folder is registered, links resolved.
    fn admit(&self, path: &Path) -> Result<PathBuf> {
        if self.registry().position(path).is_some() {
            return Ok(path.to_path_buf());
        }
        let resolved =
            dunce::canonicalize(path).map_err(|_| Error::rejected("The folder does not exist"))?;
        if !is_repository_root(&resolved) {
            return Err(Error::rejected("Not a valid Git repository"));
        }
        Ok(resolved)
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn opened(&self) -> MutexGuard<'_, Opened> {
        self.opened.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The Git directory that a repository and its linked worktrees share.
fn common_directory(path: &Path) -> Result<PathBuf> {
    let unreadable =
        |_| Error::rejected(format!("The repository cannot be read: {}", path.display()));
    let dot_git = path.join(".git");
    let mut git_directory = dot_git.clone();
    if dot_git.metadata().map_err(unreadable)?.is_file() {
        let content = std::fs::read_to_string(&dot_git).map_err(unreadable)?;
        let target = content
            .lines()
            .find_map(|line| line.strip_prefix("gitdir:"))
            .ok_or_else(|| Error::rejected("Invalid Git worktree metadata"))?;
        git_directory = path.join(target.trim());
    }
    if let Ok(relative) = std::fs::read_to_string(git_directory.join("commondir")) {
        git_directory = git_directory.join(relative.trim());
    }
    dunce::canonicalize(git_directory).map_err(unreadable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gittree_core::git::exec::GitRunner;

    fn workspace() -> (tempfile::TempDir, PathBuf, Workspace) {
        let directory = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(directory.path()).unwrap();
        let workspace = Workspace::new(Registry::load(root.join("repos.json")));
        (directory, root, workspace)
    }

    fn create(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
        let git = GitRunner::new(path);
        git.run(&["init", "-q", "-b", "main"]).unwrap();
        let identity = ["-c", "user.name=T", "-c", "user.email=t@example.test"];
        let commit = [
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ];
        git.run(&[&identity[..], &commit].concat()).unwrap();
    }

    #[test]
    fn only_working_trees_are_added() {
        let (_directory, root, workspace) = workspace();
        create(&root.join("one"));
        std::fs::create_dir_all(root.join("one/inner")).unwrap();
        let paths = ["one", "one/inner", "missing"].map(|name| root.join(name));
        let added = workspace.add(&paths).unwrap();
        assert_eq!(added.repositories, [root.join("one")]);
        assert_eq!(added.failed.len(), 2);
        assert_eq!(workspace.active().unwrap().name, "one");
    }

    #[test]
    fn an_unknown_repository_is_out_of_reach() {
        let (_directory, root, workspace) = workspace();
        create(&root.join("one"));
        assert!(workspace.repository(&root.join("one")).is_err());
        workspace.add(&[root.join("one")]).unwrap();
        let first = workspace.repository(&root.join("one")).unwrap();
        assert!(Arc::ptr_eq(
            &first,
            &workspace.repository(&root.join("one")).unwrap()
        ));
        workspace.remove(&root.join("one")).unwrap();
        assert!(workspace.repository(&root.join("one")).is_err());
        assert!(root.join("one").exists());
    }

    #[test]
    fn linked_worktrees_share_the_queue() {
        let (_directory, root, _workspace) = workspace();
        create(&root.join("one"));
        create(&root.join("other"));
        let git = GitRunner::new(root.join("one"));
        git.run(&["worktree", "add", "-q", "-b", "linked", "../linked"])
            .unwrap();
        let common = |name: &str| common_directory(&root.join(name)).unwrap();
        assert_eq!(common("one"), common("linked"));
        assert_ne!(common("one"), common("other"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_opens_the_real_folder() {
        let (_directory, root, workspace) = workspace();
        create(&root.join("one"));
        std::os::unix::fs::symlink(root.join("one"), root.join("link")).unwrap();
        workspace
            .add(&[root.join("link"), root.join("one")])
            .unwrap();
        assert_eq!(workspace.entries().len(), 1);
        assert_eq!(workspace.entries()[0].path, root.join("one"));
    }
}
