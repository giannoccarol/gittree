use super::network_error::describe_network_error;
use super::remotes::Remote;
use super::repository::Repository;
use crate::error::{Error, Result, ResultExt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BranchKind {
    Local,
    Remote,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    pub full_name: String,
    /// `main` for a local branch, `origin/main` for a remote one.
    pub name: String,
    pub kind: BranchKind,
    pub commit: String,
    pub current: bool,
    pub upstream: Option<String>,
    pub remote: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// The upstream is configured but no longer exists.
    pub upstream_gone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchList {
    /// None when HEAD is detached.
    pub current: Option<String>,
    pub default_branch: Option<String>,
    pub branches: Vec<Branch>,
    pub remotes: Vec<Remote>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastForward {
    pub before: String,
    pub after: String,
}

impl FastForward {
    pub fn updated(&self) -> bool {
        self.before != self.after
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchDeletion {
    pub branch: String,
    pub result: Result<()>,
}

const BRANCH_FORMAT: &str = "--format=%(refname)%09%(refname:lstrip=2)%09%(objectname)%09\
%(upstream:lstrip=2)%09%(upstream:remotename)%09%(upstream:track,nobracket)%09%(HEAD)%09\
%(symref:lstrip=2)";

impl Repository {
    /// One `for-each-ref` walk gives the branches, their tracking counts, the
    /// checked-out branch and the target of `origin/HEAD`.
    pub fn branches(&self) -> Result<BranchList> {
        self.exclusive(|| {
            let raw = self
                .git
                .run_with_env(
                    &["for-each-ref", BRANCH_FORMAT, "refs/heads", "refs/remotes"],
                    // The ahead and behind counts are translated otherwise.
                    &[("LC_ALL", "C")],
                )
                .context("Failed to get branches")?;
            let mut origin_head = None;
            let mut branches = Vec::new();
            for line in super::lines(&raw) {
                let fields: Vec<&str> = line.split('\t').collect();
                let [
                    full_name,
                    name,
                    commit,
                    upstream,
                    remote,
                    track,
                    head,
                    symref,
                ] = fields[..]
                else {
                    continue;
                };
                if full_name == "refs/remotes/origin/HEAD" {
                    origin_head = symref.strip_prefix("origin/").map(str::to_owned);
                }
                let kind = match full_name.strip_prefix("refs/remotes/") {
                    Some(short) if short.ends_with("/HEAD") => continue,
                    Some(_) => BranchKind::Remote,
                    None => BranchKind::Local,
                };
                let text = |value: &str| Some(value.to_owned()).filter(|value| !value.is_empty());
                branches.push(Branch {
                    remote: match kind {
                        BranchKind::Remote => name.split('/').next().map(str::to_owned),
                        BranchKind::Local => text(remote),
                    },
                    full_name: full_name.to_owned(),
                    name: name.to_owned(),
                    kind,
                    commit: commit.to_owned(),
                    current: head == "*",
                    upstream: text(upstream),
                    ahead: tracking_count(track, "ahead "),
                    behind: tracking_count(track, "behind "),
                    upstream_gone: track == "gone",
                });
            }
            let current = branches
                .iter()
                .find(|branch| branch.current)
                .map(|branch| branch.name.clone())
                .or_else(|| self.current_branch());
            let has_local = |name: &str| {
                branches
                    .iter()
                    .any(|branch| branch.kind == BranchKind::Local && branch.name == name)
            };
            let default_branch = origin_head
                .or_else(|| self.dangling_origin_head())
                .or_else(|| {
                    ["main", "master"]
                        .into_iter()
                        .find(|name| has_local(name))
                        .map(str::to_owned)
                })
                .or_else(|| current.clone());
            Ok(BranchList {
                current,
                default_branch,
                branches,
                remotes: self.remotes()?,
            })
        })
    }

    /// `for-each-ref` skips an `origin/HEAD` whose branch was not fetched.
    fn dangling_origin_head(&self) -> Option<String> {
        let target = self
            .git
            .run(&[
                "symbolic-ref",
                "--quiet",
                "--short",
                "refs/remotes/origin/HEAD",
            ])
            .ok()?;
        target.trim().strip_prefix("origin/").map(str::to_owned)
    }

    pub fn checkout_branch(&self, branch: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_local_branch(branch)?;
            self.git
                .run(&["checkout", branch, "--"])
                .map(drop)
                .context("Failed to checkout branch")
        })
    }

    /// Checks out the local branch that follows `remote_ref`, creating it when
    /// it does not exist. Returns its name.
    pub fn checkout_tracking_branch(&self, remote_ref: &str) -> Result<String> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            let local = match remote_ref.split_once('/') {
                Some((remote, name))
                    if !remote.is_empty() && !name.is_empty() && !name.starts_with('-') =>
                {
                    name
                }
                _ => {
                    return Err(Error::rejected(format!(
                        "Invalid remote branch: {remote_ref}"
                    )));
                }
            };
            self.assert_remote_branch(remote_ref)?;
            let checkout = || -> Result<()> {
                if self.ref_exists(&format!("refs/heads/{local}"))? {
                    self.git.run(&["checkout", local, "--"])?;
                    self.git
                        .run(&["branch", "--set-upstream-to", remote_ref, local])?;
                } else {
                    self.git
                        .run(&["checkout", "-b", local, "--track", remote_ref])?;
                }
                Ok(())
            };
            checkout().context("Failed to checkout remote branch")?;
            Ok(local.to_owned())
        })
    }

    pub fn create_branch(&self, name: &str, start_point: Option<&str>) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_branch_name(name)?;
            let mut args = vec!["checkout", "-b", name];
            if let Some(start) = start_point {
                self.assert_commit(start)?;
                args.push(start);
            }
            self.git
                .run(&args)
                .map(drop)
                .context("Failed to create branch")
        })
    }

    pub fn rename_branch(&self, branch: &str, new_name: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_local_branch(branch)?;
            self.assert_branch_name(new_name)?;
            self.git
                .run(&["branch", "-m", branch, new_name])
                .map(drop)
                .context("Failed to rename branch")
        })
    }

    pub fn track_branch(&self, branch: &str, remote_ref: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_local_branch(branch)?;
            self.assert_remote_branch(remote_ref)?;
            self.git
                .run(&["branch", "--set-upstream-to", remote_ref, branch])
                .map(drop)
                .context("Failed to track remote branch")
        })
    }

    pub fn delete_branch(&self, branch: &str, force: bool) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_local_branch(branch)?;
            if self.current_branch().as_deref() == Some(branch) {
                return Err(Error::rejected("The current branch cannot be deleted"));
            }
            self.git
                .run(&["branch", if force { "-D" } else { "-d" }, branch])
                .map(drop)
                .context("Failed to delete branch")
        })
    }

    /// Deletes what it can and reports the outcome of every branch.
    pub fn delete_branches(&self, branches: &[String], force: bool) -> Result<Vec<BranchDeletion>> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            Ok(branches
                .iter()
                .map(|branch| BranchDeletion {
                    branch: branch.clone(),
                    result: self.delete_branch(branch, force),
                })
                .collect())
        })
    }

    pub fn fetch_branch(&self, remote: &str, branch: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_remote(remote)?;
            self.assert_branch_name(branch)?;
            self.git
                .run(&["fetch", remote, branch])
                .map(drop)
                .map_err(|error| describe_network_error("Failed to fetch branch", error))
        })
    }

    pub fn delete_remote_branch(&self, remote: &str, branch: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_remote(remote)?;
            self.assert_branch_name(branch)?;
            self.git
                .run(&["push", remote, "--delete", &format!("refs/heads/{branch}")])
                .map(drop)
                .map_err(|error| describe_network_error("Failed to delete remote branch", error))
        })
    }

    /// Moves a branch that is not checked out to the tip of a remote branch,
    /// by fast-forward only, so no local commit can be lost.
    pub fn fast_forward_branch(
        &self,
        remote: &str,
        remote_branch: &str,
        branch: &str,
    ) -> Result<FastForward> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_remote(remote)?;
            self.assert_branch_name(remote_branch)?;
            self.assert_local_branch(branch)?;
            let local_ref = format!("refs/heads/{branch}");
            let worktree =
                self.git.run(&["for-each-ref", "--format=%(worktreepath)", &local_ref])?;
            let worktree = worktree.trim();
            if !worktree.is_empty() {
                return Err(Error::rejected(if self.current_branch().as_deref() == Some(branch) {
                    format!("{branch} is the current branch: pull it instead of fast-forwarding")
                } else {
                    format!("{branch} is checked out in another worktree ({worktree}): pull it there")
                }));
            }
            let before = self.resolve(&local_ref)?;
            self.git
                .run(&["fetch", remote, &format!("refs/heads/{remote_branch}")])
                .map_err(|error| describe_network_error("Failed to fast-forward branch", error))?;
            let after = self.resolve("FETCH_HEAD^{commit}")?;
            if after == before {
                return Ok(FastForward { before, after });
            }
            if !self.is_ancestor(&before, &after)? {
                return Err(Error::rejected(format!(
                    "Cannot fast-forward {branch}: it has commits that are not on \
                     {remote}/{remote_branch}. Check it out and pull to merge them."
                )));
            }
            // Compare and swap: refuses if the branch moved since it was read.
            let reason = format!("fast-forward: {remote}/{remote_branch}");
            self.git.run(&["update-ref", "-m", &reason, &local_ref, &after, &before])?;
            Ok(FastForward { before, after })
        })
    }

    pub fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool> {
        self.exclusive(|| {
            self.git
                .test(&["merge-base", "--is-ancestor", ancestor, descendant])
        })
    }

    fn resolve(&self, revision: &str) -> Result<String> {
        Ok(self
            .git
            .run(&["rev-parse", "--verify", revision])?
            .trim()
            .to_owned())
    }
}

fn tracking_count(track: &str, label: &str) -> u32 {
    track
        .split(", ")
        .find_map(|part| part.strip_prefix(label))
        .and_then(|count| count.parse().ok())
        .unwrap_or(0)
}
