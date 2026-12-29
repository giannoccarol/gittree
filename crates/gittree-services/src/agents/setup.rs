//! Installs the dependencies of a new worktree, exactly as its lock file says.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SetupRecipe {
    #[serde(rename = "bun-frozen")]
    Bun,
    #[serde(rename = "pnpm-frozen")]
    Pnpm,
    #[serde(rename = "yarn-immutable")]
    Yarn,
    #[serde(rename = "npm-ci")]
    Npm,
}

impl SetupRecipe {
    pub fn detect(directory: &Path) -> Option<Self> {
        let recipes: [(Self, &[&str]); 4] = [
            (Self::Bun, &["bun.lock", "bun.lockb"]),
            (Self::Pnpm, &["pnpm-lock.yaml"]),
            (Self::Yarn, &["yarn.lock"]),
            (Self::Npm, &["package-lock.json", "npm-shrinkwrap.json"]),
        ];
        let present = |files: &[&str]| files.iter().any(|file| directory.join(file).is_file());
        recipes
            .into_iter()
            .find_map(|(recipe, files)| present(files).then_some(recipe))
    }

    /// Program and arguments.
    pub fn command(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Bun => ("bun", &["install", "--frozen-lockfile"]),
            Self::Pnpm => ("pnpm", &["install", "--frozen-lockfile"]),
            Self::Yarn => ("yarn", &["install", "--immutable"]),
            Self::Npm => ("npm", &["ci"]),
        }
    }
}
