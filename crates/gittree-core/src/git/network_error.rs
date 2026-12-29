//! Messages for Git commands that talk to a remote. Their output mixes the
//! real failure with transport noise, and GitTree cannot answer credential
//! prompts, so the message has to say what went wrong.

use crate::error::Error;
use regex::Regex;
use std::sync::LazyLock;

pub const AUTHENTICATION_HINT: &str = "Git could not authenticate with the remote. GitTree cannot \
answer terminal prompts: configure a credential helper (for example `gh auth setup-git` or \
git-credential-libsecret) or an SSH key, check that the system keyring is unlocked, then try again.";

/// OpenSSH 10+ prints this banner for every server without a post-quantum key
/// exchange, for example Azure DevOps. It is not an error.
static TRANSPORT_NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)^(?:\*\* WARNING: connection is not using a post-quantum key exchange algorithm\.?|\*\* This session may be vulnerable to "store now, decrypt later" attacks\.?|\*\* The server may need to be upgraded\. See https://openssh\.com/pq\.html)$"#,
    )
    .unwrap()
});

/// `Receiving objects:  10% (1/10)`, in any language, and the closing totals.
static PROGRESS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:remote: )?(?:[^:]+:\s+(?:\d+% \(\d+/\d+\)|\d+)(?:, .*)?|Total \d+ .*)$")
        .unwrap()
});

/// Includes the Italian text of the one message Git translates.
static AUTHENTICATION_FAILURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)could not read (?:Username|Password) for|terminal prompts disabled|Authentication failed for|Autenticazione non riuscita per|Invalid username or password|HTTP Basic: Access denied|Permission denied \(publickey|Host key verification failed|read_passphrase: can't open /dev/tty",
    )
    .unwrap()
});

static BLANK_LINES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());

pub fn strip_transport_noise(message: &str) -> String {
    let kept: Vec<&str> = message
        .lines()
        // Progress rewrites its line: only the last version counts.
        .map(|line| line.trim_end().rsplit('\r').next().unwrap_or(""))
        .filter(|line| !TRANSPORT_NOISE.is_match(line.trim()) && !PROGRESS.is_match(line.trim()))
        .collect();
    BLANK_LINES
        .replace_all(&kept.join("\n"), "\n\n")
        .trim()
        .to_owned()
}

pub fn is_authentication_failure(message: &str) -> bool {
    AUTHENTICATION_FAILURE.is_match(message)
}

/// Names the failed action, removes the noise and adds a hint about credentials.
pub fn describe_network_error(action: &str, error: Error) -> Error {
    let cleaned = match error {
        Error::Git { code, message } => {
            let detail = strip_transport_noise(&message);
            let mut message = if detail.is_empty() {
                message.trim().to_owned()
            } else {
                detail
            };
            if is_authentication_failure(&message) {
                message = format!("{message}\n{AUTHENTICATION_HINT}");
            }
            Error::Git { code, message }
        }
        other => other,
    };
    cleaned.context(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(message: &str) -> Error {
        Error::Git {
            code: Some(128),
            message: message.to_owned(),
        }
    }

    #[test]
    fn removes_the_post_quantum_banner() {
        let message = "** WARNING: connection is not using a post-quantum key exchange algorithm.\n\
            ** This session may be vulnerable to \"store now, decrypt later\" attacks.\n\
            ** The server may need to be upgraded. See https://openssh.com/pq.html\n\
            fatal: repository not found";
        let error = describe_network_error("Failed to fetch", git(message));
        assert_eq!(
            error.to_string(),
            "Failed to fetch: fatal: repository not found"
        );
    }

    #[test]
    fn removes_progress_in_any_language() {
        let message = "remote: Enumerating objects: 5, done.\n\
            remote: Counting objects:  20% (1/5)\rremote: Counting objects: 100% (5/5), done.\n\
            Ricezione degli oggetti: 100% (5/5), 1.20 KiB | 1.20 MiB/s, fatto.\n\
            remote: Total 5 (delta 0), reused 0 (delta 0)\n\
            error: 1234: the disk is full";
        assert_eq!(
            strip_transport_noise(message),
            "error: 1234: the disk is full"
        );
    }

    #[test]
    fn explains_authentication_failures() {
        for message in [
            "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
            "git@github.com: Permission denied (publickey).",
            "fatal: Autenticazione non riuscita per 'https://example.com/'",
        ] {
            let text = describe_network_error("Failed to push", git(message)).to_string();
            assert!(
                text.contains(message) && text.ends_with(AUTHENTICATION_HINT),
                "{text}"
            );
        }
    }

    #[test]
    fn keeps_the_kind_of_a_timeout() {
        let timeout = Error::NetworkTimeout {
            command: "git fetch".into(),
            seconds: 5,
        };
        assert_eq!(
            describe_network_error("Failed to fetch", timeout.clone()).root(),
            &timeout
        );
    }
}
