use gittree_core::remote_url::encode;
use gittree_core::{Error, Result};
use serde_json::{Value, json};
use ureq::http::Method;

use super::adapter::{Adapter, Progress, in_parallel};
use super::api::{Api, items, list, owned, text};
use super::model::*;

pub(super) struct GitLab;

const USERS: &str = "https://gitlab.com/api/v4/users";

impl Adapter for GitLab {
    fn list(
        &self,
        api: &Api,
        page: u32,
        filter: Filter,
        search: &str,
    ) -> Result<Page<PullRequest>> {
        let state = if filter == Filter::All {
            "all"
        } else {
            "opened"
        };
        let mut path = format!("/merge_requests?state={state}&scope=all&per_page=50&page={page}");
        if !search.is_empty() {
            path.push_str(&format!("&search={}", encode(search)));
        }
        let viewer = encode(&api.viewer.login);
        match filter {
            Filter::Authored => path.push_str(&format!("&author_username={viewer}")),
            Filter::ReviewRequested => path.push_str(&format!("&reviewer_username={viewer}")),
            Filter::Open | Filter::All => {}
        }
        let answer = api.get(&path)?;
        let requests = list(&answer.data, "")?.iter();
        let items = requests
            .map(|item| summary(item, &api.viewer.login))
            .collect();
        Ok(Page {
            items,
            has_more: answer.has_next_page(),
        })
    }

    fn detail(&self, api: &Api, number: u64) -> Result<PullRequestDetail> {
        let prefix = format!("/merge_requests/{number}");
        let request = api.get(&prefix)?.data;
        let (approvals, pipelines, files, discussions) = in_parallel(
            || api.get(&format!("{prefix}/approvals")),
            || api.get(&format!("{prefix}/pipelines?per_page=50")),
            || self.files(api, number, 1),
            || api.get(&format!("{prefix}/discussions?per_page=100")),
        );
        let mut reviewers: Vec<Reviewer> = items(&request["reviewers"])
            .iter()
            .map(|user| Reviewer {
                login: owned(user, "/username"),
                verdict: Verdict::Requested,
            })
            .collect();
        // Approvals and pipelines can be off in a project.
        let approvals = approvals.map(|answer| answer.data).unwrap_or_default();
        for entry in items(&approvals["approved_by"]) {
            let login = owned(entry, "/user/username");
            reviewers.retain(|reviewer| reviewer.login != login);
            reviewers.push(Reviewer {
                login,
                verdict: Verdict::Approved,
            });
        }
        let pipelines = pipelines.map(|answer| answer.data).unwrap_or_default();
        let checks = items(&pipelines).iter().map(|pipeline| CheckRun {
            name: format!("Pipeline #{}", owned(pipeline, "/id")),
            result: pipeline_result(text(pipeline, "/status")),
            url: owned(pipeline, "/web_url"),
        });
        let conflicts = request["has_conflicts"] == true;
        Ok(PullRequestDetail {
            summary: summary(&request, &api.viewer.login),
            capabilities: Capabilities {
                request_changes: false,
                checkout: true,
            },
            mergeability: match text(&request, "/detailed_merge_status") {
                "conflict" | "broken_status" => Mergeability::Conflicts,
                _ if conflicts => Mergeability::Conflicts,
                "mergeable" => Mergeability::Ready,
                "" | "unchecked" | "checking" | "preparing" => Mergeability::Unknown,
                _ => Mergeability::Blocked,
            },
            reviewers,
            checks: checks.collect(),
            files: files?,
            threads: items(&discussions?.data)
                .iter()
                .filter_map(thread)
                .collect(),
        })
    }

    fn files(&self, api: &Api, number: u64, page: u32) -> Result<Page<PullRequestFile>> {
        let answer = api.get(&format!(
            "/merge_requests/{number}/diffs?per_page=50&page={page}"
        ))?;
        let items = list(&answer.data, "")?.iter().map(file).collect();
        Ok(Page {
            items,
            has_more: answer.has_next_page(),
        })
    }

    fn resolve_thread(&self, api: &Api, number: u64, thread: &str, resolved: bool) -> Result<()> {
        let path = format!("/merge_requests/{number}/discussions/{}", encode(thread));
        api.call(Method::PUT, &path, Some(json!({ "resolved": resolved })))
            .map(drop)
    }

    fn submit_review(&self, api: &Api, number: u64, progress: &mut Progress) -> Result<()> {
        if progress.draft().event == ReviewEvent::RequestChanges {
            return Err(Error::rejected(
                "GitLab does not support requests for changes",
            ));
        }
        let prefix = format!("/merge_requests/{number}");
        let discussions = format!("{prefix}/discussions");
        let head = progress.draft().head.clone();
        if !progress.draft().inline_comments.is_empty() {
            // GitLab wants the three commits the diff was made from.
            let request = api.get(&prefix)?.data;
            let refs = &request["diff_refs"];
            if text(refs, "/head_sha") != head {
                return Err(Error::rejected(
                    "The merge request has new commits: reload it before sending the review",
                ));
            }
            progress.inline_comments(|comment| {
                let mut position = json!({
                    "position_type": "text",
                    "base_sha": refs["base_sha"], "start_sha": refs["start_sha"], "head_sha": head,
                    "old_path": comment.path, "new_path": comment.path,
                });
                let side = if comment.on_old_version {
                    "old_line"
                } else {
                    "new_line"
                };
                position[side] = comment.line.into();
                let body = json!({ "body": comment.body, "position": position });
                api.post(&discussions, body).map(drop)
            })?;
        }
        progress.replies(|reply| {
            let path = format!("{discussions}/{}/notes", encode(&reply.thread_id));
            api.post(&path, json!({ "body": reply.body })).map(drop)
        })?;
        progress.body(|body| {
            api.post(&format!("{prefix}/notes"), json!({ "body": body }))
                .map(drop)
        })?;
        progress.verdict(|_| {
            api.post(&format!("{prefix}/approve"), json!({ "sha": head }))
                .map(drop)
        })
    }

    fn create(&self, api: &Api, new: &NewPullRequest) -> Result<CreatedPullRequest> {
        let mut warnings = Vec::new();
        let mut ids = |names: &[String]| {
            let found = names.iter().filter_map(|name| {
                find_user(api, name)
                    .inspect_err(|error| warnings.push(error.to_string()))
                    .ok()
            });
            found.collect::<Vec<u64>>()
        };
        let (reviewers, assignees) = (ids(&new.reviewers), ids(&new.assignees));
        let title = match new.title.to_lowercase().starts_with("draft:") {
            false if new.draft => format!("Draft: {}", new.title),
            _ => new.title.clone(),
        };
        let created = api
            .post(
                "/merge_requests",
                json!({
                    "source_branch": new.source, "target_branch": new.target,
                    "title": title, "description": new.body, "labels": new.labels.join(","),
                    "reviewer_ids": reviewers, "assignee_ids": assignees,
                    "remove_source_branch": new.remove_source_branch,
                }),
            )?
            .data;
        Ok(CreatedPullRequest {
            summary: summary(&created, &api.viewer.login),
            url: owned(&created, "/web_url"),
            warnings,
        })
    }
}

fn find_user(api: &Api, name: &str) -> Result<u64> {
    let query = |parameter: &str| {
        api.send(
            Method::GET,
            &format!("{USERS}?{parameter}={}", encode(name)),
            None,
        )
    };
    if let Some(id) = query("username")?.data[0]["id"].as_u64() {
        return Ok(id);
    }
    // A full name is accepted too, but never someone who only looks similar.
    let found = query("search")?.data;
    let wanted = name.to_lowercase();
    items(&found)
        .iter()
        .find(|user| text(user, "/name").to_lowercase() == wanted)
        .and_then(|user| user["id"].as_u64())
        .ok_or_else(|| Error::rejected(format!("GitLab user not found: {name}")))
}

fn summary(item: &Value, viewer: &str) -> PullRequest {
    let title = owned(item, "/title");
    PullRequest {
        number: item["iid"].as_u64().unwrap_or_default(),
        author: owned(item, "/author/username"),
        source: owned(item, "/source_branch"),
        target: owned(item, "/target_branch"),
        head: match text(item, "/diff_refs/head_sha") {
            "" => owned(item, "/sha"),
            head => head.to_owned(),
        },
        state: match text(item, "/state") {
            "opened" | "locked" => PullRequestState::Open,
            "merged" => PullRequestState::Merged,
            _ => PullRequestState::Closed,
        },
        draft: item["draft"] == true || title.to_lowercase().starts_with("draft:"),
        review_requested: items(&item["reviewers"])
            .iter()
            .any(|user| text(user, "/username") == viewer),
        checks: pipeline_result(text(item, "/head_pipeline/status")),
        title,
    }
}

fn pipeline_result(status: &str) -> Checks {
    match status {
        "success" | "skipped" => Checks::Passed,
        "failed" | "canceled" => Checks::Failed,
        "" | "manual" | "scheduled" => Checks::Unknown,
        _ => Checks::Running,
    }
}

fn file(file: &Value) -> PullRequestFile {
    let (path, old_path) = (owned(file, "/new_path"), owned(file, "/old_path"));
    let patch = Some(owned(file, "/diff")).filter(|patch| !patch.is_empty());
    PullRequestFile {
        status: match file {
            _ if file["new_file"] == true => FileStatus::Added,
            _ if file["deleted_file"] == true => FileStatus::Removed,
            _ if file["renamed_file"] == true => FileStatus::Renamed,
            _ => FileStatus::Modified,
        },
        old_path: Some(old_path).filter(|old| !old.is_empty() && *old != path),
        path,
        changes: patch.as_deref().map(LineChanges::of_patch),
        patch,
    }
}

/// None for the events GitLab writes itself, such as "added 1 commit".
fn thread(discussion: &Value) -> Option<ReviewThread> {
    let notes: Vec<&Value> = items(&discussion["notes"])
        .iter()
        .filter(|note| note["system"] != true)
        .collect();
    let start = *notes.first()?;
    let position = &start["position"];
    let mut resolvable = notes
        .iter()
        .filter(|note| note["resolvable"] == true)
        .peekable();
    Some(ReviewThread {
        id: owned(discussion, "/id"),
        comment_id: start["id"].as_u64(),
        path: position["new_path"].as_str().map(str::to_owned),
        line: position["new_line"]
            .as_u64()
            .or_else(|| position["old_line"].as_u64()),
        resolvable: resolvable.peek().is_some(),
        resolved: resolvable.peek().is_some() && resolvable.all(|note| note["resolved"] == true),
        comments: notes
            .iter()
            .map(|note| Comment {
                author: owned(note, "/author/username"),
                body: owned(note, "/body"),
                created_at: owned(note, "/created_at"),
            })
            .collect(),
    })
}
