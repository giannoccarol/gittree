//! `agent-workspace.json`: settings and task list, in the format of GitTree
//! 1.x. Prompts and terminal output are never written.

use gittree_core::{Error, Result};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

use super::{AgentKind, SetupRecipe};
use crate::storage::write_atomically;

const MAX_EVENTS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentSettings {
    pub agents_enabled: bool,
    /// Where new worktrees go. Empty until the user chooses it.
    pub worktree_root: PathBuf,
    pub max_concurrent: usize,
    #[serde(deserialize_with = "known_agents")]
    pub enabled_adapters: Vec<AgentKind>,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            agents_enabled: true,
            worktree_root: PathBuf::new(),
            max_concurrent: 4,
            enabled_adapters: AgentKind::ALL.to_vec(),
        }
    }
}

fn known_agents<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<AgentKind>, D::Error> {
    let values = Vec::<Value>::deserialize(deserializer)?;
    Ok(values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Queued,
    Preparing,
    Running,
    Stopping,
    Completed,
    Failed,
    Stopped,
    /// GitTree was closed while the agent was working.
    Interrupted,
    Archived,
}

impl TaskStatus {
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Preparing | Self::Running | Self::Stopping
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskEventKind {
    Queued,
    Preparing,
    Running,
    Stopping,
    Completed,
    Failed,
    Stopped,
    Interrupted,
    Archived,
    Attention,
    GitChanged,
}

impl From<TaskStatus> for TaskEventKind {
    fn from(status: TaskStatus) -> Self {
        match status {
            TaskStatus::Queued => Self::Queued,
            TaskStatus::Preparing => Self::Preparing,
            TaskStatus::Running => Self::Running,
            TaskStatus::Stopping => Self::Stopping,
            TaskStatus::Completed => Self::Completed,
            TaskStatus::Failed => Self::Failed,
            TaskStatus::Stopped => Self::Stopped,
            TaskStatus::Interrupted => Self::Interrupted,
            TaskStatus::Archived => Self::Archived,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEvent {
    #[serde(rename = "type")]
    pub kind: TaskEventKind,
    pub timestamp: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTask {
    pub id: String,
    pub repository_path: PathBuf,
    pub worktree_path: PathBuf,
    pub title: String,
    #[serde(default)]
    pub branch: String,
    #[serde(rename = "adapterId")]
    pub agent: AgentKind,
    #[serde(rename = "setupRecipeId", default, deserialize_with = "known_recipe")]
    pub setup: Option<SetupRecipe>,
    pub status: TaskStatus,
    #[serde(default)]
    pub needs_attention: bool,
    /// Changed files in the worktree.
    #[serde(rename = "wip", default)]
    pub changes: usize,
    #[serde(default)]
    pub ahead: u32,
    #[serde(default)]
    pub behind: u32,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, deserialize_with = "known_events")]
    pub events: Vec<TaskEvent>,
}

fn known_recipe<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<SetupRecipe>, D::Error> {
    // GitTree 1.x writes "" for none.
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).ok())
}

fn known_events<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<TaskEvent>, D::Error> {
    let values = Vec::<Value>::deserialize(deserializer)?;
    Ok(values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

impl AgentTask {
    pub(super) fn record(&mut self, kind: TaskEventKind) {
        self.updated_at = timestamp();
        self.events.push(TaskEvent {
            kind,
            timestamp: self.updated_at.clone(),
        });
        let extra = self.events.len().saturating_sub(MAX_EVENTS);
        self.events.drain(..extra);
    }

    pub(super) fn set_status(&mut self, status: TaskStatus) {
        self.status = status;
        self.record(status.into());
    }
}

pub(super) fn timestamp() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%S.%3fZ")
        .to_string()
}

pub(super) fn load(file: &Path) -> (AgentSettings, Vec<AgentTask>) {
    let stored: Value = std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut settings: AgentSettings =
        serde_json::from_value(stored["settings"].clone()).unwrap_or_default();
    settings.max_concurrent = settings.max_concurrent.clamp(1, 32);
    let tasks = stored["tasks"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter();
    let mut tasks: Vec<AgentTask> = tasks
        .filter_map(|task| serde_json::from_value(task).ok())
        .collect();
    for task in tasks.iter_mut().filter(|task| task.status.is_active()) {
        task.status = TaskStatus::Interrupted;
    }
    (settings, tasks)
}

pub(super) fn save(file: &Path, settings: &AgentSettings, tasks: &[AgentTask]) -> Result<()> {
    let content = serde_json::json!({ "version": 1, "settings": settings, "tasks": tasks });
    let json = serde_json::to_vec_pretty(&content).map_err(|error| Error::Io(error.to_string()))?;
    write_atomically(file, &json)
}
