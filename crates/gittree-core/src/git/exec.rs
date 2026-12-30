//! Runs the installed `git` with argv arrays, never through a shell.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};

/// Seconds a network command may stay silent before GitTree stops it.
pub const DEFAULT_NETWORK_TIMEOUT_SECONDS: u64 = 300;
/// Git config key (any scope) that overrides the timeout; `0` disables it.
pub const NETWORK_TIMEOUT_CONFIG_KEY: &str = "gittree.networkTimeout";

const MAX_NETWORK_TIMEOUT_SECONDS: u64 = 24 * 60 * 60;
const NETWORK_SUBCOMMANDS: [&str; 4] = ["fetch", "pull", "push", "ls-remote"];
const TERMINATION_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Default)]
pub struct RawOutput {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub truncated: bool,
}

/// Text cut at the last complete line when it exceeded the requested size.
/// It can be very long, so who shows it shares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedText {
    pub text: Arc<String>,
    pub truncated: bool,
}

#[derive(Default)]
struct RunOptions<'a> {
    env: &'a [(&'a str, &'a str)],
    input: Option<&'a [u8]>,
    max_stdout: Option<usize>,
    /// Longest silence allowed. The whole process tree is stopped after it.
    idle: Option<Duration>,
}

/// Runs Git commands inside one directory.
#[derive(Debug, Clone)]
pub struct GitRunner {
    root: PathBuf,
}

impl GitRunner {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Runs a command and returns its standard output. Network commands get
    /// prompt suppression and the inactivity timeout without the caller asking.
    pub fn run(&self, args: &[&str]) -> Result<String> {
        if args
            .first()
            .is_some_and(|name| NETWORK_SUBCOMMANDS.contains(name))
        {
            return self.run_network(args);
        }
        into_text(args, self.execute(args, RunOptions::default())?)
    }

    pub fn run_with_env(&self, args: &[&str], env: &[(&str, &str)]) -> Result<String> {
        into_text(
            args,
            self.execute(
                args,
                RunOptions {
                    env,
                    ..Default::default()
                },
            )?,
        )
    }

    /// Feeds `input` to the command, which keeps long lists off the command line.
    pub fn run_with_input(&self, args: &[&str], input: &str) -> Result<String> {
        let options = RunOptions {
            input: Some(input.as_bytes()),
            ..Default::default()
        };
        into_text(args, self.execute(args, options)?)
    }

    /// Returns the outcome whatever the exit code is.
    pub fn output(&self, args: &[&str], env: &[(&str, &str)]) -> Result<RawOutput> {
        self.execute(
            args,
            RunOptions {
                env,
                ..Default::default()
            },
        )
    }

    /// True for exit code 0, false for 1, an error for everything else.
    pub fn test(&self, args: &[&str]) -> Result<bool> {
        let output = self.execute(args, RunOptions::default())?;
        match output.code {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(failure(args, &output)),
        }
    }

    /// Keeps at most `max_bytes` of the output and stops Git beyond that, so a
    /// huge diff is never held in memory.
    pub fn run_bounded(&self, args: &[&str], max_bytes: usize) -> Result<BoundedText> {
        let options = RunOptions {
            max_stdout: Some(max_bytes),
            ..Default::default()
        };
        let output = self.execute(args, options)?;
        if !output.truncated {
            return Ok(BoundedText {
                text: Arc::new(into_text(args, output)?),
                truncated: false,
            });
        }
        let end = output
            .stdout
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        let text = String::from_utf8_lossy(&output.stdout[..end]).into_owned();
        Ok(BoundedText {
            text: Arc::new(text),
            truncated: true,
        })
    }

    /// For commands that reach a remote through a subcommand, like `submodule`.
    ///
    /// Git stays silent on a pipe unless asked for progress, and a long
    /// transfer would look like a remote that does not answer.
    pub(super) fn run_network(&self, args: &[&str]) -> Result<String> {
        let mut args = args.to_vec();
        match args.first() {
            Some(&("fetch" | "pull" | "push" | "clone")) => args.insert(1, "--progress"),
            Some(&"submodule") => args.insert(2, "--progress"),
            _ => {}
        }
        let args = args.as_slice();
        let seconds = self.network_timeout_seconds();
        let options = RunOptions {
            env: &[("GIT_TERMINAL_PROMPT", "0")],
            idle: (seconds > 0).then(|| Duration::from_secs(seconds)),
            ..Default::default()
        };
        into_text(args, self.execute(args, options)?)
    }

    fn network_timeout_seconds(&self) -> u64 {
        self.execute(
            &["config", "--get", NETWORK_TIMEOUT_CONFIG_KEY],
            RunOptions::default(),
        )
        .map(|output| parse_network_timeout(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or(DEFAULT_NETWORK_TIMEOUT_SECONDS)
    }

    fn execute(&self, args: &[&str], options: RunOptions<'_>) -> Result<RawOutput> {
        let mut command = Command::new("git");
        command
            .args(args)
            .current_dir(&self.root)
            .envs(options.env.iter().copied())
            .stdin(if options.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        platform::hide_window(&mut command);
        if options.idle.is_some() {
            platform::isolate(&mut command);
        }
        let mut child = command
            .spawn()
            .map_err(|error| Error::Io(format!("Could not run git: {error}")))?;

        if let (Some(input), Some(mut stdin)) = (options.input, child.stdin.take()) {
            let input = input.to_vec();
            // Git may exit before it reads everything; its exit code tells why.
            thread::spawn(move || drop(stdin.write_all(&input)));
        }

        let (sender, receiver) = mpsc::channel();
        if let Some(stdout) = child.stdout.take() {
            forward(stdout, true, sender.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            forward(stderr, false, sender.clone());
        }
        drop(sender);

        let mut output = RawOutput::default();
        loop {
            let received = match options.idle {
                Some(idle) => receiver.recv_timeout(idle),
                None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match received {
                Ok((true, chunk)) => {
                    let room = options.max_stdout.map(|max| max - output.stdout.len());
                    if room.is_some_and(|room| chunk.len() > room) {
                        output.stdout.extend_from_slice(&chunk[..room.unwrap_or(0)]);
                        output.truncated = true;
                        terminate(&mut child);
                        return Ok(output);
                    }
                    output.stdout.extend_from_slice(&chunk);
                }
                Ok((false, chunk)) => output.stderr.extend_from_slice(&chunk),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    terminate(&mut child);
                    return Err(Error::NetworkTimeout {
                        command: format!("git {}", args.first().unwrap_or(&"")),
                        seconds: options.idle.unwrap_or_default().as_secs(),
                    });
                }
            }
        }
        output.code = child.wait()?.code();
        Ok(output)
    }
}

/// Empty or malformed values fall back to the default, so a typo never
/// disables the safety net.
pub fn parse_network_timeout(value: &str) -> u64 {
    let text = value.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return DEFAULT_NETWORK_TIMEOUT_SECONDS;
    }
    text.parse()
        .unwrap_or(u64::MAX)
        .min(MAX_NETWORK_TIMEOUT_SECONDS)
}

fn forward(
    mut source: impl Read + Send + 'static,
    stdout: bool,
    to: mpsc::Sender<(bool, Vec<u8>)>,
) {
    thread::spawn(move || {
        let mut buffer = vec![0; 64 * 1024];
        loop {
            match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(size) => {
                    if to.send((stdout, buffer[..size].to_vec())).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });
}

fn into_text(args: &[&str], output: RawOutput) -> Result<String> {
    if output.code != Some(0) {
        return Err(failure(args, &output));
    }
    Ok(match String::from_utf8(output.stdout) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    })
}

fn failure(args: &[&str], output: &RawOutput) -> Error {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let parts: Vec<&str> = [stdout.trim(), stderr.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    let message = if parts.is_empty() {
        let name = args.first().unwrap_or(&"");
        match output.code {
            Some(code) => format!("git {name} exited with code {code}"),
            None => format!("git {name} was interrupted"),
        }
    } else {
        parts.join("\n")
    };
    Error::Git {
        code: output.code,
        message,
    }
}

/// Asks the process to stop, so Git can remove its lock files, then forces it.
fn terminate(child: &mut Child) {
    platform::stop_tree(child);
    let deadline = Instant::now() + TERMINATION_GRACE;
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(unix)]
mod platform {
    use nix::sys::signal::{Signal, kill, killpg};
    use nix::unistd::{Pid, getpgid};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    pub fn hide_window(_command: &mut Command) {}

    /// Own process group, so `git pull` stops together with its inner fetch.
    pub fn isolate(command: &mut Command) {
        command.process_group(0);
    }

    pub fn stop_tree(child: &mut Child) {
        let Ok(id) = i32::try_from(child.id()) else {
            return;
        };
        let pid = Pid::from_raw(id);
        let _ = if getpgid(Some(pid)) == Ok(pid) {
            killpg(pid, Signal::SIGTERM)
        } else {
            kill(pid, Signal::SIGTERM)
        };
    }
}

#[cfg(windows)]
mod platform {
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn hide_window(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    pub fn isolate(_command: &mut Command) {}

    pub fn stop_tree(child: &mut Child) {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runner() -> (tempfile::TempDir, GitRunner) {
        let directory = tempfile::tempdir().unwrap();
        let runner = GitRunner::new(directory.path());
        runner.run(&["init", "-q"]).unwrap();
        (directory, runner)
    }

    #[test]
    fn malformed_timeouts_keep_the_default() {
        for value in ["", "  ", "abc", "-1", "1.5", "10s"] {
            assert_eq!(
                parse_network_timeout(value),
                DEFAULT_NETWORK_TIMEOUT_SECONDS,
                "{value:?}"
            );
        }
        assert_eq!(parse_network_timeout(" 45\n"), 45);
        assert_eq!(parse_network_timeout("0"), 0);
        assert_eq!(
            parse_network_timeout("99999999999999999999999"),
            MAX_NETWORK_TIMEOUT_SECONDS
        );
    }

    #[test]
    fn failures_carry_the_git_message_and_exit_code() {
        let (_directory, git) = runner();
        let error = git.run(&["rev-parse", "--verify", "missing"]).unwrap_err();
        assert_eq!(error.exit_code(), Some(128));
        assert!(!error.to_string().is_empty());
    }

    #[test]
    fn input_larger_than_a_pipe_buffer_does_not_deadlock() {
        let (_directory, git) = runner();
        let input = "x".repeat(4 * 1024 * 1024);
        let hash = git
            .run_with_input(&["hash-object", "-w", "--stdin"], &input)
            .unwrap();
        assert_eq!(
            git.run(&["cat-file", "blob", hash.trim()]).unwrap().len(),
            input.len()
        );
    }

    #[test]
    fn bounded_output_is_cut_at_a_line_boundary() {
        let (_directory, git) = runner();
        let input = "0123456789\n".repeat(100_000);
        let hash = git
            .run_with_input(&["hash-object", "-w", "--stdin"], &input)
            .unwrap();
        let cut = git
            .run_bounded(&["cat-file", "blob", hash.trim()], 1000)
            .unwrap();
        assert!(cut.truncated);
        assert_eq!(cut.text.len(), 990);
        let whole = git
            .run_bounded(&["cat-file", "blob", hash.trim()], input.len())
            .unwrap();
        assert!(!whole.truncated);
        assert_eq!(whole.text.len(), input.len());
    }

    #[cfg(unix)]
    #[test]
    fn a_silent_remote_is_stopped_after_the_timeout() {
        let (directory, git) = runner();
        git.run(&["config", NETWORK_TIMEOUT_CONFIG_KEY, "1"])
            .unwrap();
        git.run(&["config", "core.sshCommand", "sleep 60 #"])
            .unwrap();
        git.run(&["remote", "add", "origin", "ssh://example.invalid/repo.git"])
            .unwrap();
        let started = Instant::now();
        let error = git.run(&["fetch", "origin"]).unwrap_err();
        assert_eq!(
            error,
            Error::NetworkTimeout {
                command: "git fetch".into(),
                seconds: 1
            }
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        drop(directory);
    }
}
