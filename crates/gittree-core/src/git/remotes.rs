use super::network_error::describe_network_error;
use super::repository::Repository;
use crate::error::{Error, Result, ResultExt};
use crate::remote_url::{RemoteInfo, parse_remote_url};
use crate::validate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub fetch_url: String,
    pub push_url: String,
    /// Provider and web address, when the URL names a hosted repository.
    pub hosted: Option<RemoteInfo>,
}

impl Repository {
    pub fn remotes(&self) -> Result<Vec<Remote>> {
        self.exclusive(|| {
            let raw = self
                .git
                .run(&["remote", "-v"])
                .context("Failed to get remotes")?;
            let mut remotes: Vec<Remote> = Vec::new();
            for line in super::lines(&raw) {
                let Some((name, rest)) = line.split_once('\t') else {
                    continue;
                };
                let position = remotes.iter().position(|remote| remote.name == name);
                let index = position.unwrap_or_else(|| {
                    remotes.push(Remote {
                        name: name.to_owned(),
                        fetch_url: String::new(),
                        push_url: String::new(),
                        hosted: None,
                    });
                    remotes.len() - 1
                });
                // A partial clone adds its filter after the direction.
                if let Some((url, _)) = rest.rsplit_once(" (fetch)") {
                    remotes[index].fetch_url = url.to_owned();
                } else if let Some((url, _)) = rest.rsplit_once(" (push)") {
                    remotes[index].push_url = url.to_owned();
                }
            }
            for remote in &mut remotes {
                remote.hosted = parse_remote_url(&remote.fetch_url)
                    .or_else(|| parse_remote_url(&remote.push_url));
            }
            Ok(remotes)
        })
    }

    pub fn add_remote(&self, name: &str, url: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_remote_name(name)?;
            let url = validate::remote_url(url)?;
            self.git
                .run(&["remote", "add", name, url])
                .map(drop)
                .context("Failed to add remote")
        })
    }

    pub fn rename_remote(&self, name: &str, new_name: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_remote(name)?;
            self.assert_remote_name(new_name)?;
            self.git
                .run(&["remote", "rename", name, new_name])
                .map(drop)
                .context("Failed to rename remote")
        })
    }

    pub fn set_remote_url(&self, name: &str, url: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_remote(name)?;
            let url = validate::remote_url(url)?;
            self.git
                .run(&["remote", "set-url", name, url])
                .map(drop)
                .context("Failed to update remote URL")
        })
    }

    pub fn remove_remote(&self, name: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_remote(name)?;
            self.git
                .run(&["remote", "remove", name])
                .map(drop)
                .context("Failed to remove remote")
        })
    }

    pub fn fetch(&self, remote: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_remote(remote)?;
            self.git
                .run(&["fetch", remote, "--tags", "--prune"])
                .map(drop)
                .map_err(|error| describe_network_error("Failed to fetch", error))
        })
    }

    pub fn push(&self, remote: &str, branch: Option<&str>, set_upstream: bool) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_remote(remote)?;
            let mut args = vec!["push"];
            if set_upstream {
                args.push("--set-upstream");
            }
            args.push(remote);
            if let Some(branch) = branch {
                self.assert_local_branch(branch)?;
                args.push(branch);
            }
            self.git
                .run(&args)
                .map(drop)
                .map_err(|error| describe_network_error("Failed to push", error))
        })
    }

    /// Without a branch, pulls the one the current branch tracks.
    pub fn pull(&self, remote: &str, branch: Option<&str>) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_remote(remote)?;
            let mut args = vec!["pull"];
            if !self.pull_strategy_is_configured()? {
                // GitTree cannot drive an editor: keep the default message.
                args.extend(["--no-rebase", "--no-edit"]);
            }
            if let Some(branch) = branch {
                self.assert_branch_name(branch)?;
                args.extend([remote, branch]);
            }
            self.git
                .run(&args)
                .map(drop)
                .map_err(|error| describe_network_error("Failed to pull", error))
        })
    }

    /// Git refuses to pull diverged branches until the user chooses merge or
    /// rebase. Without a choice GitTree keeps the historical merge default.
    fn pull_strategy_is_configured(&self) -> Result<bool> {
        let pattern = r"^(pull\.(rebase|ff)|branch\..*\.rebase)$";
        let output = self
            .git
            .output(&["config", "--name-only", "--get-regexp", pattern], &[])?;
        let keys = String::from_utf8_lossy(&output.stdout).into_owned();
        if keys
            .lines()
            .any(|key| key == "pull.rebase" || key == "pull.ff")
        {
            return Ok(true);
        }
        if keys.trim().is_empty() {
            return Ok(false);
        }
        let own = self
            .current_branch()
            .map(|branch| format!("branch.{branch}.rebase"));
        Ok(keys.lines().any(|key| Some(key) == own.as_deref()))
    }

    fn assert_remote_name(&self, name: &str) -> Result<()> {
        validate::remote_name(name)?;
        if self
            .git
            .test(&["check-ref-format", &format!("refs/remotes/{name}")])?
        {
            return Ok(());
        }
        Err(Error::rejected(format!("Invalid remote name: {name}")))
    }
}
