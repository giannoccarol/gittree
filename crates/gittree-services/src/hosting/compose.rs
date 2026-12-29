//! First version of the text of a new pull request, made from its commits.

use regex::Regex;
use std::sync::{Arc, LazyLock};

use gittree_core::git::GraphCommit;

use super::NewPullRequest;

const MAX_WORK_ITEMS: usize = 20;

/// `#123` or `AB#123`.
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:AB)?#(\d+)").unwrap());

/// `commits` goes from the newest to the oldest.
pub fn compose_pull_request(
    source: &str,
    target: &str,
    commits: &[Arc<GraphCommit>],
) -> NewPullRequest {
    let title = commits
        .first()
        .map_or(source, |commit| commit.subject.trim());
    let title = if title.is_empty() { source } else { title };
    let body: Vec<String> = commits
        .iter()
        .map(|commit| {
            let hash = commit.hash.get(..8).unwrap_or(&commit.hash);
            format!("- {} ({hash})", commit.subject.trim())
        })
        .collect();
    NewPullRequest {
        title: title.chars().take(256).collect(),
        body: body.join("\n"),
        source: source.to_owned(),
        target: target.to_owned(),
        work_items: work_items(source, commits),
        maintainer_can_modify: true,
        ..NewPullRequest::default()
    }
}

/// Numbers mentioned by the commits, or part of the branch name when they have
/// at least five digits: `feature/12345-login`.
fn work_items(source: &str, commits: &[Arc<GraphCommit>]) -> Vec<u64> {
    let mut ids = Vec::new();
    let mut add = |digits: &str| {
        if let Ok(id) = digits.parse::<u64>()
            && id > 0
            && !ids.contains(&id)
            && ids.len() < MAX_WORK_ITEMS
        {
            ids.push(id);
        }
    };
    let mut references = |text: &str| {
        REFERENCE
            .captures_iter(text)
            .for_each(|found| add(&found[1]));
    };
    references(source);
    for part in source.split(['/', '_', '-']) {
        if part.len() >= 5 && part.bytes().all(|byte| byte.is_ascii_digit()) {
            references(&format!("#{part}"));
        }
    }
    commits
        .iter()
        .for_each(|commit| references(&commit.subject));
    ids
}

/// Names typed by the user, separated by commas, semicolons or new lines.
pub fn split_names(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in text.split([',', ';', '\n']).map(str::trim) {
        if !name.is_empty() && !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    names
}

/// Numbers typed by the user, with or without `#`.
pub fn split_work_items(text: &str) -> Vec<u64> {
    let mut ids: Vec<u64> = Vec::new();
    for part in text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let digits = part.trim_start_matches("AB").trim_start_matches('#');
        if let Ok(id) = digits.parse::<u64>()
            && id > 0
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(hash: &str, subject: &str) -> Arc<GraphCommit> {
        Arc::new(GraphCommit {
            hash: hash.repeat(40),
            parents: Vec::new(),
            author_name: "T".into(),
            author_email: "t@example.test".into(),
            date: 0,
            subject: subject.into(),
        })
    }

    #[test]
    fn the_text_comes_from_the_commits() {
        let commits = [
            commit("a", "fix: login #42"),
            commit("b", "feat: page AB#7 and #42"),
        ];
        let new = compose_pull_request("feature/12345-login-99", "main", &commits);
        assert_eq!(new.title, "fix: login #42");
        assert_eq!(
            new.body,
            "- fix: login #42 (aaaaaaaa)\n- feat: page AB#7 and #42 (bbbbbbbb)"
        );
        assert_eq!(new.work_items, [12345, 42, 7]);
        assert_eq!(compose_pull_request("topic", "main", &[]).title, "topic");
    }

    #[test]
    fn typed_lists_are_cleaned() {
        assert_eq!(split_names("ada, bob;ada\n carl ,"), ["ada", "bob", "carl"]);
        assert_eq!(split_work_items("#12, 7 AB#9 x 12 0"), [12, 7, 9]);
    }
}
