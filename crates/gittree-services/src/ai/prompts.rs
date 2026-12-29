//! Every prompt asks for the same `TITLE:` / `BODY:` answer.

use gittree_core::git::GraphCommit;
use gittree_core::git::blame::BlameRow;
use std::sync::Arc;

use super::Language;

fn name(language: Language) -> &'static str {
    match language {
        Language::English => "English",
        Language::Italian => "Italian",
    }
}

fn or_empty(text: &str) -> &str {
    if text.trim().is_empty() {
        "(empty)"
    } else {
        text
    }
}

fn hint_line(hint: &str) -> String {
    match hint.trim() {
        "" => String::new(),
        hint => format!("\nAdditional hint from the user: {hint}\n"),
    }
}

pub fn commit(diff: &str, hint: &str, language: Language) -> String {
    format!(
        "You are the commit-message assistant of a Git desktop client.
Write a commit message for the changes below.
Write the title and body in {}.
Use a conventional commit prefix when the intent is clear
(feat, fix, refactor, perf, docs, test, chore).
Keep the title under 72 characters, imperative mood, no trailing period.
The body must explain what changed and why, in at most 8 markdown lines.
Answer with exactly this format and nothing else:
TITLE: <title>
BODY: <body>
{}--- diff ---
{diff}",
        name(language),
        hint_line(hint)
    )
}

pub fn changes(diff: &str, language: Language) -> String {
    format!(
        "You are the changes-explainer assistant of a Git desktop client.
Explain the uncommitted changes below to the developer who wrote them.
Write the explanation in {}.
Keep it under 12 markdown lines and cover: what the change does,
which risks or side effects it may introduce, and what should be tested.
Answer with exactly this format and nothing else:
TITLE: <short heading>
BODY: <explanation>
--- changes diff ---
{diff}",
        name(language)
    )
}

pub fn conflict(
    path: &str,
    base: &str,
    current: &str,
    incoming: &str,
    language: Language,
) -> String {
    format!(
        "You are the merge-conflict advisor of a Git desktop client.
Explain the conflict block below and suggest how to combine the two sides.
Conflicted file: {path}
Write the explanation in {}.
Keep it under 12 markdown lines: what each side does, which parts overlap,
and a concrete way to merge them without breaking either intent.
Describe content only; never instruct the user to run commands.
Answer with exactly this format and nothing else:
TITLE: <short summary of the suggested resolution>
BODY: <explanation and suggested combined code>
--- base version ---
{}
--- current version (ours) ---
{}
--- incoming version (theirs) ---
{}",
        name(language),
        or_empty(base),
        or_empty(current),
        or_empty(incoming)
    )
}

pub fn explain_commit(
    message: &str,
    author: &str,
    date: &str,
    diff: &str,
    language: Language,
) -> String {
    format!(
        "You are the history-explainer assistant of a Git desktop client.
Explain the commit below to a developer reading the repository history.
Write the explanation in {}.
Keep it under 12 markdown lines: what the commit changes, why,
and any risks or follow-up work the reader should know.
Answer with exactly this format and nothing else:
TITLE: <one-line explanation>
BODY: <explanation>
Commit: {message}
Author: {author} ({date})
--- commit diff ---
{diff}",
        name(language)
    )
}

pub fn history_search(question: &str, commits: &[Arc<GraphCommit>], language: Language) -> String {
    let mut prompt = format!(
        "You are the history-search assistant of a Git desktop client.
The user asks a question about the repository history. Pick up to 10 commits
from the list below whose subject (or likely content) answers the question.
Write the reasons in {}.
Answer with exactly this format, one line per commit, and nothing else:
HASH: <hash> — <one-line reason why it matches>
If nothing matches, answer with exactly: NO MATCHES
Question: {question}
--- candidate commits ---",
        name(language)
    );
    for commit in commits {
        let subject: String = commit.subject.chars().take(200).collect();
        prompt.push_str(&format!("\n{} {subject}", short(&commit.hash)));
    }
    prompt
}

pub fn file_history(path: &str, hash: &str, rows: &[BlameRow], language: Language) -> String {
    let mut prompt = format!(
        "You are the history-narrator assistant of a Git desktop client.
Explain the history of the file below from its git blame data.
File: {path}
At commit: {hash}
Write the explanation in {}.
Keep it under 12 markdown lines: who touched the file, in which order,
and what each change was about according to the commit summaries.
Answer with exactly this format and nothing else:
TITLE: <short narrative title>
BODY: <explanation>
--- commits in the file (hash author summary, lines) ---",
        name(language)
    );
    // One line per commit says more than the first 200 lines of the file.
    let mut commits: Vec<(&BlameRow, usize)> = Vec::new();
    for row in rows {
        match commits.iter_mut().find(|(known, _)| known.hash == row.hash) {
            Some((_, lines)) => *lines += 1,
            None => commits.push((row, 1)),
        }
    }
    for (row, lines) in commits.into_iter().take(200) {
        let summary: String = row.summary.chars().take(300).collect();
        prompt.push_str(&format!(
            "\n{} {} {summary}, {lines}",
            short(&row.hash),
            row.author
        ));
    }
    prompt
}

pub fn pull_request(
    diff: &str,
    commits: &[Arc<GraphCommit>],
    hint: &str,
    language: Language,
) -> String {
    let subjects: Vec<String> = commits
        .iter()
        .take(30)
        .map(|commit| format!("- {}", commit.subject))
        .collect();
    let subjects = if subjects.is_empty() {
        "(none)".to_owned()
    } else {
        subjects.join("\n")
    };
    format!(
        "You are the pull-request assistant of a Git desktop client.
Write the pull-request title and description in {}.
The title must be a short summary (under 90 characters).
The description must summarize the change and mention notable commits,
in at most 12 markdown lines.
Answer with exactly this format and nothing else:
TITLE: <title>
BODY: <description>
--- commits in the pull request ---
{subjects}
{}--- diff ---
{diff}",
        name(language),
        hint_line(hint)
    )
}

/// Long enough to be unique, short enough for the model to copy.
pub fn short(hash: &str) -> &str {
    hash.get(..12).unwrap_or(hash)
}
