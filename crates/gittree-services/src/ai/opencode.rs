//! Runs the OpenCode CLI once, without its interface.

use gittree_core::{Error, Result};
use regex::Regex;
use serde_json::Value;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use crate::executables::find_program;
use crate::pty::{Pty, PtyCommand, PtySize};

const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_OUTPUT: usize = 1024 * 1024;

/// Window titles, colors and cursor movements.
static ESCAPES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b\[[0-9;?]*[ -/]*[@-~]").unwrap()
});

pub fn ask(prompt: &str, model: &str) -> Result<String> {
    let program = find_program("opencode")
        .ok_or_else(|| Error::rejected("The OpenCode CLI was not found"))?;
    let mut arguments = vec!["run".to_owned()];
    if !model.is_empty() {
        arguments.extend(["--model".to_owned(), model.to_owned()]);
    }
    arguments.extend([prompt.to_owned(), "--format".to_owned(), "json".to_owned()]);
    run(
        PtyCommand {
            program,
            arguments,
            // Away from the repository: the prompt already has everything.
            directory: std::env::temp_dir(),
            environment: Vec::new(),
            size: PtySize {
                columns: 120,
                rows: 30,
            },
        },
        TIMEOUT,
    )
}

/// The CLI hangs on Windows when its output is a pipe, so it gets a terminal.
pub(super) fn run(command: PtyCommand, timeout: Duration) -> Result<String> {
    let output = Arc::new(Mutex::new(Vec::new()));
    let sink = output.clone();
    let pty = Pty::spawn(command, move |bytes| {
        let mut output = sink.lock().unwrap_or_else(PoisonError::into_inner);
        if output.len() < MAX_OUTPUT {
            output.extend_from_slice(bytes);
        }
    })?;
    let Some(exit) = pty.wait_timeout(timeout) else {
        pty.kill();
        return Err(Error::rejected("OpenCode did not answer in time"));
    };
    let output = output.lock().unwrap_or_else(PoisonError::into_inner);
    collect_text(&String::from_utf8_lossy(&output)).map_err(|error| match exit {
        code if code != 0 && error == Error::rejected(NO_TEXT) => {
            Error::rejected(format!("OpenCode stopped with code {code}"))
        }
        _ => error,
    })
}

const NO_TEXT: &str = "OpenCode did not return any text";

/// Joins the texts of the JSON events, one per line.
pub(super) fn collect_text(output: &str) -> Result<String> {
    let output = ESCAPES.replace_all(output, "");
    let (mut parts, mut failure) = (Vec::new(), None);
    for event in output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
    {
        match event["type"].as_str() {
            Some("error") => {
                let texts = ["/error/data/message", "/error/message", "/error/name"];
                let message = texts
                    .iter()
                    .find_map(|pointer| event.pointer(pointer)?.as_str());
                failure.get_or_insert_with(|| message.unwrap_or("OpenCode failed").to_owned());
            }
            Some("text" | "message") => {
                let text = event["part"]["text"].as_str().unwrap_or_default().trim();
                if !text.is_empty() {
                    parts.push(text.to_owned());
                }
            }
            _ => {}
        }
    }
    match (parts.is_empty(), failure) {
        (false, _) => Ok(parts.join("\n")),
        (true, Some(failure)) => Err(Error::rejected(failure)),
        (true, None) => Err(Error::rejected(NO_TEXT)),
    }
}
