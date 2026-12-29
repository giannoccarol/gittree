//! Finds the command line tools GitTree starts for the user.

use std::path::{Path, PathBuf};

/// First executable file with this name in `PATH`. On Windows only programs
/// count: starting a script would need a shell.
pub fn find_program(command: &str) -> Option<PathBuf> {
    let extensions: &[&str] = if cfg!(windows) {
        &["exe", "com"]
    } else {
        &[""]
    };
    let found = in_path(command, extensions);
    if !cfg!(windows) {
        return found.into_iter().next();
    }
    // Copies inside packaged applications cannot be started from outside.
    let usable = found.iter().find(|path| {
        let path = path.to_string_lossy().to_lowercase();
        !path.contains("\\windowsapps\\") && !path.contains("\\resources\\")
    });
    usable
        .cloned()
        .or_else(|| installed_elsewhere(command))
        .or_else(|| found.first().cloned())
}

/// Like `find_program`, but accepts the scripts package managers install on
/// Windows. Only for fixed arguments.
pub fn find_tool(command: &str) -> Option<PathBuf> {
    let extensions: &[&str] = if cfg!(windows) {
        &["exe", "cmd", "bat"]
    } else {
        &[""]
    };
    in_path(command, extensions).into_iter().next()
}

fn in_path(command: &str, extensions: &[&str]) -> Vec<PathBuf> {
    let directories = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&directories)
        .filter(|directory| directory.is_absolute())
        .flat_map(|directory| {
            extensions
                .iter()
                .map(move |extension| directory.join(command).with_extension(extension))
        })
        .filter(|path| is_executable(path))
        .collect()
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Windows installations that do not add themselves to `PATH`.
fn installed_elsewhere(command: &str) -> Option<PathBuf> {
    let variable = |name| std::env::var_os(name).map(PathBuf::from);
    match command {
        "opencode" => {
            let modules = variable("APPDATA")?.join("npm").join("node_modules");
            let path = modules.join("opencode-ai").join("bin").join("opencode.exe");
            is_executable(&path).then_some(path)
        }
        "codex" => {
            let root = variable("LOCALAPPDATA")?
                .join("OpenAI")
                .join("Codex")
                .join("bin");
            let versions = std::fs::read_dir(root).ok()?.flatten();
            let programs = versions.map(|entry| entry.path().join("codex.exe"));
            programs
                .filter(|path| is_executable(path))
                .max_by_key(|path| path.metadata().and_then(|file| file.modified()).ok())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_is_found_and_nonsense_is_not() {
        assert!(find_program("git").is_some_and(|path| path.is_absolute()));
        assert!(find_tool("git").is_some());
        assert_eq!(find_program("gittree-no-such-program"), None);
    }
}
