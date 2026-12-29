use gittree_core::git::GraphCommit;
use gittree_core::{Error, Result};
use regex::Regex;
use std::sync::{Arc, LazyLock};

use super::prompts::short;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiText {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryMatch {
    pub commit: Arc<GraphCommit>,
    pub reason: String,
}

const MAX_BODY: usize = 100_000;

static TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?im)^[\s*#]*TITLE\s*:[ \t*]*(.*)$").unwrap());
static BODY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?im)^[\s*#]*BODY\s*:[ \t*]*").unwrap());
static MATCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^[\s*-]*HASH\s*:\s*`?([0-9a-f]{7,64})`?(?:\s*[—–|:-]\s*(.*))?$").unwrap()
});

/// Reads the `TITLE:` / `BODY:` answer. A model that ignores the format still
/// gives a title with its first line.
pub fn parse_text(answer: &str, max_title: usize) -> Result<AiText> {
    let (title, body) = match TITLE.captures(answer) {
        Some(found) => {
            let rest = &answer[found.get_match().end()..];
            let body = BODY.find(rest).map_or(rest, |marker| &rest[marker.end()..]);
            (found.get(1).map_or("", |title| title.as_str()), body)
        }
        None => answer.trim_start().split_once('\n').unwrap_or((answer, "")),
    };
    let title = title.trim().trim_matches(['\'', '"', '`', '*']).trim();
    if title.is_empty() {
        return Err(Error::rejected("The AI provider did not return a title"));
    }
    Ok(AiText {
        title: limit(title, max_title),
        body: limit(body.trim(), MAX_BODY),
    })
}

/// Keeps only commits that were in the question.
pub fn parse_matches(answer: &str, commits: &[Arc<GraphCommit>]) -> Vec<HistoryMatch> {
    let mut matches: Vec<HistoryMatch> = Vec::new();
    for found in MATCH.captures_iter(answer) {
        let hash = found[1].to_lowercase();
        let commit = commits
            .iter()
            .find(|commit| commit.hash.starts_with(&hash) || hash.starts_with(short(&commit.hash)));
        if let Some(commit) = commit
            && !matches.iter().any(|known| known.commit.hash == commit.hash)
        {
            let reason = found.get(2).map_or("", |reason| reason.as_str()).trim();
            matches.push(HistoryMatch {
                commit: commit.clone(),
                reason: reason.to_owned(),
            });
        }
    }
    matches.truncate(20);
    matches
}

fn limit(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some(_) => text.chars().take(max - 1).chain(['…']).collect(),
        None => text.to_owned(),
    }
}
