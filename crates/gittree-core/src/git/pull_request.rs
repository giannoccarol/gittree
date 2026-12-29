use super::network_error::describe_network_error;
use super::repository::Repository;
use crate::error::{Error, Result};
use crate::remote_url::Provider;
use crate::validate;

#[derive(Debug, Clone)]
pub struct PullRequestSource<'a> {
    pub provider: Provider,
    pub remote: &'a str,
    pub number: u64,
    pub source_branch: &'a str,
    /// Name for the local branch; the source branch when None.
    pub local_branch: Option<&'a str>,
    /// Head the provider reported. A different fetched head is refused.
    pub head: Option<&'a str>,
}

/// What a checkout would do, decided before anything changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestCheckout {
    pub local_branch: String,
    /// The source branch is on the remote, so the local one can follow it.
    pub tracks_remote: bool,
    pub local_exists: bool,
    pub clean: bool,
}

impl PullRequestCheckout {
    pub fn allowed(&self) -> bool {
        self.clean && (!self.local_exists || self.tracks_remote)
    }
}

impl Repository {
    pub fn preview_pull_request_checkout(
        &self,
        source: &PullRequestSource<'_>,
    ) -> Result<PullRequestCheckout> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            provider_ref(source)?;
            self.assert_remote(source.remote)?;
            self.assert_branch_name(source.source_branch)?;
            let local_branch = source.local_branch.unwrap_or(source.source_branch);
            self.assert_branch_name(local_branch)?;
            if let Some(head) = source.head {
                validate::commit_hash(head)
                    .map_err(|_| Error::rejected("Invalid pull request head SHA"))?;
            }
            let remote_ref = format!("refs/remotes/{}/{}", source.remote, source.source_branch);
            Ok(PullRequestCheckout {
                tracks_remote: self.ref_exists(&remote_ref)?,
                local_exists: self.ref_exists(&format!("refs/heads/{local_branch}"))?,
                clean: self.status()?.is_clean(),
                local_branch: local_branch.to_owned(),
            })
        })
    }

    /// Returns the branch that is checked out at the end.
    pub fn checkout_pull_request(&self, source: &PullRequestSource<'_>) -> Result<String> {
        self.exclusive(|| {
            let plan = self.preview_pull_request_checkout(source)?;
            if !plan.clean {
                return Err(Error::rejected("Checkout requires a clean working tree"));
            }
            if !plan.allowed() {
                return Err(Error::rejected(format!(
                    "Local branch already exists: {}",
                    plan.local_branch
                )));
            }
            if plan.tracks_remote {
                return self.checkout_tracking_branch(&format!(
                    "{}/{}",
                    source.remote, source.source_branch
                ));
            }
            self.git
                .run(&["fetch", source.remote, &provider_ref(source)?])
                .map_err(|error| describe_network_error("Failed to fetch pull request", error))?;
            let fetched = self.git.run(&["rev-parse", "--verify", "FETCH_HEAD"])?;
            let fetched = fetched.trim();
            if source
                .head
                .is_some_and(|head| !fetched.starts_with(&head.to_lowercase()))
            {
                return Err(Error::rejected(
                    "Fetched pull request head does not match the provider",
                ));
            }
            self.git
                .run(&["checkout", "-b", &plan.local_branch, fetched])?;
            Ok(plan.local_branch)
        })
    }
}

fn provider_ref(source: &PullRequestSource<'_>) -> Result<String> {
    if source.number == 0 {
        return Err(Error::rejected("Invalid pull request ID"));
    }
    match source.provider {
        Provider::GitHub => Ok(format!("refs/pull/{}/head", source.number)),
        Provider::GitLab => Ok(format!("refs/merge-requests/{}/head", source.number)),
        Provider::Azure | Provider::Bitbucket => {
            Err(Error::rejected("Unsupported pull request provider"))
        }
    }
}
