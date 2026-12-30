//! Git access: process execution, serialization, output parsing and the
//! operations on one repository.

pub mod blame;
pub mod conflict;
pub mod exec;
pub mod network_error;
pub mod patch;
pub mod queue;
pub mod status;
pub mod version;

mod branches;
mod changes;
mod clone;
mod commit;
mod graph;
mod history;
mod operations;
mod pull_request;
mod remotes;
mod repository;
mod stash;
mod submodules;
mod tags;
mod watch;
mod worktrees;

pub use blame::BlameRow;
pub use branches::{Branch, BranchDeletion, BranchKind, BranchList, FastForward};
pub use changes::{ChangedFile, RepositoryState, Side, WorkingFileDiff, WorkingTree};
pub use clone::{clone_repository, validate_clone_url};
pub use commit::{CommitOptions, Identity, IdentityScope, Signing};
pub use graph::{GraphCommit, GraphPage, GraphRef, RefKind};
pub use history::{BranchComparison, CommitComparison, CommitDetail, FileChange, ReflogEntry};
pub use operations::{
    ActionBlocker, CommitAction, CommitActionPreview, CommitSummary, ConflictFile, MergePreview,
    MergeStrategy, OperationKind, OperationState, Resolution,
};
pub use pull_request::{PullRequestCheckout, PullRequestSource};
pub use remotes::Remote;
pub use repository::{Position, Repository, is_repository_root};
pub use stash::StashEntry;
pub use submodules::{Submodule, SubmoduleState};
pub use tags::Tag;
pub use watch::WorkingTreeWatch;
pub use worktrees::{Worktree, WorktreeRequest, WorktreeStatus};

/// Options that make a diff independent of the user's configuration.
const DIFF_FORMAT: [&str; 4] = [
    "--no-ext-diff",
    "--no-color",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// Non-empty lines of a command output, without their endings.
fn lines(raw: &str) -> impl Iterator<Item = &str> {
    raw.lines().filter(|line| !line.is_empty())
}

fn nul_separated(raw: &str) -> impl Iterator<Item = &str> {
    raw.split('\0').filter(|part| !part.is_empty())
}
