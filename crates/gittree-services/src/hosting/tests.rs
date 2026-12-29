use super::*;
use crate::http::Response;
use crate::http::fake::{FakeHttp, answer};
use crate::vault::KeyStore;
use gittree_core::remote_url::parse_remote_url;
use serde_json::json;

struct NoKeyring;

impl KeyStore for NoKeyring {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        Err(Error::Io("no keyring".into()))
    }

    fn store(&self, _: &[u8]) -> Result<()> {
        self.load().map(drop)
    }
}

fn repository(url: &str) -> HostedRepository {
    HostedRepository::new(&parse_remote_url(url).unwrap()).unwrap()
}

fn github() -> HostedRepository {
    repository("https://github.com/owner/repo.git")
}

fn gitlab() -> HostedRepository {
    repository("git@gitlab.com:group/sub/repo.git")
}

fn azure() -> HostedRepository {
    repository("https://dev.azure.com/contoso/platform/_git/widgets")
}

fn service(
    answer: impl Fn(&Request) -> Response + Send + Sync + 'static,
) -> (HostingService, FakeHttp) {
    let http = FakeHttp::new(answer);
    let vault = Vault::new("unused", NoKeyring);
    for provider in ["github", "gitlab", "azure"] {
        let user = User {
            id: "id-1".into(),
            login: "Me".into(),
            name: "My Name".into(),
        };
        let account = Account {
            access_token: "top-secret".into(),
            user,
            ..Account::default()
        };
        vault.set_account(provider, &account).unwrap();
    }
    let clients = OAuthClients {
        github: Some("client".into()),
        gitlab: Some("client".into()),
    };
    let mut service = HostingService::new(Arc::new(vault), Arc::new(http.clone()), clients);
    service.second = Duration::ZERO;
    (service, http)
}

fn draft() -> ReviewDraft {
    let comment = |path: &str, line, body: &str| InlineComment {
        path: path.into(),
        line,
        on_old_version: false,
        body: body.into(),
    };
    ReviewDraft {
        head: "a".repeat(40),
        body: "summary".into(),
        event: ReviewEvent::Approve,
        inline_comments: vec![
            comment("one.rs", 1, "first"),
            comment("two.rs", 2, "second"),
        ],
        replies: vec![ReviewReply {
            thread_id: "thread".into(),
            comment_id: Some(5),
            body: "reply".into(),
        }],
    }
}

#[test]
fn only_supported_hosts_are_accepted() {
    let new = |url| HostedRepository::new(&parse_remote_url(url).unwrap());
    assert!(new("https://github.example.com/a/b").is_err());
    assert!(new("https://bitbucket.org/a/b").is_err());
    assert!(new("https://example.com/a/b").is_err());
    assert_eq!(
        github().pull_request_url(3),
        "https://github.com/owner/repo/pull/3"
    );
    assert_eq!(
        gitlab().pull_request_url(3),
        "https://gitlab.com/group/sub/repo/-/merge_requests/3"
    );
    let azure = azure().pull_request_url(3);
    assert_eq!(
        azure,
        "https://dev.azure.com/contoso/platform/_git/widgets/pullrequest/3"
    );
}

#[test]
fn github_list_is_filtered_and_paged() {
    let (service, http) = service(|_| Response {
        headers: vec![("link".into(), "<next>; rel=\"next\"".into())],
        ..answer(
            200,
            json!([
                { "number": 7, "title": "Improve graph", "user": { "login": "alice" },
                  "head": { "ref": "feature/graph", "sha": "abc" }, "base": { "ref": "main" },
                  "state": "open", "draft": false, "requested_reviewers": [{ "login": "Me" }] },
                { "number": 8, "title": "Other graph", "state": "closed", "merged_at": "2026-01-01" },
            ]),
        )
    });
    let page = service
        .pull_requests(&github(), 1, Filter::ReviewRequested, " Graph ")
        .unwrap();
    assert_eq!((page.items.len(), page.has_more), (1, true));
    assert_eq!(page.items[0].source, "feature/graph");
    let all = service
        .pull_requests(&github(), 1, Filter::All, "#8")
        .unwrap();
    assert_eq!(all.items[0].state, PullRequestState::Merged);
    assert_eq!(
        http.calls()[0],
        "GET https://api.github.com/repos/owner/repo/pulls?state=open&per_page=50&page=1"
    );
    assert!(
        http.request(0)
            .headers
            .contains(&("authorization", "Bearer top-secret".into()))
    );
    // Not a list: the call failed even though the status says otherwise.
    let (service, _) = self::service(|_| answer(200, "{}"));
    for repository in [github(), gitlab(), azure()] {
        assert!(
            service
                .pull_requests(&repository, 1, Filter::Open, "")
                .is_err()
        );
    }
}

#[test]
fn github_detail_joins_every_source() {
    let (service, _) = service(|request| {
        let url = request.url.as_str();
        answer(
            200,
            if url.ends_with("/graphql") {
                json!({ "data": { "repository": { "pullRequest": { "reviewThreads": { "nodes": [{
                "id": "T1", "isResolved": true, "comments": { "nodes": [
                    { "databaseId": 11, "body": "why?", "path": "a.rs", "line": null,
                      "originalLine": 4, "author": { "login": "bob" } },
                    { "databaseId": 12, "body": "because", "author": null },
                ] } }] } } } } })
            } else if url.contains("/reviews") {
                json!([
                    { "user": { "login": "bob" }, "state": "APPROVED" },
                    { "user": { "login": "bob" }, "state": "COMMENTED" },
                    { "user": { "login": "eve" }, "state": "CHANGES_REQUESTED" },
                ])
            } else if url.contains("/check-runs") {
                json!({ "check_runs": [
                { "name": "build", "status": "completed", "conclusion": "success" },
                { "name": "test", "status": "in_progress" },
            ] })
            } else if url.contains("/files") {
                json!([{ "filename": "new.rs", "previous_filename": "old.rs", "status": "renamed",
                     "additions": 2, "deletions": 1, "patch": "@@ -1 +1,2 @@" }])
            } else {
                json!({ "number": 9, "state": "open", "head": { "sha": "abc" }, "mergeable": false,
                    "requested_reviewers": [{ "login": "eve" }] })
            },
        )
    });
    let detail = service.pull_request(&github(), 9).unwrap();
    assert_eq!(detail.summary.checks, Checks::Running);
    assert_eq!(detail.mergeability, Mergeability::Conflicts);
    assert_eq!(
        detail.reviewers,
        [
            Reviewer {
                login: "bob".into(),
                verdict: Verdict::Approved
            },
            Reviewer {
                login: "eve".into(),
                verdict: Verdict::Requested
            },
        ]
    );
    assert_eq!(detail.files.items[0].old_path.as_deref(), Some("old.rs"));
    let thread = &detail.threads[0];
    assert_eq!(
        (thread.comment_id, thread.line, thread.resolved),
        (Some(11), Some(4), true)
    );
    assert_eq!(thread.comments.len(), 2);
}

#[test]
fn a_github_review_is_one_request_and_is_never_repeated() {
    let failures = AtomicBool::new(true);
    let (service, http) = service(move |request| {
        if request.url.ends_with("/replies") && failures.swap(false, Ordering::Relaxed) {
            return answer(500, json!({ "message": "temporary failure" }));
        }
        answer(200, "{}")
    });
    let mut draft = draft();
    let error = service.submit_review(&github(), 4, &mut draft).unwrap_err();
    assert_eq!(error.to_string(), "temporary failure");
    let review = http.body("/pulls/4/reviews");
    assert_eq!(
        (&review["event"], &review["comments"][1]["line"]),
        (&json!("APPROVE"), &json!(2))
    );
    // Only the reply is left, also in the saved draft.
    let saved = service.draft(&github(), 4, &draft.head).unwrap().unwrap();
    assert_eq!((&saved.draft, saved.stale), (&draft, false));
    assert!(draft.inline_comments.is_empty() && draft.replies.len() == 1);
    service.submit_review(&github(), 4, &mut draft).unwrap();
    assert_eq!(
        http.calls()
            .iter()
            .filter(|call| call.ends_with("/reviews"))
            .count(),
        1
    );
    assert_eq!(service.draft(&github(), 4, "x").unwrap(), None);
}

#[test]
fn a_gitlab_review_continues_where_it_stopped() {
    let failures = AtomicBool::new(true);
    let (service, http) = service(move |request| {
        let second = request
            .body
            .as_ref()
            .is_some_and(|body| body.contains("second"));
        if second && failures.swap(false, Ordering::Relaxed) {
            return answer(500, json!({ "message": "temporary failure" }));
        }
        answer(
            200,
            json!({ "iid": 4, "diff_refs": {
            "base_sha": "base", "start_sha": "start", "head_sha": "a".repeat(40) } }),
        )
    });
    let mut draft = draft();
    assert!(service.submit_review(&gitlab(), 4, &mut draft).is_err());
    service.submit_review(&gitlab(), 4, &mut draft).unwrap();
    assert!(draft.is_empty());
    let calls = http.calls();
    let count = |end: &str| calls.iter().filter(|call| call.ends_with(end)).count();
    assert_eq!(
        count("/merge_requests/4/discussions"),
        3,
        "first, second twice"
    );
    assert_eq!(
        (count("/thread/notes"), count("/4/notes"), count("/approve")),
        (1, 1, 1)
    );
    let position = &http.body("/discussions")["position"];
    assert_eq!(
        (&position["base_sha"], &position["new_line"]),
        (&json!("base"), &json!(2))
    );

    let mut changes = ReviewDraft {
        event: ReviewEvent::RequestChanges,
        ..self::draft()
    };
    let error = service
        .submit_review(&gitlab(), 4, &mut changes)
        .unwrap_err();
    assert!(error.to_string().contains("does not support"), "{error}");
    let mut old = ReviewDraft {
        head: "b".repeat(40),
        ..self::draft()
    };
    let error = service.submit_review(&gitlab(), 4, &mut old).unwrap_err();
    assert!(error.to_string().contains("new commits"), "{error}");
}

#[test]
fn gitlab_detail_marks_system_notes_and_tolerates_missing_features() {
    let (service, _) = service(|request| {
        let url = request.url.as_str();
        if url.ends_with("/approvals") || url.contains("/pipelines") {
            return answer(403, json!({ "message": "403 Forbidden" }));
        }
        answer(
            200,
            if url.contains("/discussions") {
                json!([
                    { "id": "d1", "notes": [{ "system": true, "body": "added 1 commit" }] },
                    { "id": "d2", "notes": [{ "id": 3, "author": { "username": "bob" }, "body": "hm",
                        "resolvable": true, "resolved": false,
                        "position": { "new_path": "a.rs", "new_line": 8 } }] },
                ])
            } else if url.contains("/diffs") {
                json!([{ "new_path": "a.rs", "old_path": "a.rs", "diff": "@@ -1 +1 @@\n-a\n+b\n+c\n" }])
            } else {
                json!({ "iid": 2, "title": "Draft: x", "state": "opened", "sha": "abc",
                    "detailed_merge_status": "not_approved", "reviewers": [{ "username": "Me" }] })
            },
        )
    });
    let detail = service.pull_request(&gitlab(), 2).unwrap();
    assert!(detail.summary.draft && detail.summary.review_requested);
    assert_eq!(detail.mergeability, Mergeability::Blocked);
    assert_eq!(
        detail.files.items[0].changes,
        Some(LineChanges {
            additions: 2,
            deletions: 1
        })
    );
    let [event, thread] = detail.threads.as_slice() else {
        panic!("{:?}", detail.threads);
    };
    assert_eq!((event.system, event.resolvable), (true, false));
    assert_eq!(event.comments[0].body, "added 1 commit");
    assert_eq!(
        (thread.line, thread.system, thread.resolvable),
        (Some(8), false, true)
    );
}

#[test]
fn azure_uses_the_connected_identity() {
    let (service, http) = service(|request| {
        answer(
            200,
            if request.url.contains("/iterations/2/") {
                json!({ "changeEntries": [
            { "changeType": "edit, rename", "item": { "path": "/new.rs" }, "originalPath": "/old.rs" },
            { "changeType": "add", "item": { "path": "/dir", "isFolder": true } },
        ] })
            } else if request.url.contains("/iterations") {
                json!({ "value": [{ "id": 1 }, { "id": 2, "sourceRefCommit": { "commitId": "abc" } }] })
            } else if request.url.contains("/threads") {
                json!({ "value": [
            { "id": 1, "comments": [{ "commentType": "system", "content": "voted" }] },
            { "id": 2, "status": "closed", "comments": [{ "id": 1, "content": "hm" }],
              "threadContext": { "filePath": "/new.rs", "rightFileEnd": { "line": 3 } } },
        ] })
            } else if request.url.contains("searchCriteria") {
                json!({ "value": [
            { "pullRequestId": 1, "sourceRefName": "refs/heads/a", "status": "active",
              "createdBy": { "uniqueName": "ME" } },
            { "pullRequestId": 2, "status": "active", "createdBy": { "uniqueName": "bob" },
              "reviewers": [{ "id": "id-1", "vote": 0 }] },
        ] })
            } else {
                json!({ "pullRequestId": 5, "status": "completed", "mergeStatus": "conflicts" })
            },
        )
    });
    let azure = azure();
    let numbers = |filter| -> Vec<u64> {
        let page = service.pull_requests(&azure, 1, filter, "").unwrap();
        page.items.iter().map(|item| item.number).collect()
    };
    assert_eq!(
        (numbers(Filter::Authored), numbers(Filter::ReviewRequested)),
        (vec![1], vec![2])
    );
    assert_eq!(
        http.calls()[0],
        "GET https://dev.azure.com/contoso/platform/_apis/git/repositories/\
        widgets/pullrequests?searchCriteria.status=active&$top=50&$skip=0&api-version=7.1-preview"
    );
    let detail = service.pull_request(&azure, 5).unwrap();
    assert_eq!(
        (detail.summary.head.as_str(), detail.summary.state),
        ("abc", PullRequestState::Merged)
    );
    assert_eq!(detail.files.items.len(), 1);
    assert_eq!(detail.files.items[0].old_path.as_deref(), Some("old.rs"));
    assert_eq!(detail.threads.len(), 2);
    assert!(detail.threads[0].system && !detail.threads[0].resolvable);
    assert_eq!(detail.threads[1].path.as_deref(), Some("new.rs"));

    service.submit_review(&azure, 5, &mut draft()).unwrap();
    let vote = http
        .calls()
        .into_iter()
        .find(|call| call.starts_with("PUT"))
        .unwrap();
    assert!(
        vote.ends_with("/pullrequests/5/reviewers/id-1?api-version=7.1-preview"),
        "{vote}"
    );
}

#[test]
fn an_azure_pull_request_opens_without_its_files_and_discussions() {
    let (service, _) = service(|request| {
        if request.url.contains("/threads") || request.url.contains("/iterations") {
            return answer(500, json!({ "message": "temporary failure" }));
        }
        answer(
            200,
            json!({ "pullRequestId": 5, "title": "Still here", "status": "active",
                "lastMergeSourceCommit": { "commitId": "abc" } }),
        )
    });
    let detail = service.pull_request(&azure(), 5).unwrap();
    assert_eq!(
        (detail.summary.title.as_str(), detail.summary.head.as_str()),
        ("Still here", "abc")
    );
    assert!(detail.files.items.is_empty() && detail.threads.is_empty());
}

#[test]
fn an_approval_needs_no_text() {
    let (service, http) = service(|_| answer(200, "{}"));
    let empty = |event| ReviewDraft {
        head: "a".repeat(40),
        event,
        ..ReviewDraft::default()
    };
    service
        .submit_review(&github(), 4, &mut empty(ReviewEvent::Approve))
        .unwrap();
    assert_eq!(http.body("/pulls/4/reviews")["event"], "APPROVE");
    // GitHub refuses a comment that says nothing, and the others would have
    // nothing to send.
    assert!(
        service
            .submit_review(&github(), 4, &mut empty(ReviewEvent::Comment))
            .is_err()
    );
}

fn new_pull_request() -> NewPullRequest {
    NewPullRequest {
        title: " Title ".into(),
        body: "Text for AB#12".into(),
        source: "feature/a".into(),
        target: "main".into(),
        draft: true,
        reviewers: vec!["ada".into()],
        labels: vec!["ui".into(), "bug".into()],
        work_items: vec![12, 1],
        ..NewPullRequest::default()
    }
}

#[test]
fn creates_pull_requests_with_warnings_for_the_details() {
    let (service, http) = service(|request| {
        if request.url.ends_with("/labels") {
            return answer(
                422,
                json!({ "message": "Validation Failed",
                "errors": [{ "message": "no such label" }] }),
            );
        }
        answer(
            201,
            json!({ "number": 6, "state": "open", "html_url": "https://github.com/x" }),
        )
    });
    let created = service
        .create_pull_request(&github(), &new_pull_request())
        .unwrap();
    assert_eq!(
        (created.summary.number, created.url.as_str()),
        (6, "https://github.com/x")
    );
    assert_eq!(created.warnings, ["Validation Failed no such label"]);
    assert_eq!(http.body("/pulls")["title"], "Title");
    assert_eq!(
        http.body("/requested_reviewers")["reviewers"],
        json!(["ada"])
    );

    let same = NewPullRequest {
        source: "main".into(),
        ..new_pull_request()
    };
    assert!(service.create_pull_request(&github(), &same).is_err());
    let untitled = NewPullRequest {
        title: " ".into(),
        ..new_pull_request()
    };
    assert!(service.create_pull_request(&github(), &untitled).is_err());
}

#[test]
fn people_are_found_by_exact_name_only() {
    let found = |request: &Request| {
        if request.url.contains("username=") {
            json!([])
        } else if request.url.contains("search=") {
            json!([{ "id": 1, "name": "Ada Two" }])
        } else {
            json!({ "iid": 3, "web_url": "https://gitlab.com/x" })
        }
    };
    let (gitlab_service, http) = service(move |request| answer(200, found(request)));
    let created = gitlab_service
        .create_pull_request(&gitlab(), &new_pull_request())
        .unwrap();
    assert_eq!(created.warnings, ["GitLab user not found: ada"]);
    let body = http.body("/merge_requests");
    assert_eq!(
        (&body["title"], &body["labels"]),
        (&json!("Draft: Title"), &json!("ui,bug"))
    );

    let (azure_service, http) = service(|request| {
        answer(
            200,
            if request.url.contains("_apis/identities") {
                json!({ "value": [
                { "id": "x", "providerDisplayName": "Ada Two" },
                { "id": "y", "properties": { "Mail": { "$value": "ADA" } } },
            ] })
            } else {
                json!({ "pullRequestId": 3 })
            },
        )
    });
    let created = azure_service
        .create_pull_request(&azure(), &new_pull_request())
        .unwrap();
    assert!(created.url.ends_with("/pullrequest/3") && created.warnings.is_empty());
    let body = http.body("/pullrequests?api-version=7.1-preview");
    assert_eq!(body["reviewers"], json!([{ "id": "y" }]));
    assert_eq!(body["description"], "Text for AB#12\n\nAB#1");
}

#[test]
fn threads_are_resolved_with_the_call_of_each_provider() {
    let (service, http) = service(|_| answer(200, "{}"));
    service.resolve_thread(&github(), 1, "T", true).unwrap();
    service.resolve_thread(&gitlab(), 1, "d/1", false).unwrap();
    service.resolve_thread(&azure(), 1, "4", true).unwrap();
    let calls = http.calls();
    assert_eq!(calls[0], "POST https://api.github.com/graphql");
    assert_eq!(
        calls[1],
        "PUT https://gitlab.com/api/v4/projects/group%2Fsub%2Frepo/\
        merge_requests/1/discussions/d%2F1"
    );
    assert!(
        calls[2].starts_with("PATCH") && calls[2].contains("/threads/4?"),
        "{}",
        calls[2]
    );
}

#[test]
fn tokens_are_checked_before_they_are_saved() {
    let (service, http) = service(|_| {
        answer(
            200,
            json!({ "authenticatedUser": {
        "id": "guid", "providerDisplayName": "ada@contoso.com", "customDisplayName": "Ada" } }),
        )
    });
    assert!(service.set_token(Provider::Azure, "short", None).is_err());
    let token = "t".repeat(52);
    let user = service
        .set_token(Provider::Azure, &token, Some(&azure()))
        .unwrap();
    assert_eq!(
        (user.login.as_str(), user.name.as_str()),
        ("ada@contoso.com", "Ada")
    );
    assert_eq!(
        http.calls()[0],
        "GET https://dev.azure.com/contoso/_apis/connectionData?api-version=7.1-preview"
    );
    let status = service.status(Provider::Azure).unwrap();
    assert_eq!(status.user, Some(user));
    assert!(!status.browser_sign_in && status.warning.is_some());
    service.sign_out(Provider::Azure).unwrap();
    assert!(
        service
            .pull_requests(&azure(), 1, Filter::Open, "")
            .is_err()
    );

    // Azure DevOps shows a sign-in page instead of an error.
    let (service, _) = self::service(|_| answer(203, "<html>"));
    let error = service
        .set_token(Provider::Azure, &token, None)
        .unwrap_err();
    assert!(error.to_string().contains("refused"), "{error}");
}

#[test]
fn the_device_flow_waits_for_the_user() {
    let step = std::sync::atomic::AtomicUsize::new(0);
    let (service, http) = service(move |request| {
        if request.url.ends_with("/device/code") {
            return answer(
                200,
                json!({ "device_code": "d", "user_code": "AB-CD",
                "verification_uri": "https://github.com/login/device", "interval": 1 }),
            );
        }
        if request.url.ends_with("/user") {
            return answer(200, json!({ "id": 1, "login": "octocat" }));
        }
        match step.fetch_add(1, Ordering::Relaxed) {
            0 => answer(400, json!({ "error": "authorization_pending" })),
            1 => answer(200, json!({ "error": "slow_down" })),
            _ => answer(
                200,
                json!({ "access_token": "new", "refresh_token": "r", "expires_in": 5 }),
            ),
        }
    });
    let login = service.start_login(Provider::GitHub).unwrap();
    assert_eq!(
        (login.user_code.as_str(), login.interval),
        ("AB-CD", Duration::from_secs(5))
    );
    assert_eq!(
        service
            .finish_login(&login, &AtomicBool::new(true))
            .unwrap(),
        None
    );
    let user = service
        .finish_login(&login, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    assert_eq!(user.login, "octocat");
    let calls = http.calls().len();
    // The token is about to expire: it is refreshed before the next call.
    let _ = service.pull_requests(&github(), 1, Filter::Open, "");
    assert_eq!(
        http.calls()[calls],
        "POST https://github.com/login/oauth/access_token"
    );
    let form = http.request(calls).body.unwrap();
    assert!(
        form.contains("grant_type=refresh_token&refresh_token=r"),
        "{form}"
    );

    assert!(service.start_login(Provider::Azure).is_err());
    let expired = DeviceLogin {
        deadline: Instant::now(),
        ..login
    };
    assert!(
        service
            .finish_login(&expired, &AtomicBool::new(false))
            .is_err()
    );
    let (service, _) = self::service(|_| {
        answer(
            200,
            json!({
        "device_code": "d", "user_code": "x", "verification_uri": "https://evil.example/device" }),
        )
    });
    let error = service.start_login(Provider::GitHub).unwrap_err();
    assert!(error.to_string().contains("unsafe"), "{error}");
}

#[test]
fn invalid_drafts_are_refused() {
    let (service, http) = service(|_| answer(200, "{}"));
    let submit = |mut draft: ReviewDraft| service.submit_review(&github(), 1, &mut draft);
    assert!(
        submit(ReviewDraft {
            head: "x".into(),
            ..draft()
        })
        .is_err()
    );
    assert!(
        submit(ReviewDraft {
            head: "a".repeat(40),
            ..ReviewDraft::default()
        })
        .is_err()
    );
    for path in ["../a", "/a", "a//b", ""] {
        let mut draft = draft();
        draft.inline_comments[0].path = path.into();
        assert!(submit(draft).is_err(), "{path}");
    }
    let mut empty = draft();
    empty.replies[0].body = " ".into();
    assert!(submit(empty).is_err());
    assert!(http.calls().is_empty());
}

#[test]
fn provider_errors_are_explained() {
    let failure = |status, body: &str, headers: Vec<(String, String)>| {
        read_json(&Response {
            headers,
            ..answer(status, body)
        })
        .unwrap_err()
        .to_string()
    };
    let limit = vec![("x-ratelimit-remaining".into(), "0".into())];
    assert!(failure(429, r#"{"message":"Slow down"}"#, limit).starts_with("Slow down The request"));
    assert_eq!(
        failure(401, r#"{"error_description":"Expired"}"#, Vec::new()),
        "Expired"
    );
    assert_eq!(
        failure(400, r#"{"message":{"a":["b"]}}"#, Vec::new()),
        r#"{"a":["b"]}"#
    );
    assert_eq!(
        failure(502, "<html>", Vec::new()),
        "The provider answered with HTTP 502"
    );
}
