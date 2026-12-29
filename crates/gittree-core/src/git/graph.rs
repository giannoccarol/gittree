//! Pages of the history graph read from a snapshot of the refs (ADR-0010).

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError};

use super::exec::GitRunner;
use super::repository::Repository;
use crate::error::{Error, Result, ResultExt};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphCommit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    /// Author date in seconds since the epoch.
    pub date: i64,
    pub subject: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    Head,
    Branch,
    Remote,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRef {
    pub full_name: String,
    pub name: String,
    pub kind: RefKind,
    pub commit: String,
    pub upstream: Option<String>,
}

#[derive(Debug, Clone)]
pub struct GraphPage {
    pub commits: Vec<Arc<GraphCommit>>,
    /// None when the caller already holds the refs of this snapshot.
    pub refs: Option<Vec<GraphRef>>,
    pub next_offset: usize,
    pub has_more: bool,
    /// Pass it back to stay on the same order and to learn about changes.
    pub snapshot: String,
}

/// Notes and the stash are not history: their commits would be unlabeled rows.
const GRAPH_WALK: [&str; 5] = [
    "--exclude=refs/notes/*",
    "--exclude=refs/stash",
    "--all",
    "--topo-order",
    "--date-order",
];
pub(super) const COMMIT_FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s";
const REF_FORMAT: &str = "--format=%(refname)%09%(refname:lstrip=2)%09\
%(if)%(*objectname)%(then)%(*objectname)%(else)%(objectname)%(end)%09%(upstream:lstrip=2)";
const MAX_CACHED_COMMITS: usize = 200_000;
const MAX_PAGE: usize = 1000;

#[derive(Debug, Default)]
pub(super) struct GraphIndex {
    snapshot: Option<Snapshot>,
    commits: CommitCache,
    /// Replace refs and the shallow boundary: they rewrite known commits.
    graft_key: String,
    shallow_file: Option<PathBuf>,
}

#[derive(Debug)]
struct Snapshot {
    id: String,
    refs: Vec<GraphRef>,
    /// The complete order, built by the first page after the first one.
    order: Option<CommitOrder>,
    /// Commits of the bounded first walk, until `order` exists.
    prefix: Vec<String>,
    /// The previous snapshot was read past its first page, so this one will be
    /// too: one complete walk beats a bounded walk followed by a complete one.
    eager: bool,
}

struct RefsState {
    id: String,
    graft_key: String,
    refs: Vec<GraphRef>,
}

/// Commit ids as fixed-width lines of one string: compact for very large
/// histories, and a page is a slice.
#[derive(Debug)]
struct CommitOrder {
    text: String,
    width: usize,
}

impl CommitOrder {
    fn parse(text: String) -> Result<Self> {
        let width = text.find('\n').map_or(0, |at| at + 1);
        let regular = text.is_ascii()
            && (width == 0 && text.is_empty()
                || width > 1
                    && text.len().is_multiple_of(width)
                    && text
                        .as_bytes()
                        .chunks(width)
                        .all(|line| line[width - 1] == b'\n'));
        if regular {
            Ok(Self { text, width })
        } else {
            Err(Error::rejected("Unexpected commit order from git rev-list"))
        }
    }

    fn slice(&self, start: usize, count: usize) -> Vec<String> {
        if self.width == 0 {
            return Vec::new();
        }
        let from = start.saturating_mul(self.width).min(self.text.len());
        self.text[from..]
            .lines()
            .take(count)
            .map(str::to_owned)
            .collect()
    }
}

#[derive(Debug, Default)]
struct CommitCache {
    entries: HashMap<String, (u64, Arc<GraphCommit>)>,
    clock: u64,
}

impl CommitCache {
    fn get(&self, hash: &str) -> Option<Arc<GraphCommit>> {
        self.entries.get(hash).map(|(_, commit)| commit.clone())
    }

    fn insert(&mut self, commits: &[Arc<GraphCommit>], capacity: usize) {
        for commit in commits {
            self.clock += 1;
            self.entries
                .insert(commit.hash.clone(), (self.clock, commit.clone()));
        }
        if self.entries.len() > capacity {
            // Drops the oldest tenth at once, so the cost stays amortized.
            let mut ages: Vec<u64> = self.entries.values().map(|(age, _)| *age).collect();
            let excess = self.entries.len() - capacity / 10 * 9;
            let (_, limit, _) = ages.select_nth_unstable(excess - 1);
            let limit = *limit;
            self.entries.retain(|_, (age, _)| *age > limit);
        }
    }
}

impl GraphIndex {
    fn page(
        &mut self,
        git: &GitRunner,
        offset: usize,
        limit: usize,
        token: Option<&str>,
    ) -> Result<GraphPage> {
        // A later page stays on the snapshot its first page was read from.
        let continues =
            offset > 0 && token.is_some() && self.snapshot.as_ref().map(|s| s.id.as_str()) == token;
        let mut snapshot = if continues {
            self.snapshot
                .take()
                .unwrap_or_else(|| unreachable!("checked above"))
        } else {
            let state = self.read_refs(git)?;
            self.adopt(state)
        };
        let result = self.read_page(git, &mut snapshot, offset, limit, !continues);
        let page = result.map(|(commits, has_more)| GraphPage {
            next_offset: offset + commits.len(),
            commits,
            refs: (token != Some(snapshot.id.as_str())).then(|| snapshot.refs.clone()),
            has_more,
            snapshot: snapshot.id.clone(),
        });
        self.snapshot = Some(snapshot);
        page
    }

    fn read_page(
        &mut self,
        git: &GitRunner,
        snapshot: &mut Snapshot,
        offset: usize,
        limit: usize,
        fresh: bool,
    ) -> Result<(Vec<Arc<GraphCommit>>, bool)> {
        // One more than asked tells whether another page follows.
        let count = limit + 1;
        let beyond_prefix = offset + count > snapshot.prefix.len();
        let mut commits =
            if snapshot.order.is_none() && beyond_prefix && offset == 0 && !snapshot.eager {
                self.read_prefix(git, snapshot, count)?
            } else {
                if snapshot.order.is_none() && beyond_prefix {
                    self.build_order(git, snapshot, fresh)?;
                }
                let hashes = match &snapshot.order {
                    Some(order) => order.slice(offset, count),
                    None => snapshot
                        .prefix
                        .iter()
                        .skip(offset)
                        .take(count)
                        .cloned()
                        .collect(),
                };
                self.read_commits(git, &hashes)?
            };
        let has_more = commits.len() > limit;
        commits.truncate(limit);
        Ok((commits, has_more))
    }

    fn adopt(&mut self, state: RefsState) -> Snapshot {
        let previous = self.snapshot.take();
        if state.graft_key != self.graft_key {
            self.commits = CommitCache::default();
            self.graft_key = state.graft_key;
        }
        match previous {
            Some(snapshot) if snapshot.id == state.id => snapshot,
            previous => Snapshot {
                id: state.id,
                refs: state.refs,
                order: None,
                prefix: Vec::new(),
                eager: previous.is_some_and(|snapshot| snapshot.order.is_some()),
            },
        }
    }

    /// First paint: a bounded walk that also fills the commit cache.
    fn read_prefix(
        &mut self,
        git: &GitRunner,
        snapshot: &mut Snapshot,
        count: usize,
    ) -> Result<Vec<Arc<GraphCommit>>> {
        let max = format!("--max-count={count}");
        let mut args = vec!["log"];
        args.extend(GRAPH_WALK);
        args.extend(["-z", &max, COMMIT_FORMAT]);
        let commits = parse_commits(&git.run(&args)?);
        self.commits.insert(&commits, MAX_CACHED_COMMITS);
        let hashes: Vec<String> = commits.iter().map(|commit| commit.hash.clone()).collect();
        if commits.len() < count {
            // The walk reached the root: this already is the complete order.
            let text: String = hashes
                .iter()
                .flat_map(|hash| [hash.as_str(), "\n"])
                .collect();
            snapshot.order = Some(CommitOrder::parse(text)?);
        } else {
            snapshot.prefix = hashes;
        }
        Ok(commits)
    }

    /// Unless the refs were just read, checks that they did not move during the
    /// walk; otherwise the order belongs to the new state and its new id.
    fn build_order(&mut self, git: &GitRunner, snapshot: &mut Snapshot, fresh: bool) -> Result<()> {
        let mut args = vec!["rev-list"];
        args.extend(GRAPH_WALK);
        let mut order = CommitOrder::parse(git.run(&args)?)?;
        if !fresh {
            let state = self.read_refs(git)?;
            if state.id != snapshot.id {
                *snapshot = self.adopt(state);
                order = CommitOrder::parse(git.run(&args)?)?;
            }
        }
        snapshot.order = Some(order);
        snapshot.prefix = Vec::new();
        Ok(())
    }

    fn read_commits(
        &mut self,
        git: &GitRunner,
        hashes: &[String],
    ) -> Result<Vec<Arc<GraphCommit>>> {
        let missing: Vec<&str> = hashes
            .iter()
            .filter(|hash| !self.commits.entries.contains_key(*hash))
            .map(String::as_str)
            .collect();
        let mut fetched = Vec::new();
        if !missing.is_empty() {
            let raw = git.run_with_input(
                &["log", "--no-walk=unsorted", "--stdin", "-z", COMMIT_FORMAT],
                &(missing.join("\n") + "\n"),
            )?;
            fetched = parse_commits(&raw);
        }
        let by_hash: HashMap<&str, &Arc<GraphCommit>> = fetched
            .iter()
            .map(|commit| (commit.hash.as_str(), commit))
            .collect();
        let commits = hashes
            .iter()
            .map(|hash| {
                by_hash
                    .get(hash.as_str())
                    .map(|commit| Arc::clone(commit))
                    .or_else(|| self.commits.get(hash))
                    .ok_or_else(|| {
                        Error::rejected(format!("Commit {hash} is missing from the history index"))
                    })
            })
            .collect::<Result<Vec<_>>>()?;
        self.commits.insert(&fetched, MAX_CACHED_COMMITS);
        Ok(commits)
    }

    fn read_refs(&mut self, git: &GitRunner) -> Result<RefsState> {
        let raw = git.run(&["for-each-ref", REF_FORMAT])?;
        let mut refs: Vec<GraphRef> = super::lines(&raw).filter_map(parse_ref).collect();
        // An unborn HEAD has no commit.
        let head = git
            .run(&["rev-parse", "--verify", "--quiet", "HEAD"])
            .map(|hash| hash.trim().to_owned())
            .unwrap_or_default();
        if !head.is_empty() {
            refs.push(GraphRef {
                full_name: "HEAD".to_owned(),
                name: "HEAD".to_owned(),
                kind: RefKind::Head,
                commit: head.clone(),
                upstream: None,
            });
        }
        // `--all` also walks the HEAD of every linked worktree.
        let worktrees = git
            .run(&["worktree", "list", "--porcelain"])
            .unwrap_or_default();
        let shallow = self.shallow_key(git);
        let walked = super::lines(&raw)
            .filter(|line| !line.starts_with("refs/notes/") && !line.starts_with("refs/stash\t"));
        let replaced = super::lines(&raw).filter(|line| line.starts_with("refs/replace/"));
        let mut id = digest(walked.chain([head.as_str(), &worktrees, &shallow]));
        id.truncate(32);
        Ok(RefsState {
            id,
            graft_key: digest(replaced.chain([shallow.as_str()])),
            refs,
        })
    }

    fn shallow_key(&mut self, git: &GitRunner) -> String {
        if self.shallow_file.is_none() {
            self.shallow_file = git
                .run(&["rev-parse", "--git-path", "shallow"])
                .ok()
                .map(|path| git.root().join(path.trim()));
        }
        self.shallow_file
            .as_ref()
            .and_then(|path| path.metadata().ok())
            .map_or_else(String::new, |file| {
                format!("{}:{:?}", file.len(), file.modified().ok())
            })
    }
}

impl Repository {
    /// A page of the history of every branch, remote branch and tag. `token` is
    /// the snapshot of an earlier page; an outdated one is simply not matched.
    pub fn graph_page(
        &self,
        offset: usize,
        limit: usize,
        token: Option<&str>,
    ) -> Result<GraphPage> {
        self.exclusive(|| {
            let mut graph = self.graph.lock().unwrap_or_else(PoisonError::into_inner);
            graph
                .page(&self.git, offset, limit.clamp(1, MAX_PAGE), token)
                .context("Failed to get graph page")
        })
    }
}

pub(super) fn parse_commits(raw: &str) -> Vec<Arc<GraphCommit>> {
    super::nul_separated(raw)
        .filter_map(|record| {
            let mut fields = record.trim_matches(['\r', '\n']).splitn(6, '\x1f');
            Some(Arc::new(GraphCommit {
                hash: fields.next().filter(|hash| !hash.is_empty())?.to_owned(),
                parents: fields
                    .next()?
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect(),
                author_name: fields.next()?.to_owned(),
                author_email: fields.next()?.to_owned(),
                date: fields.next()?.parse().unwrap_or(0),
                subject: fields.next()?.to_owned(),
            }))
        })
        .collect()
}

fn parse_ref(line: &str) -> Option<GraphRef> {
    let mut fields = line.split('\t');
    let full_name = fields.next()?;
    let kind = if full_name.starts_with("refs/heads/") {
        RefKind::Branch
    } else if full_name.starts_with("refs/remotes/") && !full_name.ends_with("/HEAD") {
        RefKind::Remote
    } else if full_name.starts_with("refs/tags/") {
        RefKind::Tag
    } else {
        return None;
    };
    Some(GraphRef {
        full_name: full_name.to_owned(),
        name: fields.next()?.to_owned(),
        kind,
        commit: fields.next()?.to_owned(),
        upstream: fields
            .next()
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
    })
}

fn digest<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part);
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(id: u32) -> Arc<GraphCommit> {
        Arc::new(GraphCommit {
            hash: format!("{id:040x}"),
            parents: Vec::new(),
            author_name: String::new(),
            author_email: String::new(),
            date: 0,
            subject: String::new(),
        })
    }

    #[test]
    fn the_order_is_sliced_by_page() {
        let order = CommitOrder::parse("aaaa\nbbbb\ncccc\n".to_owned()).unwrap();
        assert_eq!(order.slice(1, 5), ["bbbb", "cccc"]);
        assert_eq!(order.slice(0, 1), ["aaaa"]);
        assert!(order.slice(9, 2).is_empty());
        assert!(
            CommitOrder::parse(String::new())
                .unwrap()
                .slice(0, 2)
                .is_empty()
        );
        assert!(CommitOrder::parse("aaaa\nbb\n".to_owned()).is_err());
    }

    #[test]
    fn the_cache_drops_the_oldest_commits() {
        let mut cache = CommitCache::default();
        cache.insert(&(0..100).map(commit).collect::<Vec<_>>(), 100);
        cache.insert(&[commit(0)], 100);
        assert_eq!(cache.entries.len(), 100);
        cache.insert(&[commit(100)], 100);
        assert_eq!(cache.entries.len(), 90);
        assert!(
            cache.get(&commit(0).hash).is_some(),
            "used again, so it is recent"
        );
        assert!(cache.get(&commit(1).hash).is_none());
    }

    #[test]
    fn a_subject_may_contain_the_separator() {
        let commits = parse_commits("abc\x1fp1 p2\x1fAda\x1fa@b\x1f12\x1fone\x1ftwo\0");
        assert_eq!(commits[0].subject, "one\x1ftwo");
        assert_eq!(commits[0].parents, ["p1", "p2"]);
        assert_eq!(commits[0].date, 12);
    }
}
