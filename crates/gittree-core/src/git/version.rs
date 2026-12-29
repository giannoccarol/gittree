//! The installed Git version and the oldest one GitTree supports.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GitVersion(pub u32, pub u32, pub u32);

pub const MINIMUM_GIT_VERSION: GitVersion = GitVersion(2, 45, 1);

impl GitVersion {
    /// Reads `git version 2.45.1.windows.1` and similar.
    pub fn parse(output: &str) -> Option<Self> {
        let version = output
            .split_once("git version ")?
            .1
            .split_whitespace()
            .next()?;
        let mut parts = version.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
        Some(Self(major, minor, patch))
    }

    pub fn is_supported(self) -> bool {
        self >= MINIMUM_GIT_VERSION
    }
}

impl fmt::Display for GitVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// None when Git is missing or answers something unexpected.
pub fn installed_git_version() -> Option<GitVersion> {
    let output = super::exec::GitRunner::new(std::env::temp_dir())
        .run(&["--version"])
        .ok()?;
    GitVersion::parse(&output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_platform_suffixes() {
        assert_eq!(
            GitVersion::parse("git version 2.45.1.windows.1"),
            Some(GitVersion(2, 45, 1))
        );
        assert_eq!(
            GitVersion::parse("git version 2.39 (Apple Git-1)"),
            Some(GitVersion(2, 39, 0))
        );
        assert_eq!(GitVersion::parse("nothing"), None);
    }

    #[test]
    fn compares_numerically() {
        assert!(GitVersion(2, 100, 0).is_supported());
        assert!(MINIMUM_GIT_VERSION.is_supported());
        assert!(!GitVersion(2, 45, 0).is_supported());
    }
}
