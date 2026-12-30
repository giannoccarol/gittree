//! The open repository and what the views show of it.

use gittree_core::Result;
use gittree_core::git::{
    BranchKind, BranchList, OperationState, Position, Repository, StashEntry, Tag, WorkingTree,
    WorkingTreeWatch, Worktree, status::Status,
};
use gittree_services::hosting::PullRequest;
use gittree_services::registry::RepositoryEntry;
use gittree_services::updates::UpdateState;
use gittree_services::workspace::Added;
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, Global, SharedString, Task, Window};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::ahead::{Ahead, First};
use crate::format::split_remote;
use crate::i18n::t;
use crate::preferences::{Preferences, RepositoryPreferences, WorkspaceMode};
use crate::services::Services;
use crate::tr;
use crate::ui::{Tone, toast, toast_error};
use crate::views::pull_requests::Hosted;
use crate::work::Work;

/// Tabs next to each other; the others are in a menu.
pub const VISIBLE_TABS: usize = 4;
/// Time between two reads of what every tab has to push and to pull.
const SYNC_TIME: Duration = Duration::from_secs(60);
/// The window gets the focus right after it opens: nothing is new yet.
const JUST_OPENED: Duration = Duration::from_secs(3);
/// After a look at the changes, this many times as long goes by before the
/// next one: a repository that takes long to read must not be read all the
/// time.
const REST: u32 = 4;
const LONGEST_REST: Duration = Duration::from_secs(10);

/// What fills the window under the toolbar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    Workspace,
    Merge { source: String, target: String },
    Conflicts,
    CompareBranches { source: String, target: String },
    CompareMatrix(Vec<String>),
    CompareCommits(String, String),
    Reflog,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Nothing,
    Commit(String),
    WorkingFile { path: String, staged: bool },
    PullRequest(Box<Hosted>, Box<PullRequest>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteAction {
    Fetch,
    Pull,
    Push,
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// Another repository is open, or none.
    Opened,
    /// Another branch is checked out: its history starts at the top.
    Switched,
    /// Commits or references may have changed. The commit gets selected.
    History {
        select: Option<String>,
    },
    /// Go to a commit in the history.
    ShowCommit(String),
    /// Show something in the inspector.
    Inspect(Target),
    /// The agent sessions changed.
    Agents,
    /// The author of the commits changed.
    Identity,
    /// The accounts of the hosting providers changed.
    Accounts,
    PullRequestCreated(Hosted),
    /// An agent wrote to its terminal.
    AgentOutput(String),
}

pub struct Session {
    /// In the order of their tabs: the pinned ones come first.
    pub entries: Vec<RepositoryEntry>,
    pub repository: Option<Arc<Repository>>,
    pub branches: BranchList,
    pub status: Option<Status>,
    pub tags: Vec<Tag>,
    pub stashes: Vec<StashEntry>,
    pub operation: Option<OperationState>,
    pub worktree: Option<WorkingTree>,
    /// The main one comes first.
    pub worktrees: Vec<Worktree>,
    pub worktrees_read: bool,
    /// The sidebar shows the agents instead of the branches.
    pub show_agents: bool,
    /// Id of the agent session under the main view.
    pub drawer: Option<String>,
    /// Commits ahead and behind, for the tabs.
    pub sync: HashMap<PathBuf, Position>,
    /// When all of them were read.
    synced: Option<Instant>,
    pub loaded: bool,
    pub running: Option<(PathBuf, RemoteAction)>,
    /// How the last one ended, for a moment.
    pub ended: Option<(RemoteAction, bool)>,
    /// [`Session::refresh_operation`] is at work.
    pub looking: bool,
    /// The branch that is being checked out, until the repository is read again.
    pub switching: Option<(BranchKind, String)>,
    pub mode: WorkspaceMode,
    pub screen: Screen,
    pub update: UpdateState,
    /// The next merge is also pushed.
    pub push_after_merge: bool,
    /// Changes with the open repository, to drop late results.
    epoch: u64,
    last_poll_error: Option<String>,
    polling: bool,
    /// Something changed during a look at the changes.
    poll_again: bool,
    /// How long the last look took.
    poll_time: Duration,
    files: FilesWatch,
    /// When the window opened, until it gets the focus for the first time.
    started: Option<Instant>,
    /// Repositories with a scheduled fetch in progress.
    fetching: HashSet<PathBuf>,
}

impl EventEmitter<SessionEvent> for Session {}

/// How the changes on screen stay up to date.
#[derive(Default)]
enum FilesWatch {
    #[default]
    Off,
    Starting,
    /// Until it is dropped.
    On(#[expect(dead_code)] Dropped, #[expect(dead_code)] Task<()>),
    /// The files cannot be watched: they are looked at every two seconds.
    Refused,
}

/// Ends the watch on another thread, since the system may take its time.
struct Dropped(Option<WorkingTreeWatch>);

impl Drop for Dropped {
    fn drop(&mut self) {
        if let Some(watch) = self.0.take() {
            blocking::unblock(move || drop(watch)).detach();
        }
    }
}

struct Current(Entity<Session>);

impl Global for Current {}

/// Everything about a repository that is read after each operation.
pub struct Snapshot {
    branches: BranchList,
    status: Status,
    tags: Vec<Tag>,
    stashes: Vec<StashEntry>,
    operation: Option<OperationState>,
    worktree: Option<WorkingTree>,
}

impl Snapshot {
    pub fn read(repository: &Repository) -> Result<Self> {
        let branches = repository.branches()?;
        let state = repository.state()?;
        Ok(Self {
            branches,
            status: state.status,
            tags: repository.tags()?,
            stashes: repository.stashes()?,
            operation: state.operation,
            worktree: state.worktree,
        })
    }
}

impl Session {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<Current>().0.clone()
    }

    pub fn create(window: &mut Window, cx: &mut App) -> Entity<Self> {
        let session = cx.new(|cx| {
            cx.observe_window_activation(window, |this: &mut Self, window, cx| {
                let started = this.started.take();
                let new = started.is_some_and(|at| at.elapsed() < JUST_OPENED);
                if window.is_window_active() && this.repository.is_some() && !new {
                    this.refresh(None, window, cx);
                    if this.synced.is_none_or(|last| last.elapsed() >= SYNC_TIME) {
                        this.refresh_sync(window, cx);
                    }
                }
            })
            .detach();
            Self::watch(window, cx);
            let services = Services::get(cx);
            Self {
                entries: tabs(cx),
                repository: None,
                branches: empty_branches(),
                status: None,
                tags: Vec::new(),
                stashes: Vec::new(),
                operation: None,
                worktree: None,
                worktrees: Vec::new(),
                worktrees_read: false,
                show_agents: false,
                drawer: None,
                sync: HashMap::new(),
                synced: None,
                loaded: false,
                running: None,
                ended: None,
                looking: false,
                switching: None,
                mode: WorkspaceMode::History,
                screen: Screen::Workspace,
                update: services.updates.state(),
                push_after_merge: false,
                epoch: 0,
                last_poll_error: None,
                polling: false,
                poll_again: false,
                poll_time: Duration::ZERO,
                files: FilesWatch::Off,
                started: Some(Instant::now()),
                fetching: HashSet::new(),
            }
        });
        cx.set_global(Current(session.clone()));
        session
    }

    /// Keeps the changes up to date while they are on screen and runs the
    /// scheduled fetches.
    fn watch(window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let mut ticks: u32 = 0;
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                ticks = ticks.wrapping_add(1);
                let alive = this.update_in(cx, |this, window, cx| {
                    this.watch_files(window, cx);
                    // A watch can miss something, for example a rule about
                    // what to ignore outside the repository.
                    let refused = matches!(this.files, FilesWatch::Refused);
                    if window.is_window_active()
                        && this.shows_changes()
                        && (refused || ticks.is_multiple_of(15))
                    {
                        this.poll_changes(window, cx);
                    }
                    if ticks.is_multiple_of(30) && window.is_window_active() {
                        this.refresh_sync(window, cx);
                    }
                    if ticks.is_multiple_of(15) {
                        this.scheduled_fetch(window, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn shows_changes(&self) -> bool {
        self.repository.is_some()
            && self.screen == Screen::Workspace
            && self.mode == WorkspaceMode::Changes
    }

    /// Watches the files while the changes are on screen, and only then.
    fn watch_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows_changes() {
            self.files = FilesWatch::Off;
            return;
        }
        let (FilesWatch::Off, Some(repository)) = (&self.files, self.repository.clone()) else {
            return;
        };
        self.files = FilesWatch::Starting;
        let epoch = self.epoch;
        let (sender, changes) = async_channel::bounded(1);
        let start = move || {
            // When one is already waiting, it says the same.
            let watch = repository.watch(move || {
                let _ = sender.try_send(());
            });
            watch.map(|watch| Dropped(Some(watch)))
        };
        cx.work(window, start, move |this, watch, window, cx| {
            if this.epoch != epoch || !matches!(this.files, FilesWatch::Starting) {
                return;
            }
            let watch = match watch {
                Ok(watch) => watch,
                Err(error) => {
                    log::info!("Looking at the files every two seconds: {error}");
                    this.files = FilesWatch::Refused;
                    return;
                }
            };
            let follow = cx.spawn_in(window, async move |this, cx| {
                while changes.recv().await.is_ok() {
                    let rest = this.update_in(cx, |this, window, cx| {
                        // A window that gets the focus reads everything.
                        if window.is_window_active() && this.shows_changes() {
                            this.poll_changes(window, cx);
                        }
                        (this.poll_time * REST).min(LONGEST_REST)
                    });
                    let Ok(rest) = rest else {
                        break;
                    };
                    cx.background_executor().timer(rest).await;
                }
            });
            this.files = FilesWatch::On(watch, follow);
            // What changed until the watch began.
            this.poll_changes(window, cx);
        });
    }

    pub fn path(&self) -> Option<&Path> {
        self.repository.as_ref().map(|repository| repository.path())
    }

    pub fn current_branch(&self) -> &str {
        self.branches.current.as_deref().unwrap_or_default()
    }

    /// Repositories with linked branches count too: their folder has another
    /// path, but the same history.
    pub fn has_changes(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| !status.is_clean())
    }

    /// Opens the last used repository of the previous run.
    pub fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = Services::get(cx).workspace.active();
        if let Some(entry) = active.or_else(|| self.entries.first().cloned()) {
            self.open(&entry.path, window, cx);
        }
        self.refresh_sync(window, cx);
    }

    pub fn open(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.path() == Some(path) {
            return;
        }
        let workspace = Services::get(cx).workspace.clone();
        let opened = workspace
            .activate(path)
            .and_then(|()| workspace.repository(path));
        self.entries = tabs(cx);
        match opened {
            Ok(repository) => self.show(Some(repository), window, cx),
            Err(error) => toast_error(&error, window, cx),
        }
    }

    fn show(
        &mut self,
        repository: Option<Arc<Repository>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.epoch += 1;
        self.branches = empty_branches();
        self.status = None;
        self.tags.clear();
        self.stashes.clear();
        self.operation = None;
        self.worktree = None;
        self.worktrees.clear();
        self.worktrees_read = false;
        self.loaded = false;
        self.last_poll_error = None;
        self.push_after_merge = false;
        self.switching = None;
        self.screen = Screen::Workspace;
        self.mode = match &repository {
            Some(repository) => Preferences::get(cx).repository(repository.path()).mode,
            None => WorkspaceMode::History,
        };
        self.repository = repository;
        self.files = FilesWatch::Off;
        let agents = &Services::get(cx).agents;
        let tasks = self
            .path()
            .map(|path| agents.tasks(Some(path)))
            .unwrap_or_default();
        self.drawer = self
            .drawer
            .take()
            .filter(|id| tasks.iter().any(|task| task.id == *id));
        cx.emit(SessionEvent::Opened);
        cx.notify();
        if self.repository.is_some() {
            if !Preferences::get(cx).onboarding.opened {
                Preferences::update(cx, |preferences| preferences.onboarding.opened = true);
            }
            self.refresh(None, window, cx);
        }
    }

    /// Adds a repository to the workspace and opens it.
    pub fn add(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.admit(paths, window, cx, |added, window, cx| {
            if !added.failed.is_empty() {
                toast(Tone::Error, t("feedback.notRepo"), window, cx);
            }
        });
    }

    /// Adds what a search found, says how it went and opens the first new one.
    pub fn import(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.admit(paths, window, cx, |added, window, cx| {
            let (count, failed) = (added.repositories.len(), added.failed.len());
            if failed > 0 {
                let text = tr!("discovery.partialFailure", count = failed);
                toast(Tone::Warning, text, window, cx);
            } else {
                let text = tr!("discovery.imported", count = count);
                toast(Tone::Success, text, window, cx);
            }
        });
    }

    fn admit(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        report: impl FnOnce(&Added, &mut Window, &mut App) + 'static,
    ) {
        let workspace = Services::get(cx).workspace.clone();
        cx.work(
            window,
            move || workspace.add(&paths),
            |this, added, window, cx| match added {
                Ok(added) => {
                    this.entries = tabs(cx);
                    // Adding them made one active.
                    let active = Services::get(cx).workspace.active();
                    report(&added, window, cx);
                    if let Some(entry) = active.filter(|_| !added.repositories.is_empty()) {
                        this.open(&entry.path, window, cx);
                        this.refresh_sync(window, cx);
                    }
                    cx.notify();
                }
                Err(error) => toast_error(&error, window, cx),
            },
        );
    }

    pub fn close_repository(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = Services::get(cx).workspace.clone();
        if let Err(error) = workspace.remove(path) {
            toast_error(&error, window, cx);
        }
        self.sync.remove(path);
        if Preferences::get(cx).is_pinned(path) {
            Preferences::update_repository(path, cx, |it| it.pinned = false);
        }
        self.entries = tabs(cx);
        if self.path() == Some(path) {
            match workspace.active().or_else(|| self.entries.first().cloned()) {
                Some(entry) => self.open(&entry.path, window, cx),
                None => self.show(None, window, cx),
            }
        }
        cx.notify();
    }

    /// Opens the repository of a tab, or reads it again when it is open. One
    /// from the menu takes the place of the last tab next to the others.
    pub fn select_tab(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.path() == Some(path) {
            self.refresh(None, window, cx);
            return self.refresh_sync(window, cx);
        }
        let place = self.entries.iter().position(|entry| entry.path == path);
        if place.is_some_and(|place| place >= VISIBLE_TABS) {
            let last = self.entries[VISIBLE_TABS - 1].path.clone();
            self.move_tab(path, &last, false, cx);
        }
        self.open(path, window, cx);
    }

    /// Puts a tab before or after another one. The pinned tabs and the others
    /// stay apart.
    pub fn move_tab(&mut self, path: &Path, target: &Path, after: bool, cx: &mut Context<Self>) {
        let preferences = Preferences::get(cx);
        if path == target || preferences.is_pinned(path) != preferences.is_pinned(target) {
            return;
        }
        let place = |entries: &[RepositoryEntry], path: &Path| {
            entries.iter().position(|entry| entry.path == path)
        };
        let Some(from) = place(&self.entries, path) else {
            return;
        };
        let entry = self.entries.remove(from);
        let to = place(&self.entries, target).map_or(from, |to| to + usize::from(after));
        self.entries.insert(to, entry);
        self.keep_tabs(cx);
    }

    pub fn pin_tab(&mut self, path: &Path, cx: &mut Context<Self>) {
        Preferences::update_repository(path, cx, |it| it.pinned = !it.pinned);
        let preferences = Preferences::get(cx);
        self.entries
            .sort_by_key(|entry| !preferences.is_pinned(&entry.path));
        self.keep_tabs(cx);
    }

    /// The next start finds the tabs in this order.
    fn keep_tabs(&mut self, cx: &mut Context<Self>) {
        let order: Vec<_> = self.entries.iter().map(|it| it.path.clone()).collect();
        if let Err(error) = Services::get(cx).workspace.arrange(&order) {
            log::warn!("Could not keep the order of the tabs: {error}");
        }
        cx.notify();
    }

    pub fn set_mode(&mut self, mode: WorkspaceMode, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Workspace;
        self.mode = mode;
        if let Some(path) = self.path().map(Path::to_path_buf) {
            Preferences::update_repository(&path, cx, |repository| repository.mode = mode);
        }
        if mode == WorkspaceMode::Changes {
            self.poll_changes(window, cx);
        }
        self.watch_files(window, cx);
        cx.notify();
    }

    pub fn show_screen(&mut self, screen: Screen, cx: &mut Context<Self>) {
        self.screen = screen;
        cx.notify();
    }

    pub fn inspect(&mut self, target: Target, cx: &mut Context<Self>) {
        cx.emit(SessionEvent::Inspect(target));
    }

    /// Reads the repository again. The commit is selected in the history.
    pub fn refresh(&mut self, select: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.read(select, false, window, cx);
    }

    fn read(
        &mut self,
        select: Option<String>,
        ends_switch: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repository) = self.repository.clone() else {
            return;
        };
        let epoch = self.epoch;
        cx.emit(SessionEvent::History { select });
        // The views hear of the event when this function is over. The history
        // is what everybody looks at, so its turn comes before the rest.
        cx.defer_in(window, move |this, window, cx| {
            let then = move |this: &mut Self,
                             read: Result<Snapshot>,
                             window: &mut Window,
                             cx: &mut Context<Self>| {
                if this.epoch != epoch {
                    return;
                }
                let mut known = None;
                match read {
                    Ok(snapshot) => {
                        known = Some(snapshot.status.clone());
                        this.apply(snapshot, cx);
                    }
                    Err(error) => toast_error(&error, window, cx),
                }
                this.loaded = true;
                if ends_switch {
                    this.switching = None;
                }
                this.watch_files(window, cx);
                this.read_worktrees(known, window, cx);
                cx.notify();
            };
            match Ahead::snapshot(&repository, cx) {
                First::Ready(snapshot) => then(this, Ok(snapshot), window, cx),
                first => {
                    let read = move || first.or_read(|| Snapshot::read(&repository));
                    cx.work(window, read, then);
                }
            }
        });
    }

    pub fn refresh_worktrees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_worktrees(None, window, cx);
    }

    /// Each worktree has its own status, so this takes longer than the rest.
    /// The one of the open worktree may be known.
    fn read_worktrees(
        &mut self,
        known: Option<Status>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repository) = self.repository.clone() else {
            return;
        };
        let epoch = self.epoch;
        cx.work(
            window,
            move || repository.worktrees_knowing(known.as_ref()),
            move |this, read, _, cx| {
                if this.epoch != epoch {
                    return;
                }
                match read {
                    Ok(worktrees) => this.worktrees = worktrees,
                    Err(error) => log::warn!("Could not read the worktrees: {error}"),
                }
                this.worktrees_read = true;
                cx.notify();
            },
        );
    }

    /// Shows an agent session under the main view, or hides it.
    pub fn show_agent(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.drawer = id;
        cx.notify();
    }

    fn apply(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        let conflicts = |operation: &Option<OperationState>| {
            operation
                .as_ref()
                .is_some_and(|operation| !operation.conflicts.is_empty())
        };
        // Only when something new stopped: a resolver that was minimized stays
        // so at every later refresh.
        let stopped = self.operation.is_none() && snapshot.operation.is_some();
        let new_conflicts = !conflicts(&self.operation) && conflicts(&snapshot.operation);
        if stopped || new_conflicts {
            self.screen = Screen::Conflicts;
        } else if snapshot.operation.is_none() && self.screen == Screen::Conflicts {
            self.screen = Screen::Workspace;
        }
        if let Some(path) = self.path().map(Path::to_path_buf) {
            let status = &snapshot.status;
            let sync = Position {
                branch: status.current.clone(),
                ahead: status.ahead,
                behind: status.behind,
            };
            self.sync.insert(path, sync);
        }
        // However the merge ended, the push it asked for is not for the next
        // operation.
        if self.operation.is_some() && snapshot.operation.is_none() {
            self.push_after_merge = false;
        }
        self.branches = snapshot.branches;
        self.status = Some(snapshot.status);
        self.tags = snapshot.tags;
        self.stashes = snapshot.stashes;
        self.operation = snapshot.operation;
        if snapshot.worktree.is_some() {
            self.worktree = snapshot.worktree;
        }
        cx.notify();
    }

    /// Ahead and behind of all tabs.
    pub fn refresh_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.synced = Some(Instant::now());
        let workspace = Services::get(cx).workspace.clone();
        let paths: Vec<PathBuf> = self
            .entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        let read = move || {
            let position = |path: PathBuf| {
                let position = workspace.repository(&path).ok()?.position().ok()?;
                Some((path, position))
            };
            paths.into_iter().filter_map(position).collect::<Vec<_>>()
        };
        cx.work(window, read, |this, found, _, cx| {
            this.sync.extend(found);
            cx.notify();
        });
    }

    fn poll_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone() else {
            return;
        };
        if self.polling {
            self.poll_again = true;
            return;
        }
        self.polling = true;
        let epoch = self.epoch;
        cx.work(
            window,
            move || {
                let began = Instant::now();
                (repository.look_at_changes(), began.elapsed())
            },
            move |this, (read, time), window, cx| {
                this.polling = false;
                this.poll_time = time;
                if std::mem::take(&mut this.poll_again) && this.shows_changes() {
                    this.poll_changes(window, cx);
                }
                if this.epoch != epoch {
                    return;
                }
                match read {
                    Ok((tree, status)) => {
                        this.last_poll_error = None;
                        if this.take_worktree(tree) {
                            this.status = Some(status);
                            cx.notify();
                        }
                    }
                    // A lasting problem is reported once, not every two seconds.
                    Err(error) => {
                        let text = error.to_string();
                        if this.last_poll_error.as_ref() != Some(&text) {
                            this.last_poll_error = Some(text);
                            toast_error(&error, window, cx);
                        }
                    }
                }
            },
        );
    }

    pub fn set_worktree(&mut self, tree: WorkingTree, window: &mut Window, cx: &mut Context<Self>) {
        if self.take_worktree(tree) {
            cx.notify();
            self.refresh_status(window, cx);
        }
    }

    /// Whether something is different.
    fn take_worktree(&mut self, tree: WorkingTree) -> bool {
        let old = self.worktree.replace(tree);
        let snapshot = |tree: &WorkingTree| tree.snapshot.clone();
        old.as_ref().map(snapshot) != self.worktree.as_ref().map(snapshot)
    }

    fn refresh_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone() else {
            return;
        };
        let epoch = self.epoch;
        cx.work(
            window,
            move || repository.status(),
            move |this, status, _, cx| {
                if let (Ok(status), true) = (status, this.epoch == epoch) {
                    this.status = Some(status);
                    cx.notify();
                }
            },
        );
    }

    /// Runs an operation on the open repository. Errors are shown, and in any
    /// case the repository is read again, since it may have stopped halfway.
    pub fn git<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Repository) -> Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(repository) = self.repository.clone() else {
            return;
        };
        let epoch = self.epoch;
        cx.work(
            window,
            move || job(&repository),
            move |this, result, window, cx| match result {
                Ok(value) if this.epoch == epoch => then(this, value, window, cx),
                Ok(_) => {}
                Err(error) => {
                    toast_error(&error, window, cx);
                    if this.epoch == epoch {
                        this.refresh(None, window, cx);
                    }
                }
            },
        );
    }

    /// Like `git`, but `then` hears of an error too.
    pub fn try_git<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Repository) -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if let Some(repository) = self.repository.clone() {
            cx.work(window, move || job(&repository), then);
        }
    }

    /// An operation that ends with a message and a refresh.
    pub fn git_done(
        &mut self,
        done: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Repository) -> Result<()> + Send + 'static,
    ) {
        let done = done.into();
        self.git(window, cx, job, move |this, (), window, cx| {
            toast(Tone::Success, done, window, cx);
            this.refresh(None, window, cx);
        });
    }

    /// Without a message: the branch that turns, and then its name in the
    /// list, say enough.
    pub fn checkout(
        &mut self,
        kind: BranchKind,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.checkout_then(kind, name, window, cx, |_, _| {});
    }

    pub fn checkout_then(
        &mut self,
        kind: BranchKind,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        let Some(repository) = self.repository.clone() else {
            return;
        };
        if self.switching.is_some() {
            return;
        }
        self.switching = Some((kind, name.clone()));
        cx.notify();
        let epoch = self.epoch;
        let job = move || match kind {
            BranchKind::Local => repository.checkout_branch(&name),
            BranchKind::Remote => repository.checkout_tracking_branch(&name).map(drop),
        };
        cx.work(window, job, move |this, result, window, cx| {
            if let Err(error) = &result {
                toast_error(error, window, cx);
            }
            if this.epoch != epoch {
                return;
            }
            if result.is_ok() {
                Preferences::update(cx, |preferences| preferences.onboarding.branch = true);
                cx.emit(SessionEvent::Switched);
                then(window, cx);
            }
            this.read(None, true, window, cx);
        });
    }

    /// The remote of the current branch, or the most likely one.
    pub fn default_remote(&self) -> Option<String> {
        let upstream = self
            .status
            .as_ref()
            .and_then(|status| status.upstream.as_deref());
        let remotes = &self.branches.remotes;
        let known = |name: &str| remotes.iter().any(|remote| remote.name == name);
        let tracked = upstream
            .map(|upstream| split_remote(upstream).0)
            .filter(|name| known(name));
        let name = tracked.or_else(|| known("origin").then_some("origin"));
        name.map(str::to_owned)
            .or_else(|| remotes.first().map(|remote| remote.name.clone()))
    }

    pub fn is_running(&self, action: RemoteAction) -> bool {
        let running = self.running.as_ref();
        running.is_some_and(|(path, now)| *now == action && Some(path.as_path()) == self.path())
    }

    /// Fetch, pull or push of the current branch. One at a time.
    pub fn remote(&mut self, action: RemoteAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone() else {
            return;
        };
        if self.running.is_some() {
            return;
        }
        let Some(remote) = self.default_remote() else {
            return toast(Tone::Warning, t("branchMenu.noRemotes"), window, cx);
        };
        let path = repository.path().to_path_buf();
        self.running = Some((path.clone(), action));
        self.ended = None;
        cx.notify();
        let (start, done) = match action {
            RemoteAction::Fetch => ("feedback.fetching", "feedback.fetchComplete"),
            RemoteAction::Pull => ("feedback.pulling", "feedback.pullComplete"),
            RemoteAction::Push => ("feedback.pushing", "feedback.pushComplete"),
        };
        toast(Tone::Info, t(start), window, cx);
        let current = self.branches.current.clone();
        let upstream = self
            .status
            .as_ref()
            .and_then(|status| status.upstream.clone());
        let job = move || match action {
            RemoteAction::Fetch => repository.fetch(&remote),
            RemoteAction::Pull => repository.pull(&remote, None),
            RemoteAction::Push => match current {
                Some(branch) => repository.push(&remote, Some(&branch), upstream.is_none()),
                None => repository.push(&remote, None, false),
            },
        };
        cx.work(window, job, move |this, result, window, cx| {
            this.running = None;
            if this.path() == Some(path.as_path()) {
                this.show_end(action, result.is_ok(), window, cx);
            }
            cx.notify();
            match result {
                Ok(()) => toast(Tone::Success, t(done), window, cx),
                Err(error) => toast_error(&error, window, cx),
            }
            if this.path() == Some(path.as_path()) {
                this.refresh(None, window, cx);
            } else {
                this.refresh_sync(window, cx);
            }
        });
    }

    /// The button of the action tells how it went.
    fn show_end(
        &mut self,
        action: RemoteAction,
        good: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ended = Some((action, good));
        let timer = cx.background_executor().timer(Duration::from_millis(900));
        cx.spawn_in(window, async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.ended = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// Looks again at the merge or rebase that waits, and says what it found.
    pub fn refresh_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.looking {
            return;
        }
        self.looking = true;
        cx.notify();
        let job = |repository: &Repository| repository.operation_state();
        self.try_git(window, cx, job, |this, state, window, cx| {
            this.looking = false;
            let text = match state {
                Ok(Some(_)) => t("operationBanner.refreshed"),
                Ok(None) => t("operationBanner.noOperation"),
                Err(error) => return toast_error(&error, window, cx),
            };
            toast(Tone::Success, text, window, cx);
            this.refresh(None, window, cx);
        });
    }

    /// The push that a merge asked for, once the merge is done. `then` runs
    /// before the repository is read again.
    pub fn push_merged(
        &mut self,
        repository: Arc<Repository>,
        (remote, branch): (String, String),
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let path = repository.path().to_path_buf();
        cx.work(
            window,
            move || repository.push(&remote, Some(&branch), true),
            move |this, pushed, window, cx| {
                match pushed {
                    Ok(()) => {
                        let done = t("mergeWorkspace.mergeAndPushCompleted");
                        toast(Tone::Success, done, window, cx);
                    }
                    Err(error) => {
                        let error = crate::format::error_text(&error);
                        let text = tr!("mergeWorkspace.pushFailed", error = error);
                        toast(Tone::Error, text, window, cx);
                    }
                }
                then(this, cx);
                if this.path() == Some(path.as_path()) {
                    this.refresh(None, window, cx);
                }
            },
        );
    }

    fn scheduled_fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = jiff::Timestamp::now().as_second();
        self.fetch_others(now, window, cx);
        let Some(path) = self.path().map(Path::to_path_buf) else {
            return;
        };
        let preferences = Preferences::get(cx).repository(&path);
        let busy = self.running.is_some() || self.fetching.contains(&path);
        if busy || !preferences.fetch_is_due(now) {
            return;
        }
        let known = |name: &String| {
            self.branches
                .remotes
                .iter()
                .any(|remote| remote.name == *name)
        };
        let remote = preferences
            .auto_fetch_remote
            .filter(known)
            .or_else(|| self.default_remote());
        let (Some(remote), Some(repository)) = (remote, self.repository.clone()) else {
            return;
        };
        self.fetching.insert(path.clone());
        cx.work(
            window,
            move || repository.fetch(&remote),
            move |this, result, window, cx| {
                this.fetched(&path, cx);
                let shown = this.path() == Some(&path);
                match result {
                    Ok(()) if shown => this.refresh(None, window, cx),
                    Ok(()) => this.refresh_sync(window, cx),
                    Err(error) if shown => toast_error(&error, window, cx),
                    Err(error) => log::warn!("Scheduled fetch failed: {error}"),
                }
            },
        );
    }

    /// Also after a failure, the next fetch waits for its whole interval.
    fn fetched(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.fetching.remove(path);
        Preferences::update_repository(path, cx, RepositoryPreferences::plan_fetch);
    }

    /// The scheduled fetches of the repositories that are not on screen.
    fn fetch_others(&mut self, now: i64, window: &mut Window, cx: &mut Context<Self>) {
        let preferences = Preferences::get(cx);
        let due = |path: &PathBuf| {
            let saved = preferences.repository(path);
            let due = saved.fetch_is_due(now) && !self.fetching.contains(path);
            due.then(|| (path.clone(), saved.auto_fetch_remote))
        };
        let others = self.entries.iter().map(|entry| &entry.path);
        let others = others.filter(|path| self.path() != Some(path.as_path()));
        let jobs: Vec<_> = others.filter_map(due).collect();
        if jobs.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = jobs.iter().map(|(path, _)| path.clone()).collect();
        self.fetching.extend(paths.iter().cloned());
        let workspace = Services::get(cx).workspace.clone();
        let fetch = move || {
            for (path, remote) in jobs {
                let fetched = workspace.repository(&path).and_then(|repository| {
                    let remotes = repository.remotes()?;
                    let wanted = remotes.iter().find(|it| Some(&it.name) == remote.as_ref());
                    let origin = || remotes.iter().find(|it| it.name == "origin");
                    match wanted.or_else(origin).or_else(|| remotes.first()) {
                        Some(remote) => repository.fetch(&remote.name),
                        None => Ok(()),
                    }
                });
                if let Err(error) = fetched {
                    log::warn!("Scheduled fetch failed: {error}");
                }
            }
        };
        cx.work(window, fetch, move |this, (), window, cx| {
            for path in &paths {
                this.fetched(path, cx);
            }
            this.refresh_sync(window, cx)
        });
    }

    /// Why no operation can start now.
    pub fn pending_operation(&self) -> Option<SharedString> {
        let operation = self.operation.as_ref()?;
        Some(tr!(
            "branchMenu.pendingOperation",
            operation = operation_name(operation)
        ))
    }

    /// Opens the repository of a `gittree://` link.
    pub fn open_link(&mut self, link: &str, window: &mut Window, cx: &mut Context<Self>) {
        match gittree_services::deep_link::parse_deep_link(link) {
            Some(path) => self.add(vec![path], window, cx),
            None => log::warn!("A link that is not valid was ignored"),
        }
    }
}

pub fn operation_name(operation: &OperationState) -> &'static str {
    use gittree_core::git::OperationKind;
    match operation.kind {
        OperationKind::Merge => "Merge",
        OperationKind::Rebase => "Rebase",
        OperationKind::CherryPick => "Cherry-pick",
    }
}

/// The repositories in the order of their tabs.
fn tabs(cx: &App) -> Vec<RepositoryEntry> {
    let mut entries = Services::get(cx).workspace.entries();
    let preferences = Preferences::get(cx);
    entries.sort_by_key(|entry| !preferences.is_pinned(&entry.path));
    entries
}

fn empty_branches() -> BranchList {
    BranchList {
        current: None,
        default_branch: None,
        branches: Vec::new(),
        remotes: Vec::new(),
    }
}
