//! Answers as GitHub would, without the network.

use gittree_core::{Error, Result};
use gittree_services::http::{HttpClient, Method, Request, Response, Sink};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

/// Remembers what the program sent.
#[derive(Clone, Default)]
pub struct GitHub {
    sent: Arc<Mutex<Vec<(String, Value)>>>,
}

impl GitHub {
    /// Path and body of each request that changes something.
    pub fn sent(&self) -> Vec<(String, Value)> {
        self.sent.lock().unwrap().clone()
    }
}

fn pull(number: u64, title: &str, author: &str, source: &str) -> Value {
    json!({
        "number": number, "title": title, "state": "open", "draft": number == 40,
        "user": { "login": author },
        "head": { "ref": source, "sha": HEAD }, "base": { "ref": "main" },
        "requested_reviewers": if number == 41 { json!([{ "login": "octocat" }]) } else { json!([]) },
        "mergeable": true, "mergeable_state": "clean",
        "html_url": format!("https://github.com/acme/gittree/pull/{number}"),
    })
}

/// What the AI answers to every question.
pub const AI_TITLE: &str = "Make the words of the page calmer";
pub const AI_BODY: &str = "The page says more in less room.\nNothing else changes.";

impl HttpClient for GitHub {
    fn send(&self, request: Request) -> Result<Response> {
        if request.url.starts_with("https://api.anthropic.com") {
            let text = format!("{AI_TITLE}\n{AI_BODY}");
            return Ok(Response {
                status: 200,
                headers: Vec::new(),
                body: json!({ "content": [{ "text": text }] }).to_string(),
            });
        }
        let path = request
            .url
            .strip_prefix("https://api.github.com")
            .unwrap_or_default();
        let path = path.strip_prefix("/repos/acme/gittree").unwrap_or(path);
        let path = path.split('?').next().unwrap_or_default();
        let body: Value = request
            .body
            .as_deref()
            .map_or(Value::Null, |body| serde_json::from_str(body).unwrap());
        if request.method != Method::GET && path != "/graphql" {
            self.sent
                .lock()
                .unwrap()
                .push((path.to_owned(), body.clone()));
        }
        let refused = |(name, value): &(&str, String)| {
            *name == "authorization" && value.ends_with("a-wrong-token")
        };
        if request.headers.iter().any(refused) {
            return Ok(Response {
                status: 401,
                headers: Vec::new(),
                body: json!({ "message": "Bad credentials" }).to_string(),
            });
        }
        let answer = match path {
            "/user" => json!({ "id": 1, "login": "octocat", "name": "Octo Cat" }),
            "/pulls" if request.method == Method::POST => pull(
                43,
                body["title"].as_str().unwrap(),
                "octocat",
                body["head"].as_str().unwrap(),
            ),
            "/pulls" => json!([
                pull(
                    42,
                    "Use the new palette everywhere",
                    "hubot",
                    "feature/palette"
                ),
                pull(
                    41,
                    "Virtualize the branch list",
                    "monalisa",
                    "feature/branch-list"
                ),
                pull(
                    40,
                    "Try a denser commit table",
                    "octocat",
                    "experiment/dense"
                ),
            ]),
            "/pulls/42" => pull(
                42,
                "Use the new palette everywhere",
                "hubot",
                "feature/palette",
            ),
            "/pulls/43" => pull(43, "A new pull request", "octocat", "feature/palette"),
            "/pulls/42/reviews" if request.method == Method::GET => json!([
                { "user": { "login": "monalisa" }, "state": "APPROVED" },
                { "user": { "login": "hubot" }, "state": "CHANGES_REQUESTED" },
            ]),
            "/pulls/42/files" => json!([
                { "filename": "src/theme.js", "status": "modified", "additions": 2, "deletions": 2,
                  "patch": "@@ -1,6 +1,6 @@\n export const colors = {\n-  primary: \"blue\",\n\
                            -  accent: \"red\",\n+  primary: \"teal\",\n+  accent: \"orange\",\n };\n \n \
                            export function pick(name) {" },
                { "filename": "assets/logo.png", "status": "added", "additions": 0, "deletions": 0 },
            ]),
            "/graphql" => json!({ "data": { "repository": { "pullRequest": { "reviewThreads": {
                "nodes": [{ "id": "thread-1", "isResolved": false, "comments": { "nodes": [
                    { "databaseId": 7, "body": "Is orange readable on white?", "path": "src/theme.js",
                      "line": 3, "createdAt": "2026-12-01T10:00:00Z", "author": { "login": "monalisa" } },
                    { "databaseId": 8, "body": "Yes, its contrast is 4.6.", "path": "src/theme.js",
                      "line": 3, "createdAt": "2026-12-02T09:30:00Z", "author": { "login": "hubot" } },
                ] } }],
            } } } } }),
            _ if path.ends_with("/check-runs") => json!({ "check_runs": [
                { "name": "tests", "status": "completed", "conclusion": "success", "html_url": "" },
                { "name": "lint", "status": "completed", "conclusion": "success", "html_url": "" },
            ] }),
            _ if request.method == Method::GET => json!([]),
            _ => json!({}),
        };
        Ok(Response {
            status: 200,
            headers: Vec::new(),
            body: answer.to_string(),
        })
    }

    fn download(&self, url: &str, _: &mut Sink<'_>) -> Result<()> {
        Err(Error::rejected(format!("no download in the tests: {url}")))
    }
}
