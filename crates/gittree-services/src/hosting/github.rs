use gittree_core::{Error, Result};
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::adapter::{Adapter, Progress, in_parallel, matches_search};
use super::api::{Api, first, items, list, owned, text};
use super::model::*;

pub(super) struct GitHub;

const THREADS: &str = "query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) { pullRequest(number: $number) {
    reviewThreads(first: 100) { nodes { id isResolved comments(first: 100) { nodes {
      databaseId body path line originalLine createdAt author { login }
    } } } }
  } }
}";

impl Adapter for GitHub {
    fn list(
        &self,
        api: &Api,
        page: u32,
        filter: Filter,
        search: &str,
    ) -> Result<Page<PullRequest>> {
        let state = if filter == Filter::All { "all" } else { "open" };
        let answer = api.get(&format!("/pulls?state={state}&per_page=50&page={page}"))?;
        let viewer = &api.viewer.login;
        let pulls = list(&answer.data, "")?
            .iter()
            .map(|item| summary(item, viewer));
        let items = pulls
            .filter(|item| match filter {
                Filter::Open | Filter::All => true,
                Filter::Authored => item.author == *viewer,
                Filter::ReviewRequested => item.review_requested,
            })
            .filter(|item| matches_search(item, search));
        Ok(Page {
            items: items.collect(),
            has_more: answer.has_next_page(),
        })
    }

    fn detail(&self, api: &Api, number: u64) -> Result<PullRequestDetail> {
        let pull = api.get(&format!("/pulls/{number}"))?.data;
        let mut summary = summary(&pull, &api.viewer.login);
        if summary.head.is_empty() {
            return Err(Error::rejected(
                "The head commit of the pull request is not available",
            ));
        }
        let variables = json!({
            "owner": api.repository.owner_path, "name": api.repository.name, "number": number,
        });
        let (reviews, runs, files, threads) = in_parallel(
            || api.get(&format!("/pulls/{number}/reviews?per_page=100")),
            || {
                api.get(&format!(
                    "/commits/{}/check-runs?per_page=100",
                    summary.head
                ))
            },
            || self.files(api, number, 1),
            || api.graphql(THREADS, variables.clone()),
        );
        let checks: Vec<CheckRun> = runs.map_or_else(
            |_| Vec::new(),
            |runs| {
                items(&runs.data["check_runs"])
                    .iter()
                    .map(check_run)
                    .collect()
            },
        );
        summary.checks = combined(&checks);
        // Threads need a token with more rights than the rest.
        let threads = threads.unwrap_or_default();
        let nodes = &threads["repository"]["pullRequest"]["reviewThreads"]["nodes"];
        Ok(PullRequestDetail {
            capabilities: Capabilities {
                request_changes: true,
                checkout: true,
            },
            mergeability: match (text(&pull, "/mergeable_state"), pull["mergeable"].as_bool()) {
                ("dirty", _) | (_, Some(false)) => Mergeability::Conflicts,
                ("blocked" | "behind" | "draft", _) => Mergeability::Blocked,
                (_, Some(true)) => Mergeability::Ready,
                _ => Mergeability::Unknown,
            },
            reviewers: reviewers(&pull, &reviews?.data),
            checks,
            files: files?,
            threads: items(nodes).iter().map(thread).collect(),
            summary,
        })
    }

    fn files(&self, api: &Api, number: u64, page: u32) -> Result<Page<PullRequestFile>> {
        let answer = api.get(&format!("/pulls/{number}/files?per_page=100&page={page}"))?;
        let items = list(&answer.data, "")?.iter().map(file).collect();
        Ok(Page {
            items,
            has_more: answer.has_next_page(),
        })
    }

    fn resolve_thread(&self, api: &Api, _: u64, thread: &str, resolved: bool) -> Result<()> {
        let mutation = if resolved {
            "resolveReviewThread"
        } else {
            "unresolveReviewThread"
        };
        let query = format!(
            "mutation($id: ID!) {{ {mutation}(input: {{threadId: $id}}) {{ thread {{ id }} }} }}"
        );
        api.graphql(&query, json!({ "id": thread })).map(drop)
    }

    fn submit_review(&self, api: &Api, number: u64, progress: &mut Progress) -> Result<()> {
        let draft = progress.draft();
        if let Some(reply) = draft
            .replies
            .iter()
            .find(|reply| reply.comment_id.is_none())
        {
            let id = &reply.thread_id;
            return Err(Error::rejected(format!(
                "Thread {id} does not accept replies"
            )));
        }
        let only_replies = ReviewDraft {
            replies: Vec::new(),
            ..draft.clone()
        }
        .is_empty();
        if !only_replies {
            let comments = draft.inline_comments.iter().map(|comment| {
                let side = if comment.on_old_version {
                    "LEFT"
                } else {
                    "RIGHT"
                };
                json!({
                    "path": comment.path, "line": comment.line, "side": side, "body": comment.body,
                })
            });
            let event = match draft.event {
                ReviewEvent::Comment => "COMMENT",
                ReviewEvent::Approve => "APPROVE",
                ReviewEvent::RequestChanges => "REQUEST_CHANGES",
            };
            let review = json!({
                "commit_id": draft.head, "body": draft.body, "event": event,
                "comments": comments.collect::<Vec<_>>(),
            });
            api.post(&format!("/pulls/{number}/reviews"), review)?;
            progress.save(|draft| {
                draft.inline_comments.clear();
                draft.body.clear();
                draft.event = ReviewEvent::Comment;
            })?;
        }
        progress.replies(|reply| {
            let comment = reply.comment_id.unwrap_or_default();
            let path = format!("/pulls/{number}/comments/{comment}/replies");
            api.post(&path, json!({ "body": reply.body })).map(drop)
        })
    }

    fn create(&self, api: &Api, new: &NewPullRequest) -> Result<CreatedPullRequest> {
        let created = api
            .post(
                "/pulls",
                json!({
                    "title": new.title, "body": new.body, "head": new.source, "base": new.target,
                    "draft": new.draft, "maintainer_can_modify": new.maintainer_can_modify,
                }),
            )?
            .data;
        let summary = summary(&created, &api.viewer.login);
        let number = summary.number;
        let mut warnings = Vec::new();
        for (path, key, values) in [
            (
                format!("/pulls/{number}/requested_reviewers"),
                "reviewers",
                &new.reviewers,
            ),
            (
                format!("/issues/{number}/assignees"),
                "assignees",
                &new.assignees,
            ),
            (format!("/issues/{number}/labels"), "labels", &new.labels),
        ] {
            if values.is_empty() {
                continue;
            }
            if let Err(error) = api.post(&path, json!({ key: values })) {
                warnings.push(error.to_string());
            }
        }
        Ok(CreatedPullRequest {
            summary,
            url: owned(&created, "/html_url"),
            warnings,
        })
    }
}

fn summary(item: &Value, viewer: &str) -> PullRequest {
    let merged = item["merged_at"].is_string() || item["merged"] == true;
    let requested = items(&item["requested_reviewers"]);
    PullRequest {
        number: item["number"].as_u64().unwrap_or_default(),
        title: owned(item, "/title"),
        author: owned(item, "/user/login"),
        source: owned(item, "/head/ref"),
        target: owned(item, "/base/ref"),
        head: owned(item, "/head/sha"),
        state: match text(item, "/state") {
            _ if merged => PullRequestState::Merged,
            "open" => PullRequestState::Open,
            _ => PullRequestState::Closed,
        },
        draft: item["draft"] == true,
        review_requested: requested.iter().any(|user| text(user, "/login") == viewer),
        checks: Checks::Unknown,
    }
}

/// The last verdict of each reviewer, and who still has to answer.
fn reviewers(pull: &Value, reviews: &Value) -> Vec<Reviewer> {
    let mut verdicts = BTreeMap::new();
    for review in items(reviews) {
        let login = owned(review, "/user/login");
        let verdict = match text(review, "/state") {
            "APPROVED" => Verdict::Approved,
            "CHANGES_REQUESTED" => Verdict::ChangesRequested,
            // A later comment does not take an approval back.
            "COMMENTED" if verdicts.contains_key(&login) => continue,
            "COMMENTED" | "DISMISSED" => Verdict::Commented,
            _ => continue,
        };
        verdicts.insert(login, verdict);
    }
    for user in items(&pull["requested_reviewers"]) {
        verdicts.insert(owned(user, "/login"), Verdict::Requested);
    }
    verdicts
        .into_iter()
        .map(|(login, verdict)| Reviewer { login, verdict })
        .collect()
}

fn check_run(check: &Value) -> CheckRun {
    let result = match (text(check, "/status"), text(check, "/conclusion")) {
        ("completed", "success" | "neutral" | "skipped") => Checks::Passed,
        ("completed", "") => Checks::Unknown,
        ("completed", _) => Checks::Failed,
        _ => Checks::Running,
    };
    CheckRun {
        name: owned(check, "/name"),
        result,
        url: owned(check, "/html_url"),
    }
}

fn combined(checks: &[CheckRun]) -> Checks {
    let has = |result| checks.iter().any(|check| check.result == result);
    [Checks::Failed, Checks::Running, Checks::Passed]
        .into_iter()
        .find(|result| has(*result))
        .unwrap_or_default()
}

fn file(file: &Value) -> PullRequestFile {
    let count = |key: &str| file[key].as_u64();
    PullRequestFile {
        path: owned(file, "/filename"),
        old_path: file["previous_filename"].as_str().map(str::to_owned),
        status: match text(file, "/status") {
            "added" | "copied" => FileStatus::Added,
            "removed" => FileStatus::Removed,
            "renamed" => FileStatus::Renamed,
            _ => FileStatus::Modified,
        },
        changes: count("additions")
            .zip(count("deletions"))
            .map(|(additions, deletions)| LineChanges {
                additions,
                deletions,
            }),
        patch: file["patch"].as_str().map(str::to_owned),
    }
}

fn thread(thread: &Value) -> ReviewThread {
    let nodes = items(&thread["comments"]["nodes"]);
    let start = nodes.first().unwrap_or(&Value::Null);
    ReviewThread {
        id: owned(thread, "/id"),
        comment_id: start["databaseId"].as_u64(),
        path: Some(owned(start, "/path")).filter(|path| !path.is_empty()),
        line: start["line"]
            .as_u64()
            .or_else(|| start["originalLine"].as_u64()),
        system: false,
        resolvable: true,
        resolved: thread["isResolved"] == true,
        comments: nodes
            .iter()
            .map(|comment| Comment {
                author: owned(comment, "/author/login"),
                body: owned(comment, "/body"),
                created_at: owned(comment, "/createdAt"),
            })
            .collect(),
    }
}

pub(super) fn user(api_user: &Value) -> User {
    User {
        id: owned(api_user, "/id"),
        // GitLab calls it `username`.
        login: first(api_user, &["/login", "/username"]),
        name: owned(api_user, "/name"),
    }
}
