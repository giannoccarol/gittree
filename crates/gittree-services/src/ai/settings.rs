use gittree_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use url::Url;

use crate::http::is_loopback;
use crate::storage::write_atomically;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiProvider {
    /// The local OpenCode CLI with its own account.
    #[default]
    OpenCode,
    /// Any server with the OpenAI chat API.
    OpenAi,
    Anthropic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguageChoice {
    /// The language of the interface.
    #[default]
    Auto,
    En,
    It,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiSettings {
    pub provider: AiProvider,
    /// Only for `OpenAi`.
    pub base_url: String,
    pub model: String,
    pub language: LanguageChoice,
}

/// Same format as GitTree 1.x.
#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    settings: AiSettings,
}

impl AiSettings {
    pub(super) fn load(file: &Path) -> Self {
        let Ok(bytes) = std::fs::read(file) else {
            return Self::default();
        };
        let stored = serde_json::from_slice::<File>(&bytes)
            .map_err(|error| Error::Io(error.to_string()))
            .and_then(|file| file.settings.validated());
        stored.unwrap_or_else(|error| {
            log::warn!("The AI settings are not valid: {error}");
            Self::default()
        })
    }

    pub(super) fn save(&self, file: &Path) -> Result<()> {
        let json = serde_json::to_vec_pretty(&File {
            version: 1,
            settings: self.clone(),
        })
        .map_err(|error| Error::Io(error.to_string()))?;
        write_atomically(file, &json)
    }

    pub(super) fn validated(mut self) -> Result<Self> {
        self.base_url = self.base_url.trim().to_owned();
        self.model = self.model.trim().to_owned();
        if self.base_url.len() > 2048 || self.model.len() > 200 {
            return Err(Error::rejected("The address or the model name is too long"));
        }
        // The OpenCode CLI would read it as an option.
        if self.model.starts_with('-') || self.model.contains(char::is_control) {
            return Err(Error::rejected("Invalid model name"));
        }
        if self.provider == AiProvider::OpenAi {
            let url = Url::parse(&self.base_url)
                .map_err(|_| Error::rejected("Enter the base address of the AI provider"))?;
            if url.scheme() != "https" && !(url.scheme() == "http" && is_loopback(&self.base_url)) {
                return Err(Error::rejected(
                    "The AI address must use HTTPS (or HTTP on this computer)",
                ));
            }
        }
        if self.provider != AiProvider::OpenCode && self.model.is_empty() {
            return Err(Error::rejected("Enter the model to use"));
        }
        Ok(self)
    }

    pub(super) fn environment(&self, key: &str) -> Vec<(String, String)> {
        let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        if self.provider == AiProvider::Anthropic {
            return vec![pair("ANTHROPIC_API_KEY", key)];
        }
        if self.base_url.to_lowercase().contains("deepseek") {
            return vec![pair("DEEPSEEK_API_KEY", key)];
        }
        let mut variables = vec![pair("OPENAI_API_KEY", key)];
        if !self.base_url.is_empty() {
            variables.push(pair("OPENAI_BASE_URL", &self.base_url));
        }
        variables
    }
}
