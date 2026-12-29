//! The list of opened repositories, kept in `repos.json`.

use gittree_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::storage::write_atomically;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryEntry {
    pub path: PathBuf,
    pub name: String,
    pub added_at: String,
}

/// Same format as GitTree 1.x, so both versions read the same file.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Contents {
    repos: Vec<RepositoryEntry>,
    active_repo_index: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredContents {
    repos: Vec<serde_json::Value>,
    #[serde(default)]
    active_repo_index: serde_json::Value,
}

#[derive(Debug)]
pub struct Registry {
    file: PathBuf,
    contents: Contents,
}

impl Registry {
    /// A file that cannot be understood is set aside, never overwritten.
    pub fn load(file: impl Into<PathBuf>) -> Self {
        let file = file.into();
        let contents = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice::<StoredContents>(&bytes)
                .map(Contents::from)
                .unwrap_or_else(|error| {
                    log::warn!("The repository list is damaged: {error}");
                    if let Err(error) = std::fs::rename(&file, file.with_extension("json.damaged"))
                    {
                        log::error!("Could not keep the damaged repository list: {error}");
                    }
                    Contents::from_entries(Vec::new(), None)
                }),
            Err(_) => Contents::from_entries(Vec::new(), None),
        };
        Self { file, contents }
    }

    pub fn entries(&self) -> &[RepositoryEntry] {
        &self.contents.repos
    }

    pub fn active_index(&self) -> Option<usize> {
        usize::try_from(self.contents.active_repo_index)
            .ok()
            .filter(|index| *index < self.contents.repos.len())
    }

    pub fn active(&self) -> Option<&RepositoryEntry> {
        self.contents.repos.get(self.active_index()?)
    }

    pub fn position(&self, path: &Path) -> Option<usize> {
        let key = path_key(path);
        self.contents
            .repos
            .iter()
            .position(|entry| path_key(&entry.path) == key)
    }

    /// Adds the missing paths and activates the first one that is new, or the
    /// first one given when all of them were already there.
    pub fn add(&mut self, paths: &[PathBuf]) -> Result<()> {
        if let Some(path) = paths.iter().find(|path| !path.is_absolute()) {
            return Err(Error::rejected(format!(
                "Invalid repository path: {}",
                path.display()
            )));
        }
        let mut activate = None;
        for path in paths {
            if self.position(path).is_none() {
                self.contents
                    .repos
                    .push(RepositoryEntry::new(path.clone(), now()));
                activate.get_or_insert(self.contents.repos.len() - 1);
            }
        }
        if let Some(index) = activate.or_else(|| self.position(paths.first()?)) {
            self.contents.active_repo_index = index as i64;
        }
        self.save()
    }

    pub fn activate(&mut self, path: &Path) -> Result<()> {
        let index = self
            .position(path)
            .ok_or_else(|| Error::rejected("Repository is not opened in this workspace"))?;
        self.contents.active_repo_index = index as i64;
        self.save()
    }

    /// Puts the repositories in this order; the active one stays the same.
    pub fn arrange(&mut self, order: &[PathBuf]) -> Result<()> {
        let active = self.active().map(|entry| entry.path.clone());
        let order: Vec<_> = order.iter().map(|path| path_key(path)).collect();
        self.contents.repos.sort_by_cached_key(|entry| {
            let key = path_key(&entry.path);
            let place = order.iter().position(|path| *path == key);
            place.unwrap_or(order.len())
        });
        if let Some(index) = active.and_then(|path| self.position(&path)) {
            self.contents.active_repo_index = index as i64;
        }
        self.save()
    }

    /// Forgets a repository; its files are not touched.
    pub fn remove(&mut self, path: &Path) -> Result<()> {
        let Some(index) = self.position(path) else {
            return Ok(());
        };
        self.contents.repos.remove(index);
        let index = index as i64;
        let last = self.contents.repos.len() as i64 - 1;
        let active = &mut self.contents.active_repo_index;
        if index < *active {
            *active -= 1;
        }
        *active = (*active).min(last);
        self.save()
    }

    fn save(&self) -> Result<()> {
        let json = serde_json::to_vec_pretty(&self.contents)
            .map_err(|error| Error::Io(format!("Could not save the repository list: {error}")))?;
        write_atomically(&self.file, &json)
    }
}

impl RepositoryEntry {
    fn new(path: PathBuf, added_at: String) -> Self {
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        Self {
            path,
            name,
            added_at,
        }
    }
}

impl Contents {
    fn from_entries(repos: Vec<RepositoryEntry>, active: Option<i64>) -> Self {
        let count = repos.len() as i64;
        let active = active.filter(|index| (0..count).contains(index));
        Self {
            active_repo_index: active.unwrap_or(if count > 0 { 0 } else { -1 }),
            repos,
        }
    }
}

impl From<StoredContents> for Contents {
    fn from(stored: StoredContents) -> Self {
        let mut repos: Vec<RepositoryEntry> = Vec::new();
        for value in stored.repos {
            let Some(path) = value["path"].as_str().map(PathBuf::from) else {
                continue;
            };
            let known = repos
                .iter()
                .any(|entry| path_key(&entry.path) == path_key(&path));
            if path.is_absolute() && !known {
                let added_at = value["addedAt"].as_str().map_or_else(now, str::to_owned);
                repos.push(RepositoryEntry::new(path, added_at));
            }
        }
        Self::from_entries(repos, stored.active_repo_index.as_i64())
    }
}

fn now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%S.%3fZ")
        .to_string()
}

/// Windows paths differ only by case for the same folder.
pub(crate) fn path_key(path: &Path) -> PathBuf {
    if cfg!(windows) {
        path.to_string_lossy().to_lowercase().into()
    } else {
        path.components().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        std::env::temp_dir().join(name)
    }

    fn registry() -> (tempfile::TempDir, Registry) {
        let directory = tempfile::tempdir().unwrap();
        let registry = Registry::load(directory.path().join("data/repos.json"));
        (directory, registry)
    }

    #[test]
    fn repositories_survive_a_restart() {
        let (directory, mut registry) = registry();
        assert_eq!(registry.active(), None);
        registry.add(&[root("a"), root("b")]).unwrap();
        registry.activate(&root("b")).unwrap();
        let loaded = Registry::load(directory.path().join("data/repos.json"));
        assert_eq!(loaded.entries(), registry.entries());
        assert_eq!(loaded.active().unwrap().name, "b");
    }

    #[test]
    fn adding_again_only_activates() {
        let (_directory, mut registry) = registry();
        registry.add(&[root("a")]).unwrap();
        registry.add(&[root("b")]).unwrap();
        registry.add(&[root("a")]).unwrap();
        assert_eq!(
            (registry.entries().len(), registry.active_index()),
            (2, Some(0))
        );
        assert!(registry.add(&[PathBuf::from("relative")]).is_err());
    }

    #[test]
    fn removing_and_reordering_keep_the_active_repository() {
        let (_directory, mut registry) = registry();
        registry.add(&[root("a"), root("b"), root("c")]).unwrap();
        registry.activate(&root("b")).unwrap();
        registry.remove(&root("a")).unwrap();
        assert_eq!(registry.active().unwrap().name, "b");
        registry.arrange(&[root("c")]).unwrap();
        assert_eq!(
            (
                registry.active().unwrap().name.as_str(),
                registry.active_index()
            ),
            ("b", Some(1))
        );
        registry.remove(&root("b")).unwrap();
        assert_eq!(registry.active().unwrap().name, "c");
        registry.remove(&root("c")).unwrap();
        assert_eq!(registry.active(), None);
    }

    #[test]
    fn reads_the_file_of_the_electron_version() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("repos.json");
        let (a, b) = (root("a"), root("b"));
        let json = serde_json::json!({
            "repos": [
                { "path": a, "name": "renamed by hand", "addedAt": "2026-01-02T03:04:05.678Z" },
                { "path": a }, { "path": "relative" }, { "name": "no path" }, 7,
                { "path": b },
            ],
            "activeRepoIndex": 1,
        });
        std::fs::write(&file, json.to_string()).unwrap();
        let registry = Registry::load(&file);
        assert_eq!(registry.entries().len(), 2);
        assert_eq!(registry.entries()[0].added_at, "2026-01-02T03:04:05.678Z");
        assert_eq!(registry.active().unwrap().name, "b");
    }

    #[test]
    fn a_damaged_file_is_kept_aside() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("repos.json");
        std::fs::write(&file, "{ broken").unwrap();
        assert!(Registry::load(&file).entries().is_empty());
        let kept = std::fs::read_to_string(directory.path().join("repos.json.damaged")).unwrap();
        assert_eq!(kept, "{ broken");
    }
}
