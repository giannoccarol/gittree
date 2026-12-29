use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::executables::find_program;

/// The agents GitTree can start. The interface only chooses one of these:
/// programs and options are fixed here (ADR-0005).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Codex,
    Claude,
    OpenCode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInfo {
    pub kind: AgentKind,
    pub available: bool,
    pub version: String,
}

impl AgentKind {
    pub const ALL: [Self; 3] = [Self::Codex, Self::Claude, Self::OpenCode];

    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::OpenCode => "OpenCode",
        }
    }

    /// As GitTree 1.x writes it, and the name of the program.
    pub fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::OpenCode => "opencode",
        }
    }

    pub fn program(self) -> Option<PathBuf> {
        find_program(self.id())
    }

    pub(super) fn start_arguments(self, prompt: &str) -> Vec<String> {
        match self {
            // `--` keeps a prompt that starts with a dash from being an option.
            Self::Codex | Self::Claude => vec!["--".to_owned(), prompt.to_owned()],
            Self::OpenCode => vec![format!("--prompt={prompt}")],
        }
    }

    pub(super) fn resume_arguments(self) -> Vec<String> {
        let arguments: &[&str] = match self {
            Self::Codex => &["resume", "--last"],
            Self::Claude | Self::OpenCode => &["--continue"],
        };
        arguments
            .iter()
            .map(|&argument| argument.to_owned())
            .collect()
    }
}

/// Looks for the installed agents. Takes up to three seconds.
pub fn detect_agents() -> Vec<AgentInfo> {
    std::thread::scope(|scope| {
        let threads = AgentKind::ALL.map(|kind| (kind, scope.spawn(move || version(kind))));
        threads
            .map(|(kind, thread)| {
                let version = thread.join().unwrap_or_default();
                let available = version.is_some();
                AgentInfo {
                    kind,
                    available,
                    version: version.unwrap_or_default(),
                }
            })
            .into()
    })
}

/// None when the program is missing or does not start.
fn version(kind: AgentKind) -> Option<String> {
    let mut command = std::process::Command::new(kind.program()?);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let mut child = command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Ok(Some(_)) => {
                let output = child.wait_with_output().ok()?;
                let text = String::from_utf8_lossy(&output.stdout).into_owned();
                let line = text.lines().next().unwrap_or_default().trim();
                return Some(line.chars().take(120).collect());
            }
            Err(_) => return None,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}
