//! Accounts of the hosting providers and their pull requests. Only GitHub.com,
//! GitLab.com and Azure DevOps are supported.

mod adapter;
mod api;
mod azure;
mod compose;
mod github;
mod gitlab;
mod model;

pub use compose::{compose_pull_request, split_names, split_work_items};
pub use model::*;

use gittree_core::remote_url::Provider;
use gittree_core::validate::safe_ref;
use gittree_core::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use ureq::http::Method;
use url::Url;

use crate::http::{HttpClient, Request};
use crate::vault::Vault;
use adapter::{Progress, adapter};
use api::{Api, authorization, first, owned, read_json, text};

const MAX_NAMES: usize = 20;

/// Public identifiers of the GitTree applications. Without one, signing in
/// needs an access token.
#[derive(Debug, Clone, Default)]
pub struct OAuthClients {
    pub github: Option<String>,
    pub gitlab: Option<String>,
}

impl OAuthClients {
    /// Values of the environment, then those the build was made with.
    pub fn from_environment() -> Self {
        let read = |name: &str, built_in: Option<&str>| {
            let value = std::env::var(name)
                .ok()
                .or_else(|| built_in.map(str::to_owned))?;
            let value = value.trim();
            let valid = (1..=200).contains(&value.len())
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
            valid.then(|| value.to_owned())
        };
        Self {
            github: read(
                "GITTREE_GITHUB_CLIENT_ID",
                option_env!("GITTREE_GITHUB_CLIENT_ID"),
            ),
            gitlab: read(
                "GITTREE_GITLAB_CLIENT_ID",
                option_env!("GITTREE_GITLAB_CLIENT_ID"),
            ),
        }
    }

    fn get(&self, provider: Provider) -> Option<&str> {
        match provider {
            Provider::GitHub => self.github.as_deref(),
            Provider::GitLab => self.gitlab.as_deref(),
            Provider::Azure | Provider::Bitbucket => None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    /// Seconds since the epoch.
    #[serde(default)]
    expires_at: Option<i64>,
    #[serde(default)]
    user: User,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderStatus {
    /// Signing in through the browser is possible in this build.
    pub browser_sign_in: bool,
    pub user: Option<User>,
    /// Set when the account will be forgotten at exit, with the reason.
    pub warning: Option<String>,
}

/// A sign-in waiting for the user to type `user_code` in the browser.
#[derive(Debug, Clone)]
pub struct DeviceLogin {
    pub provider: Provider,
    pub user_code: String,
    pub verification_url: String,
    device_code: String,
    deadline: Instant,
    interval: Duration,
}

/// A saved draft, and whether the pull request changed since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedDraft {
    pub draft: ReviewDraft,
    pub stale: bool,
}

pub struct HostingService {
    vault: Arc<Vault>,
    http: Arc<dyn HttpClient>,
    clients: OAuthClients,
    /// A refresh token works once, so only one thread may use it.
    refreshing: Mutex<()>,
    /// Shorter in tests.
    second: Duration,
}

impl HostingService {
    pub fn new(vault: Arc<Vault>, http: Arc<dyn HttpClient>, clients: OAuthClients) -> Self {
        let second = Duration::from_secs(1);
        Self {
            vault,
            http,
            clients,
            refreshing: Mutex::new(()),
            second,
        }
    }

    pub fn status(&self, provider: Provider) -> Result<ProviderStatus> {
        Ok(ProviderStatus {
            browser_sign_in: self.clients.get(provider).is_some(),
            user: self.account(provider)?.map(|account| account.user),
            warning: self.vault.memory_only()?,
        })
    }

    /// Signs in with a personal access token. Azure DevOps tokens can be
    /// limited to one organization, so it asks for the repository.
    pub fn set_token(
        &self,
        provider: Provider,
        token: &str,
        repository: Option<&HostedRepository>,
    ) -> Result<User> {
        let token = token.trim();
        if !(20..=400).contains(&token.len()) || !token.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(Error::rejected("Invalid personal access token"));
        }
        let user = self.fetch_user(provider, token, repository)?;
        let account = Account {
            access_token: token.to_owned(),
            user: user.clone(),
            ..Account::default()
        };
        self.vault.set_account(provider_key(provider), &account)?;
        Ok(user)
    }

    /// Signs out and removes the drafts of the provider.
    pub fn sign_out(&self, provider: Provider) -> Result<()> {
        self.vault.remove_account(provider_key(provider))?;
        self.vault.remove_provider_drafts(provider_key(provider))
    }

    /// Forgets all accounts and drafts. The key of the AI provider stays,
    /// unless the file cannot be read any more.
    pub fn reset(&self) -> Result<()> {
        let providers = [Provider::GitHub, Provider::GitLab, Provider::Azure];
        if providers
            .into_iter()
            .try_for_each(|provider| self.sign_out(provider))
            .is_err()
        {
            self.vault.reset()?;
        }
        Ok(())
    }

    /// Starts the device flow: the caller shows the code and opens the page.
    pub fn start_login(&self, provider: Provider) -> Result<DeviceLogin> {
        let client = self.client_id(provider)?;
        let (url, host) = match provider {
            Provider::GitHub => ("https://github.com/login/device/code", "github.com"),
            _ => ("https://gitlab.com/oauth/authorize_device", "gitlab.com"),
        };
        let mut fields = vec![("client_id", client)];
        if provider == Provider::GitLab {
            fields.push(("scope", "api"));
        }
        let device = self.post_form(url, &fields)?;
        let verification_url = first(
            &device,
            &[
                "/verification_uri_complete",
                "/verification_uri",
                "/verification_url",
            ],
        );
        let safe = Url::parse(&verification_url)
            .is_ok_and(|url| url.scheme() == "https" && url.host_str() == Some(host));
        if !safe {
            return Err(Error::rejected(
                "The provider returned an unsafe verification address",
            ));
        }
        let seconds = |key: &str, default: u64| device[key].as_u64().unwrap_or(default);
        Ok(DeviceLogin {
            provider,
            user_code: owned(&device, "/user_code"),
            verification_url,
            device_code: owned(&device, "/device_code"),
            deadline: Instant::now() + Duration::from_secs(seconds("expires_in", 900).min(3600)),
            interval: Duration::from_secs(seconds("interval", 5).clamp(5, 60)),
        })
    }

    /// Waits until the user confirms. None when `cancel` was set.
    pub fn finish_login(&self, login: &DeviceLogin, cancel: &AtomicBool) -> Result<Option<User>> {
        let client = self.client_id(login.provider)?;
        let mut interval = login.interval;
        while Instant::now() < login.deadline {
            let until = Instant::now() + interval.mul_f64(self.second.as_secs_f64());
            while Instant::now() < until && !cancel.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(100).min(self.second));
            }
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let token = self.post_form(
                token_url(login.provider),
                &[
                    ("client_id", client),
                    ("device_code", &login.device_code),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ],
            )?;
            match text(&token, "/error") {
                "" => {}
                "authorization_pending" => continue,
                "slow_down" => {
                    interval += Duration::from_secs(5);
                    continue;
                }
                error => {
                    let description = text(&token, "/error_description");
                    let message = if description.is_empty() {
                        error
                    } else {
                        description
                    };
                    return Err(Error::rejected(message));
                }
            }
            let mut account = Account::default();
            account.update(&token)?;
            account.user = self.fetch_user(login.provider, &account.access_token, None)?;
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            self.vault
                .set_account(provider_key(login.provider), &account)?;
            return Ok(Some(account.user));
        }
        Err(Error::rejected("The authorization expired: start again"))
    }

    pub fn pull_requests(
        &self,
        repository: &HostedRepository,
        page: u32,
        filter: Filter,
        search: &str,
    ) -> Result<Page<PullRequest>> {
        let search: String = search.trim().to_lowercase().chars().take(200).collect();
        let api = self.api(repository)?;
        adapter(repository.provider).list(&api, page.clamp(1, 10_000), filter, &search)
    }

    pub fn pull_request(
        &self,
        repository: &HostedRepository,
        number: u64,
    ) -> Result<PullRequestDetail> {
        adapter(repository.provider).detail(&self.api(repository)?, number)
    }

    pub fn pull_request_files(
        &self,
        repository: &HostedRepository,
        number: u64,
        page: u32,
    ) -> Result<Page<PullRequestFile>> {
        let api = self.api(repository)?;
        adapter(repository.provider).files(&api, number, page.clamp(1, 10_000))
    }

    pub fn resolve_thread(
        &self,
        repository: &HostedRepository,
        number: u64,
        thread: &str,
        resolved: bool,
    ) -> Result<()> {
        let api = self.api(repository)?;
        adapter(repository.provider).resolve_thread(&api, number, thread, resolved)
    }

    pub fn save_draft(
        &self,
        repository: &HostedRepository,
        number: u64,
        draft: &ReviewDraft,
    ) -> Result<()> {
        let key = draft_key(repository, number);
        if draft.is_empty() {
            self.vault.remove_draft(&key)
        } else {
            self.vault.save_draft(&key, draft)
        }
    }

    pub fn draft(
        &self,
        repository: &HostedRepository,
        number: u64,
        head: &str,
    ) -> Result<Option<SavedDraft>> {
        let draft: Option<ReviewDraft> = self.vault.draft(&draft_key(repository, number))?;
        Ok(draft.map(|draft| SavedDraft {
            stale: draft.head != head,
            draft,
        }))
    }

    /// Sends a review. After a failure `draft` has only what was not sent.
    pub fn submit_review(
        &self,
        repository: &HostedRepository,
        number: u64,
        draft: &mut ReviewDraft,
    ) -> Result<()> {
        draft.validate()?;
        let api = self.api(repository)?;
        let save = |draft: &ReviewDraft| self.save_draft(repository, number, draft);
        save(draft)?;
        let mut progress = Progress::new(draft, &save);
        adapter(repository.provider).submit_review(&api, number, &mut progress)
    }

    pub fn create_pull_request(
        &self,
        repository: &HostedRepository,
        new: &NewPullRequest,
    ) -> Result<CreatedPullRequest> {
        let title = new.title.trim();
        if title.is_empty() || title.chars().count() > 256 || title.contains(char::is_control) {
            return Err(Error::rejected(
                "The title must have from 1 to 256 characters",
            ));
        }
        if new.body.len() > model::MAX_BODY || new.body.contains('\0') {
            return Err(Error::rejected("The description is too long"));
        }
        safe_ref(&new.source)?;
        safe_ref(&new.target)?;
        if new.source == new.target {
            return Err(Error::rejected("Source and target branches must differ"));
        }
        for names in [&new.reviewers, &new.assignees, &new.labels] {
            let valid = |name: &String| {
                (1..=100).contains(&name.chars().count()) && !name.contains(char::is_control)
            };
            if names.len() > MAX_NAMES || !names.iter().all(valid) {
                return Err(Error::rejected(
                    "Invalid list of reviewers, assignees or labels",
                ));
            }
        }
        if new.work_items.len() > MAX_NAMES {
            return Err(Error::rejected("Too many work items"));
        }
        let new = NewPullRequest {
            title: title.to_owned(),
            ..new.clone()
        };
        adapter(repository.provider).create(&self.api(repository)?, &new)
    }

    fn account(&self, provider: Provider) -> Result<Option<Account>> {
        self.vault.account(provider_key(provider))
    }

    fn api<'a>(&'a self, repository: &'a HostedRepository) -> Result<Api<'a>> {
        let account = self.fresh_account(repository.provider)?;
        Ok(Api {
            http: &*self.http,
            repository,
            token: account.access_token,
            viewer: account.user,
        })
    }

    fn fresh_account(&self, provider: Provider) -> Result<Account> {
        let _guard = self
            .refreshing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut account = self
            .account(provider)?
            .ok_or_else(|| Error::rejected(format!("Connect {} first", provider_name(provider))))?;
        let expired = account.expires_at.is_some_and(|at| at <= now() + 60);
        let Some(refresh_token) = account.refresh_token.clone().filter(|_| expired) else {
            return Ok(account);
        };
        let token = self.post_form(
            token_url(provider),
            &[
                ("client_id", self.client_id(provider)?),
                ("grant_type", "refresh_token"),
                ("refresh_token", &refresh_token),
            ],
        )?;
        account.update(&token).map_err(|_| {
            Error::rejected(format!("Sign in to {} again", provider_name(provider)))
        })?;
        self.vault.set_account(provider_key(provider), &account)?;
        Ok(account)
    }

    fn client_id(&self, provider: Provider) -> Result<&str> {
        self.clients.get(provider).ok_or_else(|| {
            let name = provider_name(provider);
            Error::rejected(format!("Use a personal access token to connect {name}"))
        })
    }

    fn post_form(&self, url: &str, fields: &[(&str, &str)]) -> Result<Value> {
        let response = self
            .http
            .send(Request::new(Method::POST, url).form(fields))?;
        // Providers use an error status for "not confirmed yet" as well.
        match serde_json::from_str::<Value>(&response.body) {
            Ok(value) if value["error"].is_string() => Ok(value),
            _ => read_json(&response),
        }
    }

    fn fetch_user(
        &self,
        provider: Provider,
        token: &str,
        repository: Option<&HostedRepository>,
    ) -> Result<User> {
        let url = match (provider, repository) {
            (Provider::GitLab, _) => "https://gitlab.com/api/v4/user".to_owned(),
            (Provider::Azure, Some(repository)) => {
                let organization = repository.owner_path.split('/').next().unwrap_or_default();
                let organization = gittree_core::remote_url::encode(organization);
                format!(
                    "https://dev.azure.com/{organization}/_apis/connectionData?api-version=7.1-preview"
                )
            }
            (Provider::Azure, None) => {
                "https://app.vssps.visualstudio.com/_apis/profile/profiles/me\
                ?api-version=7.1-preview"
                    .to_owned()
            }
            _ => "https://api.github.com/user".to_owned(),
        };
        let request =
            Request::new(Method::GET, url).header("authorization", authorization(provider, token));
        let data = read_json(&self.http.send(request)?)?;
        let user = if provider == Provider::Azure {
            azure_user(&data)
        } else {
            github::user(&data)
        };
        if user.id.is_empty() || user.login.is_empty() {
            return Err(Error::rejected(
                "The provider did not say who the token belongs to",
            ));
        }
        Ok(user)
    }
}

impl Account {
    /// Takes over the answer of a token request.
    fn update(&mut self, token: &Value) -> Result<()> {
        let access_token = owned(token, "/access_token");
        if access_token.is_empty() {
            return Err(Error::rejected(
                "The provider did not return an access token",
            ));
        }
        self.access_token = access_token;
        if let Some(refresh_token) = token["refresh_token"].as_str() {
            self.refresh_token = Some(refresh_token.to_owned());
        }
        self.expires_at = token["expires_in"].as_i64().map(|seconds| now() + seconds);
        Ok(())
    }
}

fn azure_user(data: &Value) -> User {
    let identity = data.get("authenticatedUser").unwrap_or(data);
    let account = first(identity, &["/properties/Account/$value", "/emailAddress"]);
    let name = first(
        identity,
        &["/customDisplayName", "/providerDisplayName", "/displayName"],
    );
    User {
        id: owned(identity, "/id"),
        login: if account.is_empty() {
            first(
                identity,
                &["/providerDisplayName", "/customDisplayName", "/displayName"],
            )
        } else {
            account
        },
        name,
    }
}

fn token_url(provider: Provider) -> &'static str {
    match provider {
        Provider::GitHub => "https://github.com/login/oauth/access_token",
        _ => "https://gitlab.com/oauth/token",
    }
}

pub fn provider_name(provider: Provider) -> &'static str {
    match provider {
        Provider::GitHub => "GitHub",
        Provider::GitLab => "GitLab",
        Provider::Azure => "Azure DevOps",
        Provider::Bitbucket => "Bitbucket",
    }
}

fn draft_key(repository: &HostedRepository, number: u64) -> String {
    let HostedRepository {
        provider,
        owner_path,
        name,
        ..
    } = repository;
    format!("{}:{owner_path}/{name}:{number}", provider_key(*provider))
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

#[cfg(test)]
mod tests;
