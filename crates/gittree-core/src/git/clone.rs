use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use super::exec::GitRunner;
use super::network_error::describe_network_error;
use crate::error::{Error, Result};

/// `file:`, `git:` and local paths are refused (ADR-0004).
static REMOTE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?i:https|ssh|git\+ssh)://\S.*|[A-Za-z0-9._-]+@[A-Za-z0-9._-]+:\S+)$").unwrap()
});

pub fn validate_clone_url(url: &str) -> Result<&str> {
    let url = url.trim();
    if url.len() > 4096 || url.contains(char::is_control) || !REMOTE_URL.is_match(url) {
        return Err(Error::rejected(
            "Only remote repository URLs are supported (https, ssh or git@host:path)",
        ));
    }
    Ok(url)
}

/// Clones into a new folder of `parent`, named after the repository.
pub fn clone_repository(url: &str, parent: &Path) -> Result<PathBuf> {
    let url = validate_clone_url(url)?;
    if !parent.is_absolute() || !parent.is_dir() {
        return Err(Error::rejected("Destination folder does not exist"));
    }
    let name = directory_name(url)
        .ok_or_else(|| Error::rejected("Could not determine repository name from URL"))?;
    let target = parent.join(&name);
    if target.symlink_metadata().is_ok() {
        return Err(Error::rejected(format!(
            "Destination already exists: {}",
            target.display()
        )));
    }
    // Git deletes the folder it created when the clone fails.
    GitRunner::new(parent)
        .run_network(&["clone", "--", url, &name])
        .map_err(|error| describe_network_error("Failed to clone", error))?;
    Ok(target)
}

fn directory_name(url: &str) -> Option<String> {
    let last = url.trim_end_matches('/').rsplit(['/', ':']).next()?;
    let name = last
        .strip_suffix(".git")
        .unwrap_or(last)
        .replace(['<', '>', ':', '"', '\\', '|', '?', '*'], "-");
    (!name.is_empty() && name != "." && name != "..").then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_remote_transports_are_accepted() {
        for good in [
            "https://a.b/c.git",
            "ssh://git@a.b/c",
            "git+ssh://a.b/c",
            "git@a.b:c/d.git",
        ] {
            assert!(validate_clone_url(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "/tmp/a",
            "file:///tmp/a",
            "git://a.b/c",
            "http://a.b/c",
            "ext::sh -c x",
            "--upload-pack=x",
            "https://a.b/c\nd",
            "../a",
        ] {
            assert!(validate_clone_url(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_folder_is_named_after_the_repository() {
        assert_eq!(
            directory_name("https://a.b/me/app.git/").as_deref(),
            Some("app")
        );
        assert_eq!(directory_name("git@a.b:app.git").as_deref(), Some("app"));
        assert_eq!(directory_name("https://a.b/..").as_deref(), None);
    }
}
