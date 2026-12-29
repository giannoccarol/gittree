use gittree_core::remote_url::encode;
use gittree_core::{Error, Result};
use serde_json::{Value, json};
use ureq::http::Method;

use super::adapter::{Adapter, Progress, matches_search};
use super::api::{Api, first, items, list, owned, text};
use super::model::*;

pub(super) struct Azure;

const PAGE: usize = 50;

fn versioned(path: &str) -> String {
    let separator = if path.contains('?') { '&' } else { '?' };
    format!("{path}{separator}api-version=7.1-preview")
}

fn get(api: &Api, path: &str) -> Result<Value> {
    Ok(api.get(&versioned(path))?.data)
}

fn send(api: &Api, method: Method, path: &str, body: Value) -> Result<Value> {
    Ok(api.call(method, &versioned(path), Some(body))?.data)
}

impl Adapter for Azure {
    fn list(
        &self,
        api: &Api,
        page: u32,
        filter: Filter,
        search: &str,
    ) -> Result<Page<PullRequest>> {
        let status = if filter == Filter::All {
            "all"
        } else {
            "active"
        };
        let skip = (page as usize - 1) * PAGE;
        let data = get(
            api,
            &format!("/pullrequests?searchCriteria.status={status}&$top={PAGE}&$skip={skip}"),
        )?;
        let values = list(&data, "/value")?;
        let items = values
            .iter()
            .filter(|item| filter != Filter::Authored || is_user(&api.viewer, &item["createdBy"]))
            .map(|item| summary(item, &api.viewer))
            .filter(|item| filter != Filter::ReviewRequested || item.review_requested)
            .filter(|item| matches_search(item, search));
        Ok(Page {
            items: items.collect(),
            has_more: values.len() >= PAGE,
        })
    }

    fn detail(&self, api: &Api, number: u64) -> Result<PullRequestDetail> {
        let pull = get(api, &format!("/pullrequests/{number}"))?;
        let (threads, changes) = std::thread::scope(|scope| {
            let changes = scope.spawn(|| changes(api, number));
            let threads = get(api, &format!("/pullrequests/{number}/threads"));
            (threads, changes.join().expect("a request thread panicked"))
        });
        // Without them the rest of the pull request is still worth reading.
        let (files, head) = changes.unwrap_or_else(|error| {
            log::warn!("Could not read the files of pull request {number}: {error}");
            <_>::default()
        });
        let threads = threads.unwrap_or_else(|error| {
            log::warn!("Could not read the discussions of pull request {number}: {error}");
            Value::Null
        });
        let mut summary = summary(&pull, &api.viewer);
        if summary.head.is_empty() {
            summary.head = head;
        }
        let reviewers = items(&pull["reviewers"]).iter().map(|reviewer| Reviewer {
            login: first(reviewer, &["/uniqueName", "/displayName"]),
            verdict: match reviewer["vote"].as_i64() {
                Some(5 | 10) => Verdict::Approved,
                Some(-10 | -5) => Verdict::ChangesRequested,
                _ => Verdict::Requested,
            },
        });
        Ok(PullRequestDetail {
            summary,
            capabilities: Capabilities {
                request_changes: true,
                checkout: false,
            },
            mergeability: match text(&pull, "/mergeStatus") {
                "succeeded" => Mergeability::Ready,
                "conflicts" => Mergeability::Conflicts,
                "rejectedByPolicy" | "failure" => Mergeability::Blocked,
                _ => Mergeability::Unknown,
            },
            reviewers: reviewers.collect(),
            checks: Vec::new(),
            files: Page {
                items: files,
                has_more: false,
            },
            threads: items(&threads["value"]).iter().filter_map(thread).collect(),
        })
    }

    fn files(&self, api: &Api, number: u64, _: u32) -> Result<Page<PullRequestFile>> {
        Ok(Page {
            items: changes(api, number)?.0,
            has_more: false,
        })
    }

    fn resolve_thread(&self, api: &Api, number: u64, thread: &str, resolved: bool) -> Result<()> {
        let path = format!("/pullrequests/{number}/threads/{}", encode(thread));
        let status = if resolved { "fixed" } else { "active" };
        send(api, Method::PATCH, &path, json!({ "status": status })).map(drop)
    }

    fn submit_review(&self, api: &Api, number: u64, progress: &mut Progress) -> Result<()> {
        let threads = format!("/pullrequests/{number}/threads");
        let comment = |body: &str, parent: u64| json!({ "parentCommentId": parent, "content": body, "commentType": "text" });
        progress.inline_comments(|inline| {
            // The offset is a column; the comment covers the start of the line.
            let position = json!({ "line": inline.line, "offset": 1 });
            let side = if inline.on_old_version {
                "left"
            } else {
                "right"
            };
            let body = json!({
                "comments": [comment(&inline.body, 0)],
                "status": "active",
                "threadContext": {
                    "filePath": format!("/{}", inline.path),
                    format!("{side}FileStart"): position,
                    format!("{side}FileEnd"): position,
                },
            });
            send(api, Method::POST, &threads, body).map(drop)
        })?;
        progress.replies(|reply| {
            let path = format!("{threads}/{}/comments", encode(&reply.thread_id));
            let body = comment(&reply.body, reply.comment_id.unwrap_or_default());
            send(api, Method::POST, &path, body).map(drop)
        })?;
        progress.body(|body| {
            let thread = json!({ "comments": [comment(body, 0)], "status": "active" });
            send(api, Method::POST, &threads, thread).map(drop)
        })?;
        progress.verdict(|event| {
            let vote = if event == ReviewEvent::Approve {
                10
            } else {
                -10
            };
            let path = format!(
                "/pullrequests/{number}/reviewers/{}",
                encode(&api.viewer.id)
            );
            send(api, Method::PUT, &path, json!({ "vote": vote })).map(drop)
        })
    }

    fn create(&self, api: &Api, new: &NewPullRequest) -> Result<CreatedPullRequest> {
        let mut body = json!({
            "sourceRefName": format!("refs/heads/{}", new.source),
            "targetRefName": format!("refs/heads/{}", new.target),
            "title": new.title,
            "description": description(&new.body, &new.work_items),
            "isDraft": new.draft,
        });
        if !new.reviewers.is_empty() {
            let reviewers: Result<Vec<Value>> = new
                .reviewers
                .iter()
                .map(|name| find_reviewer(api, name))
                .collect();
            body["reviewers"] = reviewers?.into();
        }
        if !new.work_items.is_empty() {
            let items = new
                .work_items
                .iter()
                .map(|id| json!({ "id": id.to_string() }));
            body["workItemRefs"] = items.collect();
        }
        let created = send(api, Method::POST, "/pullrequests", body)?;
        let summary = summary(&created, &api.viewer);
        let labels = format!("/pullrequests/{}/labels", summary.number);
        let warnings = new
            .labels
            .iter()
            .filter_map(|label| send(api, Method::POST, &labels, json!({ "name": label })).err());
        Ok(CreatedPullRequest {
            warnings: warnings.map(|error| error.to_string()).collect(),
            url: api.repository.pull_request_url(summary.number),
            summary,
        })
    }
}

/// The files of the last push, and its commit.
fn changes(api: &Api, number: u64) -> Result<(Vec<PullRequestFile>, String)> {
    let iterations = get(api, &format!("/pullrequests/{number}/iterations"))?;
    let Some(last) = items(&iterations["value"]).last() else {
        return Ok((Vec::new(), String::new()));
    };
    let path = format!(
        "/pullrequests/{number}/iterations/{}/changes?$top=2000",
        owned(last, "/id")
    );
    let changes = get(api, &path)?;
    let files = items(&changes["changeEntries"])
        .iter()
        .filter_map(file)
        .collect();
    Ok((files, owned(last, "/sourceRefCommit/commitId")))
}

fn file(entry: &Value) -> Option<PullRequestFile> {
    let path = text(entry, "/item/path").trim_start_matches('/').to_owned();
    if path.is_empty() || entry["item"]["isFolder"] == true {
        return None;
    }
    let old_path = first(entry, &["/originalPath", "/sourceServerItem"]);
    let old_path = old_path.trim_start_matches('/');
    let change = text(entry, "/changeType").to_lowercase();
    Some(PullRequestFile {
        old_path: Some(old_path.to_owned()).filter(|old| !old.is_empty() && *old != path),
        path,
        status: match change {
            _ if change.contains("add") => FileStatus::Added,
            _ if change.contains("delete") => FileStatus::Removed,
            _ if change.contains("rename") => FileStatus::Renamed,
            _ => FileStatus::Modified,
        },
        changes: None,
        patch: None,
    })
}

fn summary(item: &Value, viewer: &User) -> PullRequest {
    let branch = |pointer| {
        text(item, pointer)
            .trim_start_matches("refs/heads/")
            .to_owned()
    };
    PullRequest {
        number: item["pullRequestId"].as_u64().unwrap_or_default(),
        title: owned(item, "/title"),
        author: first(item, &["/createdBy/uniqueName", "/createdBy/displayName"]),
        source: branch("/sourceRefName"),
        target: branch("/targetRefName"),
        head: owned(item, "/lastMergeSourceCommit/commitId"),
        state: match text(item, "/status") {
            "completed" => PullRequestState::Merged,
            "abandoned" => PullRequestState::Closed,
            _ => PullRequestState::Open,
        },
        draft: item["isDraft"] == true,
        review_requested: items(&item["reviewers"])
            .iter()
            .any(|reviewer| reviewer["vote"] == 0 && is_user(viewer, reviewer)),
        checks: Checks::Unknown,
    }
}

fn is_user(user: &User, identity: &Value) -> bool {
    ["/id", "/uniqueName", "/displayName"]
        .iter()
        .any(|pointer| {
            let theirs = text(identity, pointer).to_lowercase();
            !theirs.is_empty()
                && [&user.id, &user.login, &user.name]
                    .iter()
                    .any(|ours| ours.to_lowercase() == theirs)
        })
}

/// None when every comment was deleted.
fn thread(thread: &Value) -> Option<ReviewThread> {
    let comments: Vec<&Value> = items(&thread["comments"])
        .iter()
        .filter(|comment| comment["isDeleted"] != true)
        .collect();
    let start = *comments.first()?;
    let system = text(start, "/commentType") == "system";
    let path = text(thread, "/threadContext/filePath").trim_start_matches('/');
    let line = |side: &str| thread["threadContext"][side]["line"].as_u64();
    Some(ReviewThread {
        id: owned(thread, "/id"),
        comment_id: start["id"].as_u64(),
        path: Some(path.to_owned()).filter(|path| !path.is_empty()),
        line: line("rightFileEnd").or_else(|| line("leftFileEnd")),
        system,
        resolvable: !system,
        resolved: matches!(
            text(thread, "/status"),
            "closed" | "fixed" | "wontFix" | "byDesign"
        ),
        comments: comments
            .iter()
            .map(|comment| Comment {
                author: first(comment, &["/author/uniqueName", "/author/displayName"]),
                body: owned(comment, "/content"),
                created_at: owned(comment, "/publishedDate"),
            })
            .collect(),
    })
}

fn find_reviewer(api: &Api, name: &str) -> Result<Value> {
    let organization = api
        .repository
        .owner_path
        .split('/')
        .next()
        .unwrap_or_default();
    let url = format!(
        "https://vssps.dev.azure.com/{}/_apis/identities?searchFilter=General&filterValue={}\
         &queryMembership=None&api-version=7.1-preview.1",
        encode(organization),
        encode(name)
    );
    let found = api.send(Method::GET, &url, None)?.data;
    let wanted = name.to_lowercase();
    let names = [
        "/properties/Account/$value",
        "/properties/Mail/$value",
        "/providerDisplayName",
        "/customDisplayName",
    ];
    // Never someone who only looks similar.
    items(&found["value"])
        .iter()
        .find(|identity| {
            names
                .iter()
                .any(|name| text(identity, name).to_lowercase() == wanted)
        })
        .map(|identity| json!({ "id": identity["id"] }))
        .ok_or_else(|| Error::rejected(format!("Azure reviewer not found: {name}")))
}

/// Mentions the work items the text does not mention yet, so that Azure
/// Boards links them.
fn description(body: &str, work_items: &[u64]) -> String {
    let mut text = body.trim_end().to_owned();
    let mentioned = |id: &u64| {
        let mention = format!("ab#{id}");
        text.to_lowercase()
            .match_indices(&mention)
            .any(|(at, _)| !text[at + mention.len()..].starts_with(|c: char| c.is_ascii_digit()))
    };
    let missing: Vec<String> = work_items
        .iter()
        .filter(|id| !mentioned(id))
        .map(|id| format!("AB#{id}"))
        .collect();
    if !missing.is_empty() {
        let separator = if text.is_empty() { "" } else { "\n\n" };
        text.push_str(&format!("{separator}{}", missing.join("\n")));
    }
    text
}
