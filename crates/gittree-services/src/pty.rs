//! Processes that run in a terminal.

use gittree_core::{Error, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, native_pty_system};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, PoisonError, mpsc};
use std::time::Duration;

/// Time given to the last output after the process ended: a grandchild that
/// stays in the terminal must not hold everything up.
const DRAIN: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtySize {
    pub columns: u16,
    pub rows: u16,
}

impl From<PtySize> for portable_pty::PtySize {
    fn from(size: PtySize) -> Self {
        Self {
            rows: size.rows.max(1),
            cols: size.columns.max(1),
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PtyCommand {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub directory: PathBuf,
    /// Added to the environment of GitTree.
    pub environment: Vec<(String, String)>,
    pub size: PtySize,
}

pub struct Pty {
    master: Mutex<Box<dyn MasterPty + Send>>,
    /// Input goes through a thread: a process that does not read its input
    /// must not block the interface.
    input: mpsc::Sender<Vec<u8>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    process: Option<u32>,
    exit: std::sync::Arc<Exit>,
}

#[derive(Default)]
struct Exit {
    code: Mutex<Option<u32>>,
    changed: Condvar,
}

impl Pty {
    /// Starts a process. `on_output` runs on its own thread.
    pub fn spawn(
        command: PtyCommand,
        mut on_output: impl FnMut(&[u8]) + Send + 'static,
    ) -> Result<Self> {
        let failed = |error: anyhow::Error| Error::Io(format!("Could not start: {error}"));
        let pair = native_pty_system()
            .openpty(command.size.into())
            .map_err(failed)?;
        let mut builder = CommandBuilder::new(&command.program);
        builder.args(&command.arguments);
        builder.cwd(&command.directory);
        builder.env("TERM", "xterm-256color");
        builder.env("COLORTERM", "truecolor");
        for (name, value) in &command.environment {
            builder.env(name, value);
        }
        let mut child = pair.slave.spawn_command(builder).map_err(failed)?;
        // The terminal closes when the last process lets go of this side.
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(failed)?;
        let mut writer = pair.master.take_writer().map_err(failed)?;
        let killer = Mutex::new(child.clone_killer());
        let process = child.process_id();

        let (input, pending) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            while let Ok(bytes) = pending.recv() {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let (drained, end_of_output) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _drained = drained;
            let mut buffer = [0; 16 * 1024];
            // On Linux the end of a terminal is an error, not an empty read.
            while let Ok(count @ 1..) = reader.read(&mut buffer) {
                on_output(&buffer[..count]);
            }
        });
        let exit = std::sync::Arc::new(Exit::default());
        let ended = exit.clone();
        std::thread::spawn(move || {
            let code = child.wait().map_or(1, |status| status.exit_code());
            let _ = end_of_output.recv_timeout(DRAIN);
            *ended.code.lock().unwrap_or_else(PoisonError::into_inner) = Some(code);
            ended.changed.notify_all();
        });
        Ok(Self {
            master: Mutex::new(pair.master),
            input,
            killer,
            process,
            exit,
        })
    }

    /// Never blocks. Input for a process that ended is ignored.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.input.send(bytes.into());
    }

    pub fn resize(&self, size: PtySize) {
        let master = self.master.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = master.resize(size.into()) {
            log::debug!("Could not resize the terminal: {error}");
        }
    }

    /// Exit code, once the process ended and its output was delivered.
    pub fn wait(&self) -> u32 {
        loop {
            if let Some(code) = self.wait_timeout(Duration::from_secs(3600)) {
                return code;
            }
        }
    }

    pub fn wait_timeout(&self, timeout: Duration) -> Option<u32> {
        let code = self
            .exit
            .code
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let running = |code: &mut Option<u32>| code.is_none();
        let waited = self.exit.changed.wait_timeout_while(code, timeout, running);
        *waited.unwrap_or_else(PoisonError::into_inner).0
    }

    /// Stops the process and everything it started.
    pub fn kill(&self) {
        if self.wait_timeout(Duration::ZERO).is_some() {
            return;
        }
        if let Some(process) = self.process {
            stop_tree(process);
        }
        // Sends a hang-up first and forces the end shortly after.
        let _ = self
            .killer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .kill();
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The process leads its own session, so its group has the same number.
#[cfg(unix)]
fn stop_tree(process: u32) {
    use nix::sys::signal::{Signal, killpg};
    if let Ok(process) = i32::try_from(process) {
        let _ = killpg(nix::unistd::Pid::from_raw(process), Signal::SIGTERM);
    }
}

#[cfg(windows)]
fn stop_tree(process: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("taskkill")
        .args(["/T", "/F", "/PID", &process.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    fn shell(script: &str) -> (Pty, Arc<Mutex<Vec<u8>>>) {
        let output = Arc::new(Mutex::new(Vec::new()));
        let sink = output.clone();
        let command = PtyCommand {
            program: "/bin/sh".into(),
            arguments: vec!["-c".into(), script.into()],
            directory: std::env::temp_dir(),
            environment: vec![("GITTREE_TEST".into(), "value".into())],
            size: PtySize {
                columns: 91,
                rows: 33,
            },
        };
        let pty = Pty::spawn(command, move |bytes| {
            sink.lock().unwrap().extend_from_slice(bytes)
        });
        (pty.unwrap(), output)
    }

    #[test]
    fn output_input_size_and_exit_code() {
        let (pty, output) =
            shell("stty size; echo $GITTREE_TEST $TERM; read line; echo [$line]; exit 7");
        pty.write("hello\n");
        assert_eq!(pty.wait(), 7);
        let text = String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert!(text.contains("33 91"), "{text}");
        assert!(text.contains("value xterm-256color"), "{text}");
        assert!(text.contains("[hello]"), "{text}");
    }

    #[test]
    fn killing_stops_the_whole_tree() {
        let marker = tempfile::NamedTempFile::new().unwrap();
        let path = marker.path().display().to_string();
        let (pty, output) = shell(&format!(
            "trap '' HUP; (sleep 2; echo alive > '{path}') & echo ready; sleep 30"
        ));
        let start = Instant::now();
        while output.lock().unwrap().is_empty() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        pty.kill();
        assert!(pty.wait_timeout(Duration::from_secs(3)).is_some());
        std::thread::sleep(Duration::from_millis(2200).saturating_sub(start.elapsed()));
        assert_eq!(std::fs::read_to_string(marker.path()).unwrap(), "");
    }

    #[test]
    fn a_missing_program_is_an_error() {
        let command = PtyCommand {
            program: "/no/such/program".into(),
            arguments: Vec::new(),
            directory: std::env::temp_dir(),
            environment: Vec::new(),
            size: PtySize {
                columns: 80,
                rows: 24,
            },
        };
        assert!(Pty::spawn(command, |_| {}).is_err());
    }
}
