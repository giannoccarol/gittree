//! Merge, rebase and cherry-pick: checks, execution, conflicts and recovery.

use std::collections::{BTreeSet, HashMap};
use std::fmt;

use super::conflict::{
    ConflictBlock, MAX_CONFLICT_RESULT_BYTES, conflict_snapshot, has_unresolved_markers,
    parse_conflict_blocks,
};
use super::repository::Repository;
use super::status::Status;
use crate::error::{Error, Result, ResultExt};
use crate::validate::{self, Symlinks};

/// GitTree cannot drive an editor: Git keeps the message it prepared.
const NO_EDITOR: [(&str, &str); 2] = [("GIT_EDITOR", "true"), ("GIT_SEQUENCE_EDITOR", "true")];
const MAX_SELECTED_COMMITS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationKind {
    Merge,
    Rebase,
    CherryPick,
}

impl fmt::Display for OperationKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.command())
    }
}

impl OperationKind {
    fn command(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
        }
    }
}

/// An operation that stopped and waits for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationState {
    pub kind: OperationKind,
    pub conflicts: Vec<String>,
}

impl OperationState {
    pub fn can_continue(&self) -> bool {
        self.conflicts.is_empty()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MergeStrategy {
    #[default]
    FastForward,
    NoFastForward,
    Squash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergePreview {
    /// None when the branches share no history.
    pub can_fast_forward: Option<bool>,
    pub conflicts: Vec<String>,
    pub changed_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSummary {
    pub hash: String,
    pub parents: Vec<String>,
    pub timestamp: i64,
    pub subject: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitAction {
    Rebase,
    CherryPick,
}

/// Why a rebase or a cherry-pick cannot start now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionBlocker {
    PendingOperation(OperationKind),
    DirtyWorkingTree,
    NeedsOneTarget,
    DetachedHead,
    AlreadyAtTarget,
    TargetIsAncestor,
    MergeCommit,
}

impl fmt::Display for ActionBlocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PendingOperation(kind) => {
                return write!(f, "Finish or abort the pending {kind} first");
            }
            Self::DirtyWorkingTree => "The working tree must be clean",
            Self::NeedsOneTarget => "Rebase requires one target commit",
            Self::DetachedHead => "Rebase is unavailable in detached HEAD",
            Self::AlreadyAtTarget => "HEAD is already at this commit",
            Self::TargetIsAncestor => "The selected target is already an ancestor of HEAD",
            Self::MergeCommit => {
                "Merge commits require a mainline and cannot be cherry-picked here"
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitActionPreview {
    /// The commits that will be replayed, oldest first.
    pub commits: Vec<CommitSummary>,
    pub files: Vec<String>,
    pub local_changes: Vec<String>,
    pub blocker: Option<ActionBlocker>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictFile {
    /// Names the versions shown; a resolution has to send it back.
    pub snapshot: String,
    pub path: String,
    /// The texts and blocks below are empty for a binary file.
    pub binary: bool,
    pub crlf: bool,
    /// None when the file does not exist on that side.
    pub base: Option<String>,
    pub current: Option<String>,
    pub incoming: Option<String>,
    pub result: String,
    pub blocks: Vec<ConflictBlock>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution<'a> {
    Current,
    Incoming,
    Manual(&'a str),
}

impl Repository {
    pub fn operation_state(&self) -> Result<Option<OperationState>> {
        self.exclusive(|| {
            let paths = self.git_paths(&[
                "MERGE_HEAD",
                "rebase-merge",
                "rebase-apply",
                "CHERRY_PICK_HEAD",
                "sequencer",
            ])?;
            let exists: Vec<bool> = paths.iter().map(|path| path.exists()).collect();
            let kind = match exists[..] {
                [true, ..] => OperationKind::Merge,
                [_, true, ..] | [_, _, true, ..] => OperationKind::Rebase,
                [_, _, _, true, _] | [.., true] => OperationKind::CherryPick,
                _ => return Ok(None),
            };
            let raw = self
                .git
                .run(&["diff", "--name-only", "--diff-filter=U", "-z"])?;
            let conflicts = super::nul_separated(&raw).map(str::to_owned).collect();
            Ok(Some(OperationState { kind, conflicts }))
        })
    }

    pub(super) fn assert_no_pending_operation(&self) -> Result<()> {
        match self.operation_state()? {
            None => Ok(()),
            Some(state) => Err(Error::rejected(format!(
                "Finish or abort the pending {} before changing branches",
                state.kind
            ))),
        }
    }

    pub fn merge(&self, branch: &str, strategy: MergeStrategy) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_commit(branch)?;
            let blocking = self.files_blocking_merge(branch, strategy)?;
            if !blocking.is_empty() {
                return Err(Error::rejected(format!(
                    "The merge would overwrite local changes in: {}",
                    blocking.join(", ")
                )));
            }
            let strategy = match strategy {
                MergeStrategy::FastForward => "--ff",
                MergeStrategy::NoFastForward => "--no-ff",
                MergeStrategy::Squash => "--squash",
            };
            self.git
                .run_with_env(&["merge", "--no-edit", strategy, branch], &NO_EDITOR)
                .map(drop)
                .context("Failed to merge")
        })
    }

    /// Local changes that stop the merge.
    fn files_blocking_merge(&self, branch: &str, strategy: MergeStrategy) -> Result<Vec<String>> {
        let status = self.status()?;
        if status.is_clean() {
            return Ok(Vec::new());
        }
        let range = format!("HEAD...{branch}");
        let raw = self
            .git
            .run(&["diff", "--name-only", "--no-renames", "-z", &range, "--"])?;
        let incoming: Vec<_> = super::nul_separated(&raw).map(str::to_owned).collect();
        let merge_commit =
            strategy == MergeStrategy::NoFastForward || !self.is_ancestor("HEAD", branch)?;
        Ok(status.blocking_merge(&incoming, merge_commit))
    }

    /// Tries the merge without touching the working tree.
    pub fn preview_merge(&self, branch: &str) -> Result<MergePreview> {
        self.exclusive(|| {
            self.assert_commit(branch)?;
            let output = self.git.output(
                &[
                    "merge-tree",
                    "--write-tree",
                    "--name-only",
                    "--no-messages",
                    "-z",
                    "HEAD",
                    branch,
                ],
                &[],
            )?;
            let unrelated = MergePreview {
                can_fast_forward: None,
                conflicts: Vec::new(),
                changed_files: Vec::new(),
            };
            if !matches!(output.code, Some(0 | 1)) {
                return Ok(unrelated);
            }
            let raw = String::from_utf8_lossy(&output.stdout);
            // The first field is the tree the merge would produce.
            let conflicts: BTreeSet<&str> = super::nul_separated(&raw).skip(1).collect();
            let base = self.git.run(&["merge-base", "HEAD", branch])?;
            let range = format!("{}..{branch}", base.trim());
            let changed = self.git.run(&["diff", "--name-only", "-z", &range, "--"])?;
            Ok(MergePreview {
                can_fast_forward: Some(base.trim() == self.head()?),
                conflicts: conflicts.into_iter().map(str::to_owned).collect(),
                changed_files: super::nul_separated(&changed).map(str::to_owned).collect(),
            })
        })
    }

    pub fn rebase_onto_branch(&self, branch: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_commit(branch)?;
            if !self.status()?.is_clean() {
                return Err(Error::rejected("Rebase requires a clean working tree"));
            }
            self.git
                .run_with_env(&["rebase", branch], &NO_EDITOR)
                .map(drop)
                .context(format!("Failed to rebase onto {branch}"))
        })
    }

    pub fn preview_commit_action(
        &self,
        action: CommitAction,
        hashes: &[String],
    ) -> Result<CommitActionPreview> {
        self.exclusive(|| {
            if hashes.is_empty() || hashes.len() > MAX_SELECTED_COMMITS {
                return Err(Error::rejected("Select between 1 and 500 commits"));
            }
            hashes
                .iter()
                .try_for_each(|hash| validate::commit_hash(hash))?;
            let commits = self.commit_summaries(hashes)?;
            let status = self.status()?;
            let mut preview = CommitActionPreview {
                commits,
                files: Vec::new(),
                local_changes: status.files.iter().map(|file| file.path.clone()).collect(),
                blocker: None,
            };
            preview.blocker = if let Some(state) = self.operation_state()? {
                Some(ActionBlocker::PendingOperation(state.kind))
            } else if !status.is_clean() {
                Some(ActionBlocker::DirtyWorkingTree)
            } else {
                match action {
                    CommitAction::Rebase => self.prepare_rebase(&mut preview, &status)?,
                    CommitAction::CherryPick => self.prepare_cherry_pick(&mut preview)?,
                }
            };
            Ok(preview)
        })
    }

    fn prepare_rebase(
        &self,
        preview: &mut CommitActionPreview,
        status: &Status,
    ) -> Result<Option<ActionBlocker>> {
        let [target] = &preview.commits[..] else {
            return Ok(Some(ActionBlocker::NeedsOneTarget));
        };
        let target = target.hash.clone();
        if status.detached {
            return Ok(Some(ActionBlocker::DetachedHead));
        }
        let head = self.head()?;
        if target == head {
            return Ok(Some(ActionBlocker::AlreadyAtTarget));
        }
        if self.is_ancestor(&target, &head)? {
            return Ok(Some(ActionBlocker::TargetIsAncestor));
        }
        let raw = self
            .git
            .run(&["rev-list", "--reverse", &format!("{target}..HEAD"), "--"])?;
        let replayed: Vec<String> = super::lines(&raw).map(str::to_owned).collect();
        preview.commits = self.commit_summaries(&replayed)?;
        let range = format!("{target}...HEAD");
        let files = self.git.run(&["diff", "--name-only", "-z", &range, "--"])?;
        preview.files = super::nul_separated(&files).map(str::to_owned).collect();
        Ok(None)
    }

    fn prepare_cherry_pick(
        &self,
        preview: &mut CommitActionPreview,
    ) -> Result<Option<ActionBlocker>> {
        sort_parents_first(&mut preview.commits);
        if preview
            .commits
            .iter()
            .any(|commit| commit.parents.len() > 1)
        {
            return Ok(Some(ActionBlocker::MergeCommit));
        }
        let hashes: String = preview
            .commits
            .iter()
            .flat_map(|commit| [commit.hash.as_str(), "\n"])
            .collect();
        let raw = self.git.run_with_input(
            &[
                "log",
                "--no-walk=unsorted",
                "--stdin",
                "--format=",
                "--name-only",
                "-z",
            ],
            &hashes,
        )?;
        let files: BTreeSet<&str> = raw
            .split(['\0', '\n'])
            .filter(|path| !path.is_empty())
            .collect();
        preview.files = files.into_iter().map(str::to_owned).collect();
        Ok(None)
    }

    /// In the order asked; two spellings of one commit count once.
    fn commit_summaries(&self, hashes: &[String]) -> Result<Vec<CommitSummary>> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        let input: String = hashes
            .iter()
            .map(|hash| format!("{hash}^{{commit}}\n"))
            .collect();
        let raw = self.git.run_with_input(
            &[
                "log",
                "--no-walk=unsorted",
                "--stdin",
                "-z",
                "--format=%H%x1f%P%x1f%ct%x1f%s",
            ],
            &input,
        )?;
        Ok(super::nul_separated(&raw)
            .filter_map(|record| {
                let mut fields = record.splitn(4, '\x1f');
                Some(CommitSummary {
                    hash: fields.next()?.to_owned(),
                    parents: fields
                        .next()?
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect(),
                    timestamp: fields.next()?.parse().unwrap_or(0),
                    subject: fields.next()?.to_owned(),
                })
            })
            .collect())
    }

    /// Returns the new HEAD.
    pub fn rebase_onto_commit(&self, hash: &str) -> Result<String> {
        self.exclusive(|| {
            let preview = self.preview_commit_action(CommitAction::Rebase, &[hash.to_owned()])?;
            if let Some(blocker) = preview.blocker {
                return Err(Error::rejected(blocker.to_string()));
            }
            self.git
                .run_with_env(&["rebase", hash], &NO_EDITOR)
                .context("Failed to rebase onto commit")?;
            self.head()
        })
    }

    /// Applies the commits on HEAD, parents first. Returns the new HEAD.
    pub fn cherry_pick(&self, hashes: &[String]) -> Result<String> {
        self.exclusive(|| {
            let preview = self.preview_commit_action(CommitAction::CherryPick, hashes)?;
            if let Some(blocker) = preview.blocker {
                return Err(Error::rejected(blocker.to_string()));
            }
            let mut args = vec!["cherry-pick"];
            args.extend(preview.commits.iter().map(|commit| commit.hash.as_str()));
            self.git
                .run_with_env(&args, &NO_EDITOR)
                .context("Failed to cherry-pick")?;
            self.head()
        })
    }

    pub fn read_conflict(&self, path: &str) -> Result<ConflictFile> {
        self.exclusive(|| {
            let path = self.conflicted_path(path)?;
            let sides = [1, 2, 3].map(|stage| self.stage_blob(stage, &path));
            let [base, current, incoming] = sides;
            let (base, current, incoming) = (base?, current?, incoming?);
            let result = std::fs::read(self.path().join(&path)).unwrap_or_default();
            let versions = [
                base.as_deref(),
                current.as_deref(),
                incoming.as_deref(),
                Some(&result[..]),
            ];
            // The flag keeps a missing side apart from an empty file.
            let snapshot = conflict_snapshot(versions.iter().flat_map(|version| {
                let flag: &[u8] = if version.is_some() { b"1" } else { b"0" };
                [flag, version.unwrap_or_default()]
            }));
            let binary = versions.iter().flatten().any(|bytes| bytes.contains(&0));
            let decode = |bytes: Option<Vec<u8>>| {
                bytes.map(|bytes| {
                    if binary {
                        String::new()
                    } else {
                        String::from_utf8_lossy(&bytes).into_owned()
                    }
                })
            };
            let result = decode(Some(result)).unwrap_or_default();
            Ok(ConflictFile {
                snapshot,
                path,
                binary,
                crlf: result.contains("\r\n"),
                base: decode(base),
                current: decode(current),
                incoming: decode(incoming),
                blocks: parse_conflict_blocks(&result),
                result,
            })
        })
    }

    /// Writes the chosen version and marks the file as resolved.
    pub fn resolve_conflict(
        &self,
        path: &str,
        snapshot: &str,
        resolution: Resolution<'_>,
    ) -> Result<Option<OperationState>> {
        self.exclusive(|| {
            let conflict = self.read_conflict(path)?;
            if conflict.snapshot != snapshot {
                return Err(Error::rejected(
                    "The conflicted file changed externally. Reload it before resolving.",
                ));
            }
            let path = conflict.path.as_str();
            let (side, exists) = match resolution {
                Resolution::Manual(content) => {
                    if conflict.binary {
                        return Err(Error::rejected("Binary conflicts cannot be edited as text"));
                    }
                    if content.len() > MAX_CONFLICT_RESULT_BYTES {
                        return Err(Error::rejected("Conflict result is too large"));
                    }
                    if has_unresolved_markers(content) {
                        return Err(Error::rejected(
                            "The result still contains unresolved conflict markers",
                        ));
                    }
                    std::fs::write(self.path().join(path), content)?;
                    (None, true)
                }
                Resolution::Current => (Some("--ours"), conflict.current.is_some()),
                Resolution::Incoming => (Some("--theirs"), conflict.incoming.is_some()),
            };
            if !exists {
                // The chosen side deleted the file.
                self.git
                    .run(&["--literal-pathspecs", "rm", "--quiet", "--", path])?;
                return self.operation_state();
            }
            if let Some(side) = side {
                self.git
                    .run(&["--literal-pathspecs", "checkout", side, "--", path])?;
            }
            self.git.run(&["--literal-pathspecs", "add", "--", path])?;
            self.operation_state()
        })
    }

    pub fn continue_operation(&self) -> Result<Option<OperationState>> {
        self.exclusive(|| {
            let state = self.pending_operation()?;
            if !state.can_continue() {
                return Err(Error::rejected("Resolve all conflicts before continuing"));
            }
            self.finish(state.kind, "--continue", "continue")
        })
    }

    pub fn abort_operation(&self) -> Result<Option<OperationState>> {
        self.exclusive(|| {
            let state = self.pending_operation()?;
            self.finish(state.kind, "--abort", "abort")
        })
    }

    pub fn skip_operation(&self) -> Result<Option<OperationState>> {
        self.exclusive(|| {
            let state = self.pending_operation()?;
            if state.kind == OperationKind::Merge {
                return Err(Error::rejected(
                    "Only rebase and cherry-pick operations can skip a commit",
                ));
            }
            self.finish(state.kind, "--skip", "skip")
        })
    }

    fn pending_operation(&self) -> Result<OperationState> {
        self.operation_state()?
            .ok_or_else(|| Error::rejected("No Git operation is in progress"))
    }

    fn finish(
        &self,
        kind: OperationKind,
        flag: &str,
        verb: &str,
    ) -> Result<Option<OperationState>> {
        self.git
            .run_with_env(&[kind.command(), flag], &NO_EDITOR)
            .context(format!("Failed to {verb} {kind}"))?;
        self.operation_state()
    }

    fn conflicted_path(&self, path: &str) -> Result<String> {
        let path = self.relative_path(path, Symlinks::Reject)?;
        match self.operation_state()? {
            Some(state) if state.conflicts.contains(&path) => Ok(path),
            _ => Err(Error::rejected(format!("File is not conflicted: {path}"))),
        }
    }

    /// One side of a conflict from the index, None when that side has no file.
    fn stage_blob(&self, stage: u8, path: &str) -> Result<Option<Vec<u8>>> {
        let output = self
            .git
            .output(&["cat-file", "blob", &format!(":{stage}:{path}")], &[])?;
        Ok((output.code == Some(0)).then_some(output.stdout))
    }
}

/// Topological order; commits without a relation follow their dates.
fn sort_parents_first(commits: &mut Vec<CommitSummary>) {
    let index: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(at, commit)| (commit.hash.as_str(), at))
        .collect();
    let mut missing = vec![0usize; commits.len()];
    let mut children = vec![Vec::new(); commits.len()];
    for (at, commit) in commits.iter().enumerate() {
        for parent in commit
            .parents
            .iter()
            .filter_map(|parent| index.get(parent.as_str()))
        {
            missing[at] += 1;
            children[*parent].push(at);
        }
    }
    let mut ready: BTreeSet<(i64, usize)> = (0..commits.len())
        .filter(|at| missing[*at] == 0)
        .map(|at| (commits[at].timestamp, at))
        .collect();
    let mut order = Vec::with_capacity(commits.len());
    while let Some((_, at)) = ready.pop_first() {
        order.push(at);
        for child in &children[at] {
            missing[*child] -= 1;
            if missing[*child] == 0 {
                ready.insert((commits[*child].timestamp, *child));
            }
        }
    }
    *commits = order.into_iter().map(|at| commits[at].clone()).collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(hash: &str, parents: &[&str], timestamp: i64) -> CommitSummary {
        CommitSummary {
            hash: hash.to_owned(),
            parents: parents.iter().map(|parent| (*parent).to_owned()).collect(),
            timestamp,
            subject: String::new(),
        }
    }

    #[test]
    fn parents_come_first_even_with_skewed_clocks() {
        let mut commits = vec![
            commit("c", &["b"], 1),
            commit("x", &["outside"], 2),
            commit("a", &[], 9),
            commit("b", &["a"], 5),
        ];
        sort_parents_first(&mut commits);
        let order: Vec<&str> = commits.iter().map(|commit| commit.hash.as_str()).collect();
        assert_eq!(order, ["x", "a", "b", "c"]);
    }
}
