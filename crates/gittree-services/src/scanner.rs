//! Finds the repositories below a folder.

use gittree_core::{Error, Result};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_DIRECTORIES: usize = 250_000;
const MAX_REPOSITORIES: usize = 10_000;

/// Dependencies and build results: large, and never the user's repositories.
const IGNORED: [&str; 19] = [
    ".git",
    ".hg",
    ".svn",
    ".cache",
    ".next",
    ".nuxt",
    ".parcel-cache",
    ".pnpm-store",
    ".turbo",
    ".yarn",
    "bower_components",
    "build",
    "coverage",
    "dist",
    "node_modules",
    "obj",
    "out",
    "target",
    "vendor",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanProgress<'a> {
    pub scanned_directories: usize,
    /// Set when this step found a repository.
    pub found: Option<&'a Path>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScanResult {
    pub repositories: Vec<PathBuf>,
    pub scanned_directories: usize,
    /// Ignored and unreadable folders.
    pub skipped: usize,
    pub canceled: bool,
    pub limit_reached: bool,
}

/// Goes through the folders level by level. It does not enter repositories or
/// follow links.
pub fn scan_repositories(
    root: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(ScanProgress<'_>),
) -> Result<ScanResult> {
    let root = dunce::canonicalize(root)
        .ok()
        .filter(|root| root.is_dir())
        .ok_or_else(|| Error::rejected("The folder to scan does not exist"))?;
    let mut result = ScanResult::default();
    let mut known = HashSet::new();
    let mut queue = VecDeque::from([root]);
    while let Some(directory) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            result.canceled = true;
            break;
        }
        if result.scanned_directories >= MAX_DIRECTORIES
            || result.repositories.len() >= MAX_REPOSITORIES
        {
            result.limit_reached = true;
            break;
        }
        result.scanned_directories += 1;
        let scanned_directories = result.scanned_directories;
        if has_git_marker(&directory) {
            if known.insert(directory.clone()) {
                on_progress(ScanProgress {
                    scanned_directories,
                    found: Some(&directory),
                });
                result.repositories.push(directory);
            }
            continue;
        }
        match std::fs::read_dir(&directory) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    // Does not follow links, so a link is never a directory here.
                    if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    if IGNORED.contains(&name.as_str()) {
                        result.skipped += 1;
                    } else {
                        queue.push_back(entry.path());
                    }
                }
            }
            Err(_) => result.skipped += 1,
        }
        on_progress(ScanProgress {
            scanned_directories,
            found: None,
        });
    }
    Ok(result)
}

/// A `.git` folder, or the file a linked worktree or submodule has instead.
fn has_git_marker(directory: &Path) -> bool {
    let marker = directory.join(".git");
    match marker.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => true,
        Ok(metadata) if metadata.is_file() => std::fs::read_to_string(marker)
            .is_ok_and(|content| content.trim_start().starts_with("gitdir:")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(root: &Path) -> ScanResult {
        scan_repositories(root, &AtomicBool::new(false), |_| {}).unwrap()
    }

    #[test]
    fn finds_repositories_and_linked_worktrees_only() {
        let directory = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(directory.path()).unwrap();
        for path in [
            "a/.git",
            "a/inside/.git",
            "deep/er/b/.git",
            "node_modules/c/.git",
            "plain",
        ] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        std::fs::create_dir(root.join("linked")).unwrap();
        std::fs::write(root.join("linked/.git"), "gitdir: ../a/.git/worktrees/x\n").unwrap();
        std::fs::write(root.join("plain/.git"), "something else").unwrap();
        let mut result = scan(&root);
        result.repositories.sort();
        let expected = ["a", "deep/er/b", "linked"].map(|path| root.join(path));
        assert_eq!(result.repositories, expected);
        assert_eq!(result.skipped, 1);
        assert!(!result.canceled && !result.limit_reached);
    }

    #[test]
    fn stops_when_it_is_canceled() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c"] {
            std::fs::create_dir(directory.path().join(name)).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let result = scan_repositories(directory.path(), &cancel, |_| {
            cancel.store(true, Ordering::Relaxed);
        });
        let result = result.unwrap();
        assert_eq!((result.scanned_directories, result.canceled), (1, true));
        assert!(scan_repositories(&directory.path().join("none"), &cancel, |_| {}).is_err());
    }
}
