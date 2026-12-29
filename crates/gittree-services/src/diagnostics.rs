//! A file with technical information the user can look at and attach to a
//! report. GitTree never sends it anywhere.

use gittree_core::{Error, Result};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use zip::write::SimpleFileOptions;

use crate::logging::{LOG_FILE, mask_secrets};
use crate::updates::{UpdateState, hex};

const MAX_LOG_BYTES: usize = 1_000_000;

static PRIVATE: LazyLock<[(Regex, &str); 3]> = LazyLock::new(|| {
    let regex = |pattern| Regex::new(pattern).unwrap();
    [
        (regex(r#"(?i)\b(?:https?|ssh)://[^\s"']+"#), "[URL]"),
        (regex(r#"\b[A-Za-z]:\\[^\r\n\t"']+"#), "[PATH]"),
        (
            regex(r#"(^|[\s"'=(])/(?:Users|home|root|tmp|var|private|opt|mnt|media)/[^\s,"')]+"#),
            "$1[PATH]",
        ),
    ]
});

/// Removes secrets, addresses and paths.
fn redact(text: &str, repositories: &[PathBuf]) -> String {
    let mut text = mask_secrets(text);
    // Longest first: a repository can be inside another one.
    let mut paths: Vec<String> = repositories
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    paths.sort_by_key(|path| std::cmp::Reverse(path.len()));
    for path in paths.iter().filter(|path| !path.is_empty()) {
        text = text.replace(path, "[PATH]");
    }
    PRIVATE.iter().fold(text, |text, (pattern, replacement)| {
        pattern.replace_all(&text, *replacement).into_owned()
    })
}

/// The version of the system, as it calls itself. Empty when it does not say.
fn system_release() -> String {
    let (program, arguments) = match cfg!(windows) {
        true => ("cmd.exe", ["/C", "ver"].as_slice()),
        false => ("uname", ["-r"].as_slice()),
    };
    let mut command = Command::new(program);
    command.args(arguments).stdin(Stdio::null());
    // No console window.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let output = command.output().map(|output| output.stdout);
    String::from_utf8_lossy(&output.unwrap_or_default())
        .trim()
        .to_owned()
}

/// The name offered for the file; `day` is an ISO 8601 date.
pub fn file_name(day: &str) -> String {
    format!("GitTree-diagnostics-{day}.zip")
}

pub fn export(
    target: &Path,
    logs: &Path,
    git_version: &str,
    update: &UpdateState,
    repositories: &[PathBuf],
) -> Result<()> {
    let identifier = |path: &PathBuf| {
        let hash = hex(&Sha256::digest(path.to_string_lossy().as_bytes()));
        Value::from(&hash[..16])
    };
    let summary = json!({
        "versions": { "app": update.current.to_string(), "git": git_version },
        "system": {
            "platform": std::env::consts::OS,
            "release": system_release(),
            "arch": std::env::consts::ARCH,
        },
        "update": {
            "status": format!("{:?}", update.status),
            "package": format!("{:?}", update.package),
            "available": update.available.as_ref().map(ToString::to_string),
        },
        "repositories": repositories.iter().map(identifier).collect::<Vec<_>>(),
    });
    // Same file as in GitTree 1.x.
    let checks = json!({ "quality": "not-run-in-app" });
    let log = |name: &str| {
        let bytes = std::fs::read(logs.join(name)).unwrap_or_default();
        let start = bytes.len().saturating_sub(MAX_LOG_BYTES);
        String::from_utf8_lossy(&bytes[start..]).into_owned()
    };
    let logs = log(&format!("{LOG_FILE}.1")) + &log(LOG_FILE);

    let write = || -> zip::result::ZipResult<()> {
        let mut archive = zip::ZipWriter::new(std::fs::File::create(target)?);
        let options = SimpleFileOptions::default();
        archive.start_file("summary.json", options)?;
        archive.write_all(format!("{summary:#}").as_bytes())?;
        archive.start_file("checks.json", options)?;
        archive.write_all(format!("{checks:#}").as_bytes())?;
        archive.start_file("logs.txt", options)?;
        archive.write_all(redact(&logs, repositories).as_bytes())?;
        archive.finish()?;
        Ok(())
    };
    write().map_err(|error| Error::Io(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::{Package, UpdateStatus};
    use std::io::Read;

    #[test]
    fn the_archive_has_no_private_data() {
        let directory = tempfile::tempdir().unwrap();
        let log = "opened /srv/work/secret-app/src and /srv/work/secret-app\n\
            fetch https://user:pw@example.com/a.git failed, token=abcdef\n\
            C:\\Users\\Ada\\repo\t\"/home/ada/x y\"\n";
        std::fs::write(directory.path().join(LOG_FILE), log).unwrap();
        let update = UpdateState {
            status: UpdateStatus::Idle,
            current: semver::Version::new(2, 0, 0),
            available: None,
            error: None,
            package: Package::Deb,
        };
        let repositories = [
            "/srv/work/secret-app".into(),
            "/srv/work/secret-app/src".into(),
        ];
        let target = directory.path().join("out.zip");
        export(&target, directory.path(), "2.50", &update, &repositories).unwrap();
        let mut archive = zip::ZipArchive::new(std::fs::File::open(target).unwrap()).unwrap();
        let mut read = |name: &str| {
            let mut text = String::new();
            archive
                .by_name(name)
                .unwrap()
                .read_to_string(&mut text)
                .unwrap();
            text
        };
        assert!(read("checks.json").contains("not-run-in-app"));
        let summary: Value = serde_json::from_str(&read("summary.json")).unwrap();
        assert_ne!(summary["system"]["release"], "");
        let all = read("summary.json") + &read("logs.txt");
        for private in ["secret-app", "ada", "Ada", "example.com", "pw", "abcdef"] {
            assert!(!all.contains(private), "{private}: {all}");
        }
        assert!(
            all.contains("opened [PATH] and [PATH]") && all.contains("2.50"),
            "{all}"
        );
    }
}
