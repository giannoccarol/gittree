//! Pull requests as GitTree shows them, the same for every provider.

use gittree_core::remote_url::{Provider, RemoteInfo};
use gittree_core::{Error, Result};
use serde::{Deserialize, Serialize};

/// A repository whose provider GitTree can talk to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedRepository {
    pub provider: Provider,
    /// `owner`, `group/subgroup` or `organization/project`.
    pub owner_path: String,
    pub name: String,
    pub web_base: String,
}

impl HostedRepository {
    pub fn new(remote: &RemoteInfo) -> Result<Self> {
        let provider = remote.provider;
        let supported = match provider {
            Some(Provider::GitHub) => remote.host == "github.com",
            Some(Provider::GitLab) => remote.host == "gitlab.com",
            Some(Provider::Azure) => true,
            _ => false,
        };
        let Some(provider) = provider.filter(|_| supported) else {
            return Err(Error::rejected(format!(
                "Pull requests are not available for {}",
                remote.host
            )));
        };
        let segment = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.contains(|c: char| c.is_control() || "/\\?#".contains(c))
        };
        if remote.owner_path.len() > 500
            || !remote.owner_path.split('/').all(segment)
            || !segment(&remote.repository)
        {
            return Err(Error::rejected("Invalid hosting repository"));
        }
        // Azure DevOps projects can have spaces: `My%20Project` in the address.
        let decode = |text: &str| {
            percent_encoding::percent_decode_str(text)
                .decode_utf8_lossy()
                .into_owned()
        };
        Ok(Self {
            provider,
            owner_path: decode(&remote.owner_path),
            name: decode(&remote.repository),
            web_base: remote.web_base.clone(),
        })
    }

    pub fn pull_request_url(&self, number: u64) -> String {
        let page = match self.provider {
            Provider::GitLab => "-/merge_requests",
            Provider::Azure => "pullrequest",
            Provider::GitHub | Provider::Bitbucket => "pull",
        };
        format!("{}/{page}/{number}", self.web_base)
    }
}

/// Name used in saved data and messages.
pub fn provider_key(provider: Provider) -> &'static str {
    match provider {
        Provider::GitHub => "github",
        Provider::GitLab => "gitlab",
        Provider::Azure => "azure",
        Provider::Bitbucket => "bitbucket",
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct User {
    pub id: String,
    pub login: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestState {
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Checks {
    #[default]
    Unknown,
    Running,
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub source: String,
    pub target: String,
    pub head: String,
    pub state: PullRequestState,
    pub draft: bool,
    /// The connected user still has to review it.
    pub review_requested: bool,
    pub checks: Checks,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Modified,
    Removed,
    Renamed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FileStatus,
    /// Unknown when the provider does not send the patch.
    pub changes: Option<LineChanges>,
    /// None for binary or very large files, and for Azure DevOps.
    pub patch: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineChanges {
    pub additions: u64,
    pub deletions: u64,
}

impl LineChanges {
    /// Counts the changes of a patch without file headers.
    pub fn of_patch(patch: &str) -> Self {
        let count = |sign| patch.lines().filter(|line| line.starts_with(sign)).count() as u64;
        Self {
            additions: count('+'),
            deletions: count('-'),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Requested,
    Commented,
    Approved,
    ChangesRequested,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reviewer {
    pub login: String,
    pub verdict: Verdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRun {
    pub name: String,
    pub result: Checks,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub author: String,
    pub body: String,
    /// ISO 8601 text of the provider.
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThread {
    pub id: String,
    /// First comment: GitHub needs it to post a reply.
    pub comment_id: Option<u64>,
    pub path: Option<String>,
    pub line: Option<u64>,
    /// An event the provider wrote by itself: nobody can answer it.
    pub system: bool,
    pub resolvable: bool,
    pub resolved: bool,
    pub comments: Vec<Comment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub request_changes: bool,
    pub checkout: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mergeability {
    Unknown,
    Ready,
    Blocked,
    Conflicts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestDetail {
    pub summary: PullRequest,
    pub capabilities: Capabilities,
    pub mergeability: Mergeability,
    pub reviewers: Vec<Reviewer>,
    pub checks: Vec<CheckRun>,
    /// First page of `files`.
    pub files: Page<PullRequestFile>,
    pub threads: Vec<ReviewThread>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    Open,
    ReviewRequested,
    Authored,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewPullRequest {
    pub title: String,
    pub body: String,
    pub source: String,
    pub target: String,
    pub draft: bool,
    pub reviewers: Vec<String>,
    pub labels: Vec<String>,
    /// GitHub and GitLab.
    pub assignees: Vec<String>,
    /// Azure DevOps.
    pub work_items: Vec<u64>,
    /// GitHub: maintainers may push to the source branch.
    pub maintainer_can_modify: bool,
    /// GitLab: the source branch goes away after the merge.
    pub remove_source_branch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedPullRequest {
    pub summary: PullRequest,
    pub url: String,
    /// The pull request exists, but these details could not be set.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReviewEvent {
    #[default]
    Comment,
    Approve,
    RequestChanges,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineComment {
    pub path: String,
    pub line: u64,
    /// The comment is on the version before the change.
    #[serde(default)]
    pub on_old_version: bool,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewReply {
    pub thread_id: String,
    pub comment_id: Option<u64>,
    pub body: String,
}

/// A review that is still being written. Sending it takes away each part that
/// the provider accepted, so trying again never posts a comment twice.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewDraft {
    /// Commit under review. The draft is out of date when the head moved.
    pub head: String,
    pub body: String,
    pub event: ReviewEvent,
    pub inline_comments: Vec<InlineComment>,
    pub replies: Vec<ReviewReply>,
}

impl ReviewDraft {
    pub fn is_empty(&self) -> bool {
        self.body.trim().is_empty()
            && self.event == ReviewEvent::Comment
            && self.inline_comments.is_empty()
            && self.replies.is_empty()
    }

    pub(super) fn validate(&self) -> Result<()> {
        gittree_core::validate::commit_hash(&self.head)?;
        if self.is_empty() {
            return Err(Error::rejected("The review is empty"));
        }
        let too_long = |body: &str| body.len() > MAX_BODY || body.contains('\0');
        if too_long(&self.body) {
            return Err(Error::rejected("The review text is too long"));
        }
        for comment in &self.inline_comments {
            let relative = !comment.path.is_empty()
                && comment
                    .path
                    .split('/')
                    .all(|part| !matches!(part, "" | "." | ".."));
            if !relative || comment.line == 0 {
                return Err(Error::rejected("Invalid position of a review comment"));
            }
        }
        let comments = self.inline_comments.iter().map(|comment| &comment.body);
        for body in comments.chain(self.replies.iter().map(|reply| &reply.body)) {
            if body.trim().is_empty() || too_long(body) {
                return Err(Error::rejected("A review comment is empty or too long"));
            }
        }
        Ok(())
    }
}

pub(super) const MAX_BODY: usize = 65_536;
