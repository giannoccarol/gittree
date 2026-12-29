//! Choices of the user that are not part of a repository.

use gittree_services::ai::Language;
use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::i18n;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceMode {
    #[default]
    History,
    Changes,
    PullRequests,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LanguageCode {
    #[serde(rename = "en")]
    English,
    #[serde(rename = "it")]
    Italian,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RefFilter {
    #[default]
    All,
    Branches,
    Tags,
    Head,
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HistorySort {
    #[default]
    Topology,
    Newest,
    Oldest,
    Author,
    Subject,
    Hash,
}

/// What the history of a repository shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryFilters {
    pub query: String,
    /// Email of the author, or empty.
    pub author: String,
    pub refs: RefFilter,
    pub sort: HistorySort,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorState {
    Closed,
    Open,
    /// It fills the window.
    Maximized,
}

/// An author the user can assign to repositories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitProfile {
    pub label: String,
    pub name: String,
    pub email: String,
    /// Found in the configuration of Git.
    #[serde(default)]
    pub detected: bool,
}

/// Keeps the author that Git already uses in the list: after another one is
/// applied there would be no way back. True when the list changed.
pub fn keep_author(profiles: &mut Vec<GitProfile>, name: &str, email: &str, local: bool) -> bool {
    let label = match local {
        true => "Repository Git config",
        false => "Global Git config",
    };
    let author = GitProfile {
        label: label.to_owned(),
        name: name.to_owned(),
        email: email.to_owned(),
        detected: true,
    };
    let applied = |it: &GitProfile| !it.detected && it.name == name && it.email == email;
    if profiles.iter().any(applied) {
        return false;
    }
    let known = profiles
        .iter_mut()
        .find(|it| it.detected && it.email.eq_ignore_ascii_case(email));
    match known {
        Some(known) if *known == author => false,
        Some(known) => {
            *known = author;
            true
        }
        None => {
            profiles.push(author);
            true
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepositoryPreferences {
    pub mode: WorkspaceMode,
    pub pinned: bool,
    /// Minutes between automatic fetches.
    pub auto_fetch: Option<u32>,
    /// The last chosen interval, also while the fetch is off.
    pub auto_fetch_interval: Option<u32>,
    pub auto_fetch_remote: Option<String>,
    /// When the next automatic fetch is due, in seconds since 1970.
    pub next_fetch: Option<i64>,
    pub commit_draft: Option<(String, String)>,
    pub commit_choices: CommitChoices,
    pub history: HistoryFilters,
}

impl RepositoryPreferences {
    /// A fetch that GitTree missed while it was closed is due at once.
    pub fn fetch_is_due(&self, now: i64) -> bool {
        self.auto_fetch.is_some() && self.next_fetch.is_none_or(|next| next <= now)
    }

    /// Starts to count the interval again.
    pub fn plan_fetch(&mut self) {
        let now = jiff::Timestamp::now().as_second();
        self.next_fetch = self
            .auto_fetch
            .map(|minutes| now + i64::from(minutes.max(1)) * 60);
    }
}

/// What the commit composer holds besides the message.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommitChoices {
    pub amend: bool,
    pub signoff: bool,
    /// None follows the Git configuration.
    pub sign: Option<bool>,
    pub other_author: bool,
    pub author_name: String,
    pub author_email: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnWidths {
    pub graph: f32,
    pub message: f32,
    pub author: f32,
    pub date: f32,
    pub hash: f32,
}

impl Default for ColumnWidths {
    fn default() -> Self {
        Self {
            graph: 84.,
            message: 420.,
            author: 160.,
            date: 136.,
            hash: 90.,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Toolbar {
    pub gitflow: bool,
    pub terminal: bool,
    pub explorer: bool,
}

impl Default for Toolbar {
    fn default() -> Self {
        Self {
            gitflow: true,
            terminal: true,
            explorer: true,
        }
    }
}

/// First steps shown on the welcome screen.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Onboarding {
    pub opened: bool,
    pub branch: bool,
    pub commit: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub onboarding: Onboarding,
    pub appearance: Appearance,
    pub light_tone: String,
    pub dark_tone: String,
    /// None follows the system.
    pub language: Option<LanguageCode>,
    pub window: Option<[f32; 4]>,
    pub maximized: bool,
    pub sidebar_open: bool,
    pub sidebar_width: f32,
    pub inspector_open: bool,
    /// The inspector fills the window.
    pub inspector_maximized: bool,
    /// The list of changed files in the inspector is open.
    pub inspector_files: bool,
    pub inspector_width: f32,
    /// Of the agent session under the main view.
    pub drawer_height: f32,
    pub collapsed: BTreeSet<String>,
    pub columns: ColumnWidths,
    pub split_diff: bool,
    /// The two versions of a conflict one above the other.
    pub vertical_merge: bool,
    pub pull_request_provider: Option<String>,
    pub word_diff: bool,
    pub toolbar: Toolbar,
    pub profiles: Vec<GitProfile>,
    pub repositories: BTreeMap<PathBuf, RepositoryPreferences>,
    #[serde(skip)]
    file: Option<PathBuf>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            onboarding: Onboarding::default(),
            appearance: Appearance::Light,
            light_tone: "frost".to_owned(),
            dark_tone: "onyx".to_owned(),
            language: None,
            window: None,
            maximized: false,
            sidebar_open: true,
            sidebar_width: 250.,
            inspector_open: true,
            inspector_maximized: false,
            inspector_files: true,
            inspector_width: 340.,
            drawer_height: 280.,
            collapsed: BTreeSet::from(["stashes".to_owned()]),
            columns: ColumnWidths::default(),
            split_diff: false,
            vertical_merge: false,
            pull_request_provider: None,
            word_diff: true,
            toolbar: Toolbar::default(),
            profiles: Vec::new(),
            repositories: BTreeMap::new(),
            file: None,
        }
    }
}

impl Global for Preferences {}

impl Preferences {
    pub fn load(file: impl Into<PathBuf>) -> Self {
        let file = file.into();
        let stored = std::fs::read(&file).ok();
        let stored = stored.and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self {
            file: Some(file),
            ..stored.unwrap_or_default()
        }
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Changes and saves the preferences.
    pub fn update<T>(cx: &mut App, change: impl FnOnce(&mut Self) -> T) -> T {
        let preferences = cx.global_mut::<Self>();
        let result = change(preferences);
        preferences.save();
        result
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let saved = serde_json::to_vec_pretty(self)
            .map_err(|error| gittree_core::Error::Io(error.to_string()))
            .and_then(|json| gittree_services::storage::write_atomically(file, &json));
        if let Err(error) = saved {
            log::warn!("Could not save the preferences: {error}");
        }
    }

    pub fn repository(&self, path: &Path) -> RepositoryPreferences {
        self.repositories.get(path).cloned().unwrap_or_default()
    }

    pub fn is_pinned(&self, path: &Path) -> bool {
        self.repositories.get(path).is_some_and(|it| it.pinned)
    }

    pub fn update_repository(
        path: &Path,
        cx: &mut App,
        change: impl FnOnce(&mut RepositoryPreferences),
    ) {
        Self::update(cx, |this| {
            change(this.repositories.entry(path.to_path_buf()).or_default())
        });
    }

    pub fn inspector(&self) -> InspectorState {
        match (self.inspector_open, self.inspector_maximized) {
            (false, _) => InspectorState::Closed,
            (true, false) => InspectorState::Open,
            (true, true) => InspectorState::Maximized,
        }
    }

    pub fn tone(&self, appearance: Appearance) -> &str {
        match appearance {
            Appearance::Light => &self.light_tone,
            Appearance::Dark => &self.dark_tone,
        }
    }

    pub fn language(&self) -> Language {
        match self.language {
            Some(LanguageCode::English) => Language::English,
            Some(LanguageCode::Italian) => Language::Italian,
            None => i18n::system_language(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_author_of_git_stays_in_the_list() {
        let mut profiles = Vec::new();
        assert!(keep_author(&mut profiles, "Ada", "ada@example.com", false));
        assert!(!keep_author(&mut profiles, "Ada", "ada@example.com", false));
        // Written in the repository, with another name.
        assert!(keep_author(
            &mut profiles,
            "Ada L.",
            "ADA@example.com",
            true
        ));
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].name, "Ada L.");
        assert_eq!(profiles[0].label, "Repository Git config");
        // A profile of the user is not repeated once it is applied.
        profiles.push(GitProfile {
            label: "Work".into(),
            name: "Bob".into(),
            email: "bob@example.com".into(),
            detected: false,
        });
        assert!(!keep_author(&mut profiles, "Bob", "bob@example.com", true));
        assert_eq!(profiles.len(), 2);
    }

    #[test]
    fn a_missed_fetch_is_due_at_once() {
        let mut repository = RepositoryPreferences::default();
        assert!(!repository.fetch_is_due(i64::MAX));
        repository.auto_fetch = Some(60);
        assert!(repository.fetch_is_due(0));
        let before = jiff::Timestamp::now().as_second();
        repository.plan_fetch();
        assert!(!repository.fetch_is_due(before + 59 * 60));
        assert!(repository.fetch_is_due(before + 61 * 60));
        repository.auto_fetch = None;
        repository.plan_fetch();
        assert_eq!(repository.next_fetch, None);
    }

    #[test]
    fn missing_and_damaged_files_give_the_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("preferences.json");
        assert_eq!(Preferences::load(&file).light_tone, "frost");
        std::fs::write(&file, "{").unwrap();
        assert!(Preferences::load(&file).sidebar_open);
        std::fs::write(&file, r#"{"sidebar_open":false,"future":1}"#).unwrap();
        let mut preferences = Preferences::load(&file);
        assert!(!preferences.sidebar_open && preferences.inspector_open);
        preferences
            .repositories
            .entry("/a".into())
            .or_default()
            .pinned = true;
        preferences.save();
        assert_eq!(Preferences::load(&file), preferences);
    }
}
