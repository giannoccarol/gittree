//! Coding agents working in their own worktrees, each in a terminal that
//! GitTree supervises (ADR-0005).

mod kinds;
mod setup;
mod store;

pub use kinds::{AgentInfo, AgentKind, detect_agents};
pub use setup::SetupRecipe;
pub use store::{AgentSettings, AgentTask, TaskEvent, TaskEventKind, TaskStatus};

use gittree_core::git::WorktreeRequest;
use gittree_core::{Error, Result};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};
use unicode_normalization::UnicodeNormalization;

use crate::executables::find_tool;
use crate::pty::{Pty, PtyCommand, PtySize};
use crate::registry::path_key;
use crate::terminal::Terminal;
use crate::workspace::Workspace;
use store::timestamp;

const GIT_POLL: Duration = Duration::from_secs(3);
const INITIAL_SIZE: PtySize = PtySize {
    columns: 100,
    rows: 30,
};
const STOPPED: &str = "The task was stopped";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentEvent {
    /// Status, attention or Git numbers of a task changed.
    Task(String),
    /// A task asks for the user.
    Attention(String),
    /// The terminal of a task has something new to show.
    Output(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueState {
    pub active: usize,
    pub queued: usize,
    pub limit: usize,
}

/// What the user fills in to start an agent.
#[derive(Debug, Clone)]
pub struct NewTask {
    pub title: String,
    /// Never written to disk.
    pub prompt: String,
    pub agent: AgentKind,
    pub setup: Option<SetupRecipe>,
}

#[derive(Debug, Clone, Default)]
pub struct NewWorktree {
    /// Default: `agent/<title>-<id>`.
    pub branch: Option<String>,
    /// Checks out `branch` instead of creating it.
    pub existing_branch: bool,
    /// Start of the new branch. Default: `HEAD`.
    pub base: Option<String>,
    /// Default: a new folder below the worktree root.
    pub directory: Option<PathBuf>,
}

/// How the programs are found and what they get in their environment.
pub struct Launcher {
    pub program: Box<dyn Fn(AgentKind) -> Option<PathBuf> + Send + Sync>,
    pub environment: Box<dyn Fn() -> Vec<(String, String)> + Send + Sync>,
}

pub struct AgentSessions {
    shared: Arc<Shared>,
}

struct Shared {
    file: PathBuf,
    workspace: Arc<Workspace>,
    launcher: Launcher,
    notify: Box<dyn Fn(AgentEvent) + Send + Sync>,
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    settings: AgentSettings,
    tasks: Vec<AgentTask>,
    /// Prompts are only here, never in the task.
    queue: VecDeque<(String, Start)>,
    active: HashMap<String, Active>,
    terminals: HashMap<String, Arc<Terminal>>,
    shutting_down: bool,
}

#[derive(Default)]
struct Active {
    pty: Option<Arc<Pty>>,
    stop_requested: bool,
}

enum Start {
    Prompt(String),
    Resume,
}

impl AgentSessions {
    /// `notify` runs on worker threads and must not call back.
    pub fn new(
        file: impl Into<PathBuf>,
        workspace: Arc<Workspace>,
        launcher: Launcher,
        notify: impl Fn(AgentEvent) + Send + Sync + 'static,
    ) -> Self {
        let file = file.into();
        let (settings, tasks) = store::load(&file);
        let shared = Arc::new(Shared {
            file,
            workspace,
            launcher,
            notify: Box::new(notify),
            state: Mutex::new(State {
                settings,
                tasks,
                queue: VecDeque::new(),
                active: HashMap::new(),
                terminals: HashMap::new(),
                shutting_down: false,
            }),
            changed: Condvar::new(),
        });
        let watched = Arc::downgrade(&shared);
        std::thread::spawn(move || poll_git(&watched));
        Self { shared }
    }

    pub fn settings(&self) -> AgentSettings {
        self.shared.state().settings.clone()
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<()> {
        let mut state = self.shared.state();
        if !enabled && state.tasks.iter().any(|task| task.status.is_active()) {
            return Err(Error::rejected(
                "Stop active or queued agents before disabling agent sessions",
            ));
        }
        state.settings.agents_enabled = enabled;
        self.shared.save(&state);
        Ok(())
    }

    pub fn set_agents(&self, agents: &[AgentKind]) {
        let mut state = self.shared.state();
        state.settings.enabled_adapters = AgentKind::ALL
            .into_iter()
            .filter(|agent| agents.contains(agent))
            .collect();
        self.shared.save(&state);
    }

    pub fn set_concurrency(&self, limit: usize) -> Result<()> {
        if !(1..=32).contains(&limit) {
            return Err(Error::rejected(
                "Between 1 and 32 agents can work at the same time",
            ));
        }
        let mut state = self.shared.state();
        state.settings.max_concurrent = limit;
        self.shared.save(&state);
        self.shared.start_queued(&mut state);
        Ok(())
    }

    pub fn set_worktree_root(&self, root: &Path) -> Result<()> {
        let root = dunce::canonicalize(root)
            .ok()
            .filter(|root| root.is_dir())
            .ok_or_else(|| Error::rejected("The worktree folder does not exist"))?;
        self.shared.outside_repositories(&root)?;
        let mut state = self.shared.state();
        state.settings.worktree_root = root;
        self.shared.save(&state);
        Ok(())
    }

    /// Newest first. For a linked worktree of a task: the tasks of its
    /// repository.
    pub fn tasks(&self, repository: Option<&Path>) -> Vec<AgentTask> {
        let state = self.shared.state();
        let key = repository.map(|path| {
            let key = path_key(path);
            let owner = state
                .tasks
                .iter()
                .find(|task| path_key(&task.worktree_path) == key);
            owner.map_or(key, |task| path_key(&task.repository_path))
        });
        let wanted = |task: &&AgentTask| {
            key.as_ref()
                .is_none_or(|key| path_key(&task.repository_path) == *key)
        };
        let mut tasks: Vec<AgentTask> = state.tasks.iter().filter(wanted).cloned().collect();
        tasks.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        tasks
    }

    pub fn task(&self, id: &str) -> Option<AgentTask> {
        self.shared
            .state()
            .tasks
            .iter()
            .find(|task| task.id == id)
            .cloned()
    }

    pub fn queue(&self) -> QueueState {
        let state = self.shared.state();
        QueueState {
            active: state.active.len(),
            queued: state.queue.len(),
            limit: state.settings.max_concurrent,
        }
    }

    pub fn active_count(&self) -> usize {
        self.shared
            .state()
            .tasks
            .iter()
            .filter(|task| task.status.is_active())
            .count()
    }

    /// None until the task starts in this session of GitTree.
    pub fn terminal(&self, id: &str) -> Option<Arc<Terminal>> {
        self.shared.state().terminals.get(id).cloned()
    }

    /// Creates a worktree and starts an agent in it. Returns the task id.
    pub fn start_in_new_worktree(
        &self,
        repository: &Path,
        task: NewTask,
        worktree: NewWorktree,
    ) -> Result<String> {
        self.shared.check(&task)?;
        let git = self.shared.workspace.repository(repository)?;
        let id = new_id()?;
        let slug = format!("{}-{}", slug(&task.title), &id[id.len() - 6..]);
        let branch = worktree.branch.unwrap_or_else(|| format!("agent/{slug}"));
        let directory = match worktree.directory {
            Some(directory) => directory,
            None => {
                let root = self.settings().worktree_root;
                if root.as_os_str().is_empty() {
                    return Err(Error::rejected(
                        "Choose a folder for the agent worktrees first",
                    ));
                }
                let name = repository.file_name().unwrap_or_default().to_string_lossy();
                root.join(self::slug(&name)).join(&slug)
            }
        };
        self.shared.outside_repositories(&directory)?;
        if let Some(parent) = directory.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let base = worktree.base.as_deref().unwrap_or("HEAD");
        let directory = git.create_worktree(&WorktreeRequest {
            directory: &directory,
            branch: &branch,
            new_branch_from: (!worktree.existing_branch).then_some(base),
        })?;
        self.shared
            .enqueue(id, repository, &directory, branch, task)
    }

    /// Starts an agent in an existing worktree. The main one has to be
    /// confirmed, because the agent works on the files of the user.
    pub fn start_in_worktree(
        &self,
        repository: &Path,
        worktree: &Path,
        task: NewTask,
        main_confirmed: bool,
    ) -> Result<String> {
        self.shared.check(&task)?;
        let worktrees = self.shared.workspace.repository(repository)?.worktrees()?;
        let key = path_key(&dunce::canonicalize(worktree)?);
        let position = worktrees
            .iter()
            .position(|known| {
                dunce::canonicalize(&known.path).is_ok_and(|path| path_key(&path) == key)
            })
            .ok_or_else(|| Error::rejected("The worktree does not belong to the repository"))?;
        // Git lists the main worktree first; the user works in the open one.
        let shared = position == 0 || key == path_key(&dunce::canonicalize(repository)?);
        if shared && !main_confirmed {
            return Err(Error::rejected(
                "Confirm that the agent may work in the main worktree",
            ));
        }
        let found = &worktrees[position];
        let branch = found.branch.clone().unwrap_or_default();
        self.shared
            .enqueue(new_id()?, repository, &found.path, branch, task)
    }

    /// Continues the last conversation of the agent in its worktree.
    pub fn resume(&self, id: &str) -> Result<()> {
        let mut state = self.shared.state();
        state.assert_enabled()?;
        let task = state.find(id)?;
        if task.status.is_active() {
            return Err(Error::rejected("The task is already active"));
        }
        let worktree = task.worktree_path.clone();
        if !worktree.is_dir() {
            return Err(Error::rejected(
                "The worktree of the task does not exist any more",
            ));
        }
        state.assert_free(&worktree)?;
        let task = state.find(id)?;
        task.needs_attention = false;
        task.error = None;
        task.set_status(TaskStatus::Queued);
        state.queue.push_back((id.to_owned(), Start::Resume));
        self.shared.changed(&mut state, id);
        self.shared.start_queued(&mut state);
        Ok(())
    }

    pub fn stop(&self, id: &str) -> Result<()> {
        let mut state = self.shared.state();
        if state.find(id)?.status == TaskStatus::Queued {
            state.queue.retain(|(queued, _)| queued != id);
            state.find(id)?.set_status(TaskStatus::Stopped);
        } else if let Some(active) = state.active.get_mut(id) {
            active.stop_requested = true;
            let pty = active.pty.clone();
            state.find(id)?.set_status(TaskStatus::Stopping);
            if let Some(pty) = pty {
                // Takes a moment when the process ignores the request.
                std::thread::spawn(move || pty.kill());
            }
        } else {
            return Ok(());
        }
        self.shared.changed(&mut state, id);
        Ok(())
    }

    pub fn archive(&self, id: &str) -> Result<()> {
        let mut state = self.shared.state();
        let task = state.find(id)?;
        if task.status.is_active() {
            return Err(Error::rejected("Stop the task before archiving it"));
        }
        task.set_status(TaskStatus::Archived);
        state.terminals.remove(id);
        self.shared.changed(&mut state, id);
        Ok(())
    }

    pub fn acknowledge(&self, id: &str) -> Result<()> {
        let mut state = self.shared.state();
        let task = state.find(id)?;
        if std::mem::take(&mut task.needs_attention) {
            self.shared.changed(&mut state, id);
        }
        Ok(())
    }

    /// To be called before removing a worktree.
    pub fn assert_removable(&self, worktree: &Path) -> Result<()> {
        self.shared.state().assert_free(worktree)
    }

    /// Asks the agents to stop, waits, then stops them for good.
    pub fn shutdown(&self, grace: Duration) {
        let mut state = self.shared.state();
        state.shutting_down = true;
        for (id, _) in std::mem::take(&mut state.queue) {
            if let Ok(task) = state.find(&id) {
                task.set_status(TaskStatus::Interrupted);
            }
        }
        for active in state.active.values_mut() {
            active.stop_requested = true;
            if let Some(pty) = &active.pty {
                pty.write("\x03");
            }
        }
        self.shared.save(&state);
        self.shared.changed.notify_all();
        state = self.shared.wait_until_idle(state, grace);
        let left: Vec<Arc<Pty>> = state
            .active
            .values()
            .filter_map(|active| active.pty.clone())
            .collect();
        drop(state);
        std::thread::scope(|scope| {
            left.iter().for_each(|pty| drop(scope.spawn(|| pty.kill())));
        });
        let mut state = self
            .shared
            .wait_until_idle(self.shared.state(), Duration::from_secs(1));
        for id in state.active.keys().cloned().collect::<Vec<_>>() {
            if let Ok(task) = state.find(&id) {
                task.set_status(TaskStatus::Interrupted);
            }
        }
        self.shared.save(&state);
    }
}

impl State {
    fn find(&mut self, id: &str) -> Result<&mut AgentTask> {
        self.tasks
            .iter_mut()
            .find(|task| task.id == id)
            .ok_or_else(|| Error::rejected("Unknown agent task"))
    }

    fn assert_enabled(&self) -> Result<()> {
        if self.settings.agents_enabled && !self.shutting_down {
            return Ok(());
        }
        Err(Error::rejected("Agent sessions are disabled in Settings"))
    }

    /// One agent per worktree.
    fn assert_free(&self, worktree: &Path) -> Result<()> {
        let key = path_key(worktree);
        let mut active = self.tasks.iter().filter(|task| task.status.is_active());
        if active.any(|task| path_key(&task.worktree_path) == key) {
            return Err(Error::rejected(
                "An agent is working in this worktree: stop it first",
            ));
        }
        Ok(())
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, state: &State) {
        if let Err(error) = store::save(&self.file, &state.settings, &state.tasks) {
            log::error!("Could not save the agent tasks: {error}");
        }
    }

    fn changed(&self, state: &mut State, id: &str) {
        self.save(state);
        (self.notify)(AgentEvent::Task(id.to_owned()));
        self.changed.notify_all();
    }

    fn check(&self, task: &NewTask) -> Result<()> {
        let state = self.state();
        state.assert_enabled()?;
        let title = task.title.trim();
        if title.is_empty() || title.chars().count() > 120 || title.contains(char::is_control) {
            return Err(Error::rejected(
                "The task title must have from 1 to 120 characters",
            ));
        }
        if task.prompt.trim().is_empty() || task.prompt.len() > 32_768 || task.prompt.contains('\0')
        {
            return Err(Error::rejected("The prompt is empty or too long"));
        }
        if !state.settings.enabled_adapters.contains(&task.agent) {
            let agent = task.agent.label();
            return Err(Error::rejected(format!("{agent} is disabled in Settings")));
        }
        Ok(())
    }

    /// A worktree inside a repository would show up among its files.
    fn outside_repositories(&self, directory: &Path) -> Result<()> {
        if !directory.is_absolute() {
            return Err(Error::rejected("Invalid worktree folder"));
        }
        // The folder may not exist yet: links are resolved in what does.
        let existing = directory
            .ancestors()
            .find_map(|path| dunce::canonicalize(path).ok());
        let existing = path_key(&existing.unwrap_or_else(|| directory.to_path_buf()));
        for entry in self.workspace.entries() {
            if existing.starts_with(path_key(&entry.path)) {
                let name = entry.name;
                return Err(Error::rejected(format!(
                    "The folder is inside the repository {name}"
                )));
            }
        }
        Ok(())
    }

    fn enqueue(
        self: &Arc<Self>,
        id: String,
        repository: &Path,
        worktree: &Path,
        branch: String,
        new: NewTask,
    ) -> Result<String> {
        self.workspace.add(&[worktree.to_path_buf()])?;
        let worktree = dunce::canonicalize(worktree)?;
        let mut state = self.state();
        state.assert_free(&worktree)?;
        let now = timestamp();
        let mut task = AgentTask {
            id: id.clone(),
            repository_path: repository.to_path_buf(),
            worktree_path: worktree,
            title: new.title.trim().to_owned(),
            branch,
            agent: new.agent,
            setup: new.setup,
            status: TaskStatus::Queued,
            needs_attention: false,
            changes: 0,
            ahead: 0,
            behind: 0,
            created_at: now.clone(),
            updated_at: now,
            error: None,
            events: Vec::new(),
        };
        task.record(TaskEventKind::Queued);
        state.tasks.push(task);
        state
            .queue
            .push_back((id.clone(), Start::Prompt(new.prompt)));
        self.changed(&mut state, &id);
        self.start_queued(&mut state);
        Ok(id)
    }

    fn start_queued(self: &Arc<Self>, state: &mut State) {
        while !state.shutting_down && state.active.len() < state.settings.max_concurrent {
            let Some((id, start)) = state.queue.pop_front() else {
                return;
            };
            state.active.insert(id.clone(), Active::default());
            let shared = self.clone();
            std::thread::spawn(move || {
                let outcome = shared.run(&id, &start);
                shared.finish(&id, outcome);
            });
        }
    }

    /// Runs a task from the setup to the end of the agent.
    fn run(self: &Arc<Self>, id: &str, start: &Start) -> Result<()> {
        let task = self.state().find(id)?.clone();
        if let (Some(recipe), Start::Prompt(_)) = (task.setup, start) {
            if SetupRecipe::detect(&task.worktree_path) != Some(recipe) {
                return Err(Error::rejected(
                    "The setup does not match the files of the worktree",
                ));
            }
            let (program, arguments) = recipe.command();
            let path = find_tool(program)
                .ok_or_else(|| Error::rejected(format!("{program} was not found")))?;
            let arguments = arguments
                .iter()
                .map(|&argument| argument.to_owned())
                .collect();
            let code = self.execute(&task, TaskStatus::Preparing, path, arguments)?;
            if code != 0 {
                return Err(Error::rejected(format!(
                    "The setup stopped with code {code}"
                )));
            }
        }
        let program = (self.launcher.program)(task.agent).ok_or_else(|| {
            Error::rejected(format!("The {} CLI was not found", task.agent.label()))
        })?;
        let arguments = match start {
            Start::Prompt(prompt) => task.agent.start_arguments(prompt),
            Start::Resume => task.agent.resume_arguments(),
        };
        match self.execute(&task, TaskStatus::Running, program, arguments)? {
            0 => Ok(()),
            code => Err(Error::rejected(format!(
                "The agent stopped with code {code}"
            ))),
        }
    }

    fn execute(
        self: &Arc<Self>,
        task: &AgentTask,
        status: TaskStatus,
        program: PathBuf,
        arguments: Vec<String>,
    ) -> Result<u32> {
        let environment = (self.launcher.environment)();
        let mut state = self.state();
        let terminal = state
            .terminals
            .entry(task.id.clone())
            .or_insert_with(|| Arc::new(Terminal::new(INITIAL_SIZE)))
            .clone();
        let active = state
            .active
            .get_mut(&task.id)
            .filter(|active| !active.stop_requested);
        let active = active.ok_or_else(|| Error::rejected(STOPPED))?;
        let (output, shared, id) = (terminal.clone(), Arc::downgrade(self), task.id.clone());
        let command = PtyCommand {
            program,
            arguments,
            directory: task.worktree_path.clone(),
            environment,
            size: terminal.size(),
        };
        let pty = Arc::new(Pty::spawn(command, move |bytes| {
            let bell = output.feed(bytes);
            if let Some(shared) = shared.upgrade() {
                shared.output(&id, bell);
            }
        })?);
        active.pty = Some(pty.clone());
        terminal.attach(Some(pty.clone()));
        state.find(&task.id)?.set_status(status);
        self.changed(&mut state, &task.id);
        drop(state);
        let code = pty.wait();
        terminal.attach(None);
        Ok(code)
    }

    fn output(&self, id: &str, bell: bool) {
        (self.notify)(AgentEvent::Output(id.to_owned()));
        if !bell {
            return;
        }
        let mut state = self.state();
        let Ok(task) = state.find(id) else { return };
        if !std::mem::replace(&mut task.needs_attention, true) {
            task.record(TaskEventKind::Attention);
            self.changed(&mut state, id);
            (self.notify)(AgentEvent::Attention(id.to_owned()));
        }
    }

    fn finish(self: &Arc<Self>, id: &str, outcome: Result<()>) {
        let mut state = self.state();
        let stopped = state
            .active
            .remove(id)
            .is_some_and(|active| active.stop_requested);
        let shutting_down = state.shutting_down;
        if let Ok(task) = state.find(id) {
            let status = match outcome {
                _ if stopped && shutting_down => TaskStatus::Interrupted,
                _ if stopped => TaskStatus::Stopped,
                Ok(()) => TaskStatus::Completed,
                Err(error) => {
                    task.error = Some(error.to_string().chars().take(500).collect());
                    TaskStatus::Failed
                }
            };
            task.set_status(status);
        }
        self.changed(&mut state, id);
        self.start_queued(&mut state);
    }

    fn wait_until_idle<'a>(
        &'a self,
        state: MutexGuard<'a, State>,
        timeout: Duration,
    ) -> MutexGuard<'a, State> {
        let busy = |state: &mut State| !state.active.is_empty();
        let waited = self.changed.wait_timeout_while(state, timeout, busy);
        waited.unwrap_or_else(PoisonError::into_inner).0
    }

    /// Updates the Git numbers of the active tasks.
    fn refresh_git(&self) {
        let active: Vec<(String, PathBuf)> = {
            let state = self.state();
            let running = state
                .tasks
                .iter()
                .filter(|task| state.active.contains_key(&task.id));
            running
                .map(|task| (task.id.clone(), task.worktree_path.clone()))
                .collect()
        };
        for (id, worktree) in active {
            let Ok(repository) = self.workspace.repository(&worktree) else {
                continue;
            };
            let Ok(status) = repository.status() else {
                continue;
            };
            let mut state = self.state();
            let Ok(task) = state.find(&id) else { continue };
            let new = (status.files.len(), status.ahead, status.behind);
            if (task.changes, task.ahead, task.behind) != new {
                (task.changes, task.ahead, task.behind) = new;
                task.record(TaskEventKind::GitChanged);
                self.changed(&mut state, &id);
            }
        }
    }
}

/// Ends when the sessions are dropped or shut down.
fn poll_git(shared: &Weak<Shared>) {
    while let Some(shared) = shared.upgrade() {
        let deadline = Instant::now() + GIT_POLL;
        {
            // Asleep while nothing runs.
            let mut state = shared.state();
            loop {
                if state.shutting_down {
                    return;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                let waited = shared.changed.wait_timeout(state, left);
                state = waited.unwrap_or_else(PoisonError::into_inner).0;
            }
        }
        shared.refresh_git();
    }
}

fn new_id() -> Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| Error::Io(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Text for a folder or branch name: `Città: fix #3` becomes `citta-fix-3`.
fn slug(text: &str) -> String {
    let mut slug = String::new();
    for character in text
        .nfkd()
        .filter(|character| !('\u{300}'..='\u{36f}').contains(character))
    {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(48);
    match slug.trim_end_matches('-') {
        "" => "task".to_owned(),
        slug => slug.to_owned(),
    }
}

#[cfg(all(test, unix))]
mod tests;
