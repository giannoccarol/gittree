//! Checks on text that reaches Git as an argument or a path. They run before
//! any process starts; checks that need Git live next to the operations.

use crate::error::{Error, Result};
use std::path::{Component, Path};

fn has_line_break_or_nul(value: &str) -> bool {
    value.contains(['\0', '\r', '\n'])
}

/// A revision that Git cannot mistake for an option.
pub fn safe_ref(value: &str) -> Result<()> {
    if value.is_empty()
        || value != value.trim()
        || value.starts_with('-')
        || has_line_break_or_nul(value)
    {
        return Err(Error::rejected(format!("Invalid Git ref: {value}")));
    }
    Ok(())
}

pub fn commit_hash(value: &str) -> Result<()> {
    if !(7..=64).contains(&value.len()) || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::rejected("Invalid commit hash"));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symlinks {
    /// For files that GitTree reads or writes itself.
    Reject,
    /// The path may be a link, but may not go through one. For Git commands and
    /// deletions, which act on the link and not on its target.
    AllowLast,
    /// For names that never reach the file system.
    Allow,
}

/// Returns the path relative to `root`, with `/` separators. Refuses absolute
/// paths, paths that leave the repository and, on request, symbolic links.
pub fn repository_path(root: &Path, path: &str, symlinks: Symlinks) -> Result<String> {
    if path.is_empty() || path.contains('\0') || Path::new(path).is_absolute() {
        return Err(Error::rejected("Invalid repository path"));
    }
    let mut parts: Vec<&str> = Vec::new();
    for component in Path::new(path).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(
                part.to_str()
                    .ok_or_else(|| Error::rejected("Invalid repository path"))?,
            ),
            Component::ParentDir if parts.pop().is_some() => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(Error::rejected("The path is outside the repository"));
            }
        }
    }
    if parts.is_empty() {
        return Err(Error::rejected("The path is outside the repository"));
    }
    let checked = match symlinks {
        Symlinks::Reject => parts.len(),
        Symlinks::AllowLast => parts.len() - 1,
        Symlinks::Allow => 0,
    };
    if checked > 0 {
        let mut current = root.to_path_buf();
        for part in &parts[..checked] {
            current.push(part);
            match current.symlink_metadata() {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(Error::rejected(
                        "Repository paths cannot traverse symbolic links",
                    ));
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(_) => return Err(Error::rejected("Invalid repository path")),
            }
        }
    }
    Ok(parts.join("/"))
}

pub fn tag_name(name: &str) -> Result<()> {
    let forbidden = |c: char| c <= ' ' || c == '\u{7f}' || "~^:?*[]\\".contains(c);
    if name.is_empty()
        || name.len() > 255
        || name.starts_with('-')
        || name.ends_with('.')
        || name.contains("..")
        || name.contains("@{")
        || name.contains(forbidden)
        || name
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.') || part.ends_with(".lock"))
    {
        return Err(Error::rejected("Invalid tag name"));
    }
    Ok(())
}

pub fn remote_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 200
        || name.starts_with('-')
        || name.contains(|c: char| c.is_whitespace() || c == '\0')
    {
        return Err(Error::rejected("Invalid remote name"));
    }
    Ok(())
}

pub fn remote_url(url: &str) -> Result<&str> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || url.len() > 4096
        || trimmed.starts_with('-')
        || has_line_break_or_nul(url)
    {
        return Err(Error::rejected("Invalid remote URL"));
    }
    Ok(trimmed)
}

/// One line of text for a Git setting or a commit header.
pub fn single_line<'a>(value: &'a str, label: &str, max_chars: usize) -> Result<&'a str> {
    let trimmed = value.trim();
    if trimmed.is_empty() || value.chars().count() > max_chars || has_line_break_or_nul(value) {
        return Err(Error::rejected(format!("Invalid Git {label}")));
    }
    Ok(trimmed)
}

pub fn email(value: &str) -> Result<&str> {
    let trimmed = single_line(value, "email", 254)?;
    let valid = trimmed.split_once('@').is_some_and(|(user, host)| {
        !user.is_empty()
            && !host.is_empty()
            && !host.contains('@')
            && !trimmed.contains(|c: char| c.is_whitespace() || c == '<' || c == '>')
    });
    if valid {
        Ok(trimmed)
    } else {
        Err(Error::rejected("Invalid Git email"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs_cannot_be_options_or_contain_control_characters() {
        for bad in [
            "",
            " main",
            "main ",
            "-f",
            "--upload-pack=x",
            "a\nb",
            "a\0b",
        ] {
            assert!(safe_ref(bad).is_err(), "{bad:?}");
        }
        for good in ["main", "HEAD~2", "feat/a", "a..b", "stash@{0}"] {
            assert!(safe_ref(good).is_ok(), "{good:?}");
        }
    }

    #[test]
    fn paths_stay_inside_the_repository() {
        let root = tempfile::tempdir().unwrap();
        let check = |path| repository_path(root.path(), path, Symlinks::Reject);
        for bad in [
            "",
            ".",
            "..",
            "../x",
            "a/../..",
            "a/../../b",
            "/etc/passwd",
            "a\0b",
        ] {
            assert!(check(bad).is_err(), "{bad:?}");
        }
        assert_eq!(check("./a//b/../c.txt").unwrap(), "a/c.txt");
        assert_eq!(check("..name").unwrap(), "..name");
    }

    #[cfg(unix)]
    #[test]
    fn paths_do_not_follow_symbolic_links() {
        let root = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/etc", root.path().join("link")).unwrap();
        let check = |symlinks| repository_path(root.path(), "link/passwd", symlinks);
        assert!(check(Symlinks::Reject).is_err());
        assert!(check(Symlinks::AllowLast).is_err());
        assert_eq!(check(Symlinks::Allow).unwrap(), "link/passwd");
        assert!(repository_path(root.path(), "link", Symlinks::Reject).is_err());
        assert!(repository_path(root.path(), "link", Symlinks::AllowLast).is_ok());
    }

    #[test]
    fn tag_names_follow_git_rules() {
        for bad in [
            "", "-v1", "v 1", "v..1", "v1.", "v1/", "a//b", ".a", "a/.b", "a.lock", "v@{1", "v~1",
            "v[1]",
        ] {
            assert!(tag_name(bad).is_err(), "{bad:?}");
        }
        assert!(tag_name("release/v1.2.0-beta+1").is_ok());
    }

    #[test]
    fn emails_need_one_at_sign() {
        for bad in ["", "a", "a@", "@b", "a@b@c", "a b@c", "<a@b>"] {
            assert!(email(bad).is_err(), "{bad:?}");
        }
        assert_eq!(email(" a@b.c ").unwrap(), "a@b.c");
    }
}
