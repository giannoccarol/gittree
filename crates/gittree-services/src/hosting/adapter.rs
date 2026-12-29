//! What a provider has to offer, and helpers the providers share.

use gittree_core::Result;
use gittree_core::remote_url::Provider;

use super::api::Api;
use super::model::*;

/// Endpoints and formats of one provider stay behind this trait.
pub(super) trait Adapter: Sync {
    fn list(&self, api: &Api, page: u32, filter: Filter, search: &str)
    -> Result<Page<PullRequest>>;
    fn detail(&self, api: &Api, number: u64) -> Result<PullRequestDetail>;
    fn files(&self, api: &Api, number: u64, page: u32) -> Result<Page<PullRequestFile>>;
    fn resolve_thread(&self, api: &Api, number: u64, thread: &str, resolved: bool) -> Result<()>;
    fn submit_review(&self, api: &Api, number: u64, progress: &mut Progress) -> Result<()>;
    fn create(&self, api: &Api, new: &NewPullRequest) -> Result<CreatedPullRequest>;
}

pub(super) fn adapter(provider: Provider) -> &'static dyn Adapter {
    match provider {
        Provider::GitLab => &super::gitlab::GitLab,
        Provider::Azure => &super::azure::Azure,
        // `HostedRepository::new` refuses Bitbucket.
        Provider::GitHub | Provider::Bitbucket => &super::github::GitHub,
    }
}

/// A review being sent. Every accepted part leaves the draft at once.
pub(super) struct Progress<'a> {
    draft: &'a mut ReviewDraft,
    save: &'a dyn Fn(&ReviewDraft) -> Result<()>,
}

impl<'a> Progress<'a> {
    pub fn new(draft: &'a mut ReviewDraft, save: &'a dyn Fn(&ReviewDraft) -> Result<()>) -> Self {
        Self { draft, save }
    }

    pub fn draft(&self) -> &ReviewDraft {
        self.draft
    }

    pub fn save(&mut self, change: impl FnOnce(&mut ReviewDraft)) -> Result<()> {
        change(self.draft);
        (self.save)(self.draft)
    }

    pub fn inline_comments(&mut self, send: impl Fn(&InlineComment) -> Result<()>) -> Result<()> {
        while let Some(comment) = self.draft.inline_comments.first() {
            send(comment)?;
            self.save(|draft| drop(draft.inline_comments.remove(0)))?;
        }
        Ok(())
    }

    pub fn replies(&mut self, send: impl Fn(&ReviewReply) -> Result<()>) -> Result<()> {
        while let Some(reply) = self.draft.replies.first() {
            send(reply)?;
            self.save(|draft| drop(draft.replies.remove(0)))?;
        }
        Ok(())
    }

    pub fn body(&mut self, send: impl Fn(&str) -> Result<()>) -> Result<()> {
        if !self.draft.body.trim().is_empty() {
            send(&self.draft.body)?;
            self.save(|draft| draft.body.clear())?;
        }
        Ok(())
    }

    /// Runs for an approval or a request for changes.
    pub fn verdict(&mut self, send: impl Fn(ReviewEvent) -> Result<()>) -> Result<()> {
        if self.draft.event != ReviewEvent::Comment {
            send(self.draft.event)?;
            self.save(|draft| draft.event = ReviewEvent::Comment)?;
        }
        Ok(())
    }
}

/// `search` is lowercase.
pub(super) fn matches_search(item: &PullRequest, search: &str) -> bool {
    search.is_empty()
        || item.title.to_lowercase().contains(search)
        || item.source.to_lowercase().contains(search)
        || item.number.to_string() == search.trim_start_matches(['#', '!'])
}

pub(super) fn in_parallel<A: Send, B: Send, C: Send, D: Send>(
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
    c: impl FnOnce() -> C + Send,
    d: impl FnOnce() -> D + Send,
) -> (A, B, C, D) {
    std::thread::scope(|scope| {
        let (a, b, c) = (scope.spawn(a), scope.spawn(b), scope.spawn(c));
        let d = d();
        let join = "a request thread panicked";
        (
            a.join().expect(join),
            b.join().expect(join),
            c.join().expect(join),
            d,
        )
    })
}
