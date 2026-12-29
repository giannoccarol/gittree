//! Recognizes the hosting provider behind a remote URL.

use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    GitHub,
    GitLab,
    Bitbucket,
    Azure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteInfo {
    pub provider: Option<Provider>,
    pub host: String,
    pub owner_path: String,
    pub repository: String,
    /// Address of the repository in a browser.
    pub web_base: String,
}

pub fn parse_remote_url(remote: &str) -> Option<RemoteInfo> {
    let value = remote.trim();
    let (host, path) = split_host(value)?;
    let host = host.to_lowercase();
    let path = path.trim_matches('/');
    let path = strip_git_suffix(path).trim_end_matches('/');
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if host.is_empty() || segments.len() < 2 {
        return None;
    }
    if is_azure(&host) {
        return parse_azure(&host, &segments);
    }
    let (repository, owner) = segments.split_last()?;
    let owner_path = owner.join("/");
    let provider = [
        ("github", Provider::GitHub),
        ("gitlab", Provider::GitLab),
        ("bitbucket", Provider::Bitbucket),
    ]
    .into_iter()
    .find_map(|(name, provider)| host.contains(name).then_some(provider));
    Some(RemoteInfo {
        provider,
        web_base: format!("https://{host}/{owner_path}/{repository}"),
        host,
        owner_path,
        repository: (*repository).to_owned(),
    })
}

/// Page of the provider that starts a pull request.
pub fn pull_request_url(remote: &RemoteInfo, source: &str, target: &str) -> Option<String> {
    if source.is_empty() || target.is_empty() {
        return None;
    }
    let (base, source, target) = (&remote.web_base, encode(source), encode(target));
    Some(match remote.provider? {
        Provider::GitHub => format!("{base}/compare/{target}...{source}?expand=1"),
        Provider::GitLab => format!(
            "{base}/-/merge_requests/new?merge_request%5Bsource_branch%5D={source}&merge_request%5Btarget_branch%5D={target}"
        ),
        Provider::Bitbucket => format!("{base}/pull-requests/new?source={source}&dest={target}"),
        Provider::Azure => {
            format!("{base}/pullrequestcreate?sourceRef={source}&targetRef={target}")
        }
    })
}

/// Encodes everything outside the unreserved set, like `encodeURIComponent`.
pub fn encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn split_host(value: &str) -> Option<(String, String)> {
    if value.contains("://") {
        let url = Url::parse(value).ok()?;
        return Some((url.host_str()?.to_owned(), url.path().to_owned()));
    }
    // scp style: [user@]host:path
    let (authority, path) = value.split_once(':')?;
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    Some((host.to_owned(), path.to_owned()))
}

fn strip_git_suffix(path: &str) -> &str {
    match path
        .len()
        .checked_sub(4)
        .and_then(|at| path.split_at_checked(at))
    {
        Some((name, suffix)) if suffix.eq_ignore_ascii_case(".git") => name,
        _ => path,
    }
}

fn is_azure(host: &str) -> bool {
    host == "dev.azure.com" || host == "ssh.dev.azure.com" || host.ends_with(".visualstudio.com")
}

fn parse_azure(host: &str, segments: &[&str]) -> Option<RemoteInfo> {
    let after_git = || {
        let marker = segments
            .iter()
            .position(|part| part.eq_ignore_ascii_case("_git"))?;
        segments.get(marker + 1).copied()
    };
    let (organization, project, repository) = match host {
        "ssh.dev.azure.com" | "vs-ssh.visualstudio.com" => match segments {
            [version, organization, project, repository, ..]
                if version.eq_ignore_ascii_case("v3") =>
            {
                (*organization, *project, *repository)
            }
            _ => return None,
        },
        "dev.azure.com" => (segments[0], segments[1], after_git()?),
        _ => (
            host.strip_suffix(".visualstudio.com")?,
            segments[0],
            after_git()?,
        ),
    };
    Some(RemoteInfo {
        provider: Some(Provider::Azure),
        host: host.to_owned(),
        owner_path: format!("{organization}/{project}"),
        repository: repository.to_owned(),
        web_base: format!("https://dev.azure.com/{organization}/{project}/_git/{repository}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(url: &str) -> Option<(Option<Provider>, String)> {
        parse_remote_url(url).map(|info| (info.provider, info.web_base))
    }

    #[test]
    fn recognizes_the_common_forms() {
        let github = Some((
            Some(Provider::GitHub),
            "https://github.com/me/app".to_owned(),
        ));
        for url in [
            "https://github.com/me/app.git",
            "https://user@github.com/me/app/",
            "git@github.com:me/app.git",
            "ssh://git@github.com:22/me/app.git",
        ] {
            assert_eq!(summary(url), github, "{url}");
        }
        let nested = parse_remote_url("git@gitlab.example.com:group/sub/app.git").unwrap();
        assert_eq!(nested.provider, Some(Provider::GitLab));
        assert_eq!(
            (nested.owner_path.as_str(), nested.repository.as_str()),
            ("group/sub", "app")
        );
        assert_eq!(
            parse_remote_url("https://git.example.com/a/b")
                .unwrap()
                .provider,
            None
        );
    }

    #[test]
    fn normalizes_every_azure_address() {
        let azure = Some((
            Some(Provider::Azure),
            "https://dev.azure.com/org/proj/_git/app".to_owned(),
        ));
        for url in [
            "https://dev.azure.com/org/proj/_git/app",
            "https://org@dev.azure.com/org/proj/_git/app",
            "git@ssh.dev.azure.com:v3/org/proj/app",
            "https://org.visualstudio.com/proj/_git/app",
        ] {
            assert_eq!(summary(url), azure, "{url}");
        }
        assert_eq!(summary("https://dev.azure.com/org/proj"), None);
    }

    #[test]
    fn rejects_what_is_not_a_remote() {
        for url in [
            "",
            "   ",
            "nothing",
            "https://github.com/only",
            "/local/path",
            "https://",
        ] {
            assert_eq!(summary(url), None, "{url:?}");
        }
    }

    #[test]
    fn pull_request_links_encode_branch_names() {
        let remote = parse_remote_url("https://github.com/me/app").unwrap();
        assert_eq!(
            pull_request_url(&remote, "feat/a&b", "main").unwrap(),
            "https://github.com/me/app/compare/main...feat%2Fa%26b?expand=1"
        );
        assert_eq!(pull_request_url(&remote, "", "main"), None);
    }
}
