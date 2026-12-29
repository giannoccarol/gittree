//! Local log file. Nothing is ever uploaded, and secrets are masked.

use log::{Level, LevelFilter, Log, Metadata, Record};
use regex::Regex;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
pub const LOG_FILE: &str = "gittree.log";

static SECRETS: LazyLock<[(Regex, &str); 4]> = LazyLock::new(|| {
    let regex = |pattern| Regex::new(pattern).unwrap();
    [
        (regex(r"(https?://)[^\s/@]+@"), "$1***@"),
        (
            regex(r"\b(github_pat_|gh[pousr]_|glpat-|glo?as-|sk-)[-_A-Za-z0-9]{8,}"),
            "$1***",
        ),
        (
            regex(r"(?i)\b(bearer|basic)\s+[-._~+/A-Za-z0-9]{8,}=*"),
            "$1 ***",
        ),
        (
            regex(
                r#"(?i)\b(authorization|private-token|x-api-key|[a-z_]*token|password)("?\s*[=:]\s*"?)[^\s,;"*]+"#,
            ),
            "$1$2***",
        ),
    ]
});

pub fn mask_secrets(message: &str) -> String {
    SECRETS
        .iter()
        .fold(message.to_owned(), |text, (pattern, replacement)| {
            pattern.replace_all(&text, *replacement).into_owned()
        })
}

#[derive(Debug)]
pub struct FileLogger {
    file: PathBuf,
    lock: Mutex<()>,
}

impl FileLogger {
    pub fn new(directory: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(directory)?;
        Ok(Self {
            file: directory.join(LOG_FILE),
            lock: Mutex::new(()),
        })
    }

    /// Makes this the logger of the process.
    pub fn install(self, level: LevelFilter) {
        if log::set_boxed_logger(Box::new(self)).is_ok() {
            log::set_max_level(level);
        }
    }

    fn write(&self, level: Level, message: &str) {
        let line = format!(
            "{}\t{}\t{}\n",
            jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S.%3fZ"),
            level.as_str().to_lowercase(),
            mask_secrets(message).replace(['\r', '\n'], " ")
        );
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        if self
            .file
            .metadata()
            .is_ok_and(|file| file.len() > MAX_LOG_BYTES)
        {
            let _ = fs::rename(&self.file, self.file.with_extension("log.1"));
        }
        // Logging must never break the application.
        let _ = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
            .and_then(|mut file| file.write_all(line.as_bytes()));
        if level <= Level::Warn {
            eprint!("[GitTree] {line}");
        }
    }
}

impl Log for FileLogger {
    /// Libraries only report problems.
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().starts_with("gittree") || metadata.level() <= Level::Warn
    }

    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata()) {
            self.write(record.level(), &record.args().to_string());
        }
    }

    fn flush(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_masked() {
        for secret in [
            "ghp_abcdefghijkl",
            "github_pat_11ABC_defghijkl",
            "glpat-abcdefghijkl",
            "sk-ant-abcdefghijkl",
        ] {
            let text = mask_secrets(&format!("failed with {secret} today"));
            assert!(
                !text.contains("abcdefghijkl") && !text.contains("defghijkl"),
                "{text}"
            );
            assert!(text.ends_with("*** today"), "{text}");
        }
        assert_eq!(
            mask_secrets("Authorization: Bearer abcdefghijk"),
            "Authorization: *** ***"
        );
        assert_eq!(mask_secrets("access_token=abc, x"), "access_token=***, x");
        assert_eq!(
            mask_secrets(r#"{"password":"abc"}"#),
            r#"{"password":"***"}"#
        );
        assert_eq!(
            mask_secrets("fetch https://me:pw@host/a.git"),
            "fetch https://***@host/a.git"
        );
        assert_eq!(mask_secrets("nothing secret here"), "nothing secret here");
    }

    #[test]
    fn large_files_are_rotated() {
        let directory = tempfile::tempdir().unwrap();
        let logger = FileLogger::new(directory.path()).unwrap();
        fs::write(
            directory.path().join(LOG_FILE),
            vec![b'x'; MAX_LOG_BYTES as usize + 1],
        )
        .unwrap();
        logger.write(Level::Info, "one\ntwo");
        let text = fs::read_to_string(directory.path().join(LOG_FILE)).unwrap();
        assert!(text.ends_with("\tinfo\tone two\n"), "{text}");
        assert!(directory.path().join("gittree.log.1").exists());
    }
}
