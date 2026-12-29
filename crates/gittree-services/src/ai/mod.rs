//! Texts written by the AI provider of the user (ADR-0007). Nothing is sent
//! unless the user asks for a text.

mod opencode;
mod output;
mod prompts;
mod providers;
mod settings;

pub use output::{AiText, HistoryMatch};
pub use settings::{AiProvider, AiSettings, LanguageChoice};

use gittree_core::git::{Repository, Side};
use gittree_core::validate::commit_hash;
use gittree_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::http::HttpClient;
use crate::vault::Vault;
use output::{parse_matches, parse_text};

/// Part of a diff that is sent at most.
const DIFF_LIMIT: usize = 24 * 1024;
const VAULT_ENTRY: &str = "ai";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Italian,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Secret {
    api_key: String,
}

pub struct AiService {
    file: PathBuf,
    vault: Arc<Vault>,
    http: Arc<dyn HttpClient>,
    settings: Mutex<AiSettings>,
}

impl AiService {
    pub fn new(file: impl Into<PathBuf>, vault: Arc<Vault>, http: Arc<dyn HttpClient>) -> Self {
        let file = file.into();
        let settings = Mutex::new(AiSettings::load(&file));
        Self {
            file,
            vault,
            http,
            settings,
        }
    }

    pub fn settings(&self) -> AiSettings {
        self.settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn set_settings(&self, settings: AiSettings) -> Result<()> {
        let settings = settings.validated()?;
        settings.save(&self.file)?;
        *self.settings.lock().unwrap_or_else(PoisonError::into_inner) = settings;
        Ok(())
    }

    pub fn has_key(&self) -> Result<bool> {
        Ok(self.key()?.is_some())
    }

    pub fn set_key(&self, key: &str) -> Result<()> {
        let key = key.trim();
        if !(4..=400).contains(&key.len()) || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(Error::rejected("Invalid API key"));
        }
        self.vault.set_account(
            VAULT_ENTRY,
            &Secret {
                api_key: key.to_owned(),
            },
        )
    }

    pub fn remove_key(&self) -> Result<()> {
        self.vault.remove_account(VAULT_ENTRY)
    }

    /// Variables that let the agent CLIs use the same key.
    pub fn agent_environment(&self) -> Vec<(String, String)> {
        // Agents have their own accounts, so a locked keyring does not stop them.
        let Ok(Some(key)) = self.key() else {
            return Vec::new();
        };
        self.settings().environment(&key)
    }

    /// Describes the staged changes, or all changes when nothing is staged.
    pub fn commit_message(
        &self,
        repository: &Repository,
        hint: &str,
        language: Language,
    ) -> Result<AiText> {
        let diff = working_diff(repository)?;
        let answer = self.ask(&prompts::commit(
            &diff,
            &shorten(hint, 500),
            self.language(language),
        ))?;
        parse_text(&answer, 200)
    }

    pub fn explain_changes(&self, repository: &Repository, language: Language) -> Result<AiText> {
        let diff = working_diff(repository)?;
        parse_text(
            &self.ask(&prompts::changes(&diff, self.language(language)))?,
            140,
        )
    }

    pub fn explain_conflict(
        &self,
        repository: &Repository,
        path: &str,
        block: &str,
        language: Language,
    ) -> Result<AiText> {
        let file = repository.read_conflict(path)?;
        let block = file
            .blocks
            .iter()
            .find(|candidate| candidate.id == block)
            .ok_or_else(|| Error::rejected("The conflict is no longer in the file"))?;
        let side = |text: &str| shorten(text, DIFF_LIMIT);
        let prompt = prompts::conflict(
            path,
            &side(block.base.as_deref().unwrap_or_default()),
            &side(&block.current),
            &side(&block.incoming),
            self.language(language),
        );
        parse_text(&self.ask(&prompt)?, 200)
    }

    pub fn explain_commit(
        &self,
        repository: &Repository,
        hash: &str,
        language: Language,
    ) -> Result<AiText> {
        let commit = repository.commit_detail(hash)?;
        let message = shorten(&format!("{}\n\n{}", commit.subject, commit.body), 2000);
        let prompt = prompts::explain_commit(
            message.trim(),
            &commit.author_name,
            &day(commit.date),
            &shorten(&commit.diff.text, DIFF_LIMIT),
            self.language(language),
        );
        parse_text(&self.ask(&prompt)?, 200)
    }

    /// Looks for commits that answer a question. The model can only choose
    /// among the last 300.
    pub fn search_history(
        &self,
        repository: &Repository,
        question: &str,
        language: Language,
    ) -> Result<Vec<HistoryMatch>> {
        let question = shorten(question.trim(), 300);
        if question.chars().count() < 3 {
            return Err(Error::rejected("Enter a longer search question"));
        }
        let commits = repository.log(None, 300)?;
        if commits.is_empty() {
            return Ok(Vec::new());
        }
        let prompt = prompts::history_search(&question, &commits, self.language(language));
        Ok(parse_matches(&self.ask(&prompt)?, &commits))
    }

    /// Tells the story of a file from its blame.
    pub fn explain_file(
        &self,
        repository: &Repository,
        path: &str,
        hash: &str,
        language: Language,
    ) -> Result<AiText> {
        commit_hash(hash)?;
        let rows = repository.blame(path, hash)?;
        if rows.is_empty() {
            return Err(Error::rejected("The file has no history to explain"));
        }
        let prompt = prompts::file_history(path, hash, &rows, self.language(language));
        parse_text(&self.ask(&prompt)?, 200)
    }

    pub fn pull_request_description(
        &self,
        repository: &Repository,
        source: &str,
        target: &str,
        hint: &str,
        language: Language,
    ) -> Result<AiText> {
        let comparison = repository.compare_branches(target, source, 30)?;
        let prompt = prompts::pull_request(
            &shorten(&comparison.diff.text, DIFF_LIMIT),
            &comparison.commits,
            &shorten(hint, 500),
            self.language(language),
        );
        parse_text(&self.ask(&prompt)?, 256)
    }

    /// Asks for one word with settings that may not be saved yet. Returns the
    /// answer.
    pub fn test_connection(&self, settings: AiSettings) -> Result<String> {
        let answer = self.ask_with(&settings.validated()?, "Reply with exactly: OK")?;
        Ok(shorten(answer.trim(), 120))
    }

    fn ask(&self, prompt: &str) -> Result<String> {
        self.ask_with(&self.settings(), prompt)
    }

    fn ask_with(&self, settings: &AiSettings, prompt: &str) -> Result<String> {
        if settings.provider == AiProvider::OpenCode {
            return opencode::ask(prompt, &settings.model);
        }
        let key = self
            .key()?
            .ok_or_else(|| Error::rejected("Configure the AI API key in Settings first"))?;
        match settings.provider {
            AiProvider::Anthropic => {
                providers::anthropic(&*self.http, &key, &settings.model, prompt)
            }
            _ => providers::openai(&*self.http, settings, &key, prompt),
        }
    }

    fn key(&self) -> Result<Option<String>> {
        Ok(self
            .vault
            .account::<Secret>(VAULT_ENTRY)?
            .map(|secret| secret.api_key))
    }

    /// The language chosen in the settings, or the one of the interface.
    fn language(&self, interface: Language) -> Language {
        match self.settings().language {
            LanguageChoice::Auto => interface,
            LanguageChoice::En => Language::English,
            LanguageChoice::It => Language::Italian,
        }
    }
}

fn working_diff(repository: &Repository) -> Result<String> {
    for side in [Side::Staged, Side::Unstaged] {
        let diff = repository.changes_diff(side, DIFF_LIMIT)?;
        if !diff.text.trim().is_empty() {
            let note = if diff.truncated { TRUNCATED } else { "" };
            return Ok(format!("{}{note}", diff.text));
        }
    }
    Err(Error::rejected("There are no changes to describe"))
}

const TRUNCATED: &str = "\n\n... truncated ...";

fn shorten(text: &str, limit: usize) -> String {
    match text.len() <= limit {
        true => text.to_owned(),
        false => format!("{}{TRUNCATED}", &text[..text.floor_char_boundary(limit)]),
    }
}

fn day(seconds: i64) -> String {
    jiff::Timestamp::from_second(seconds)
        .map(|time| time.strftime("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
