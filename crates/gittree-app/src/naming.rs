//! Suggested names for branches and tags, and the GitFlow conventions.

use gittree_core::Result;
use gittree_core::git::{BranchKind, BranchList, MergeStrategy, Repository};
use std::cmp::Ordering;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::format::split_remote;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchType {
    Feature,
    Bugfix,
    Custom,
}

impl BranchType {
    /// The prefix the repository already uses most for this type.
    pub fn prefix(self, branches: &BranchList) -> &'static str {
        let aliases: &[&'static str] = match self {
            Self::Feature => &["feature", "features", "feat"],
            Self::Bugfix => &["bugfix", "bug", "fix", "hotfix"],
            Self::Custom => return "",
        };
        let uses = |alias: &str| {
            let names = branches.branches.iter().map(|branch| match branch.kind {
                BranchKind::Local => branch.name.as_str(),
                BranchKind::Remote => split_remote(&branch.name).1,
            });
            names
                .filter(|name| {
                    name.split_once('/')
                        .is_some_and(|(prefix, _)| prefix.eq_ignore_ascii_case(alias))
                })
                .count()
        };
        // On a tie the first alias wins, and `max_by_key` keeps the last one.
        aliases
            .iter()
            .rev()
            .max_by_key(|alias| uses(alias))
            .copied()
            .unwrap_or_default()
    }

    pub fn branch_name(self, description: &str, branches: &BranchList) -> String {
        if self == Self::Custom {
            let parts = description
                .split('/')
                .map(slug)
                .filter(|part| !part.is_empty());
            return parts.collect::<Vec<_>>().join("/");
        }
        let slug = slug(description);
        if slug.is_empty() {
            slug
        } else {
            format!("{}/{slug}", self.prefix(branches))
        }
    }
}

/// `Pagina d'accesso` becomes `pagina-d-accesso`.
pub fn slug(text: &str) -> String {
    let mut slug = String::new();
    // The accents become characters of their own, which are left out.
    let letters = text
        .trim()
        .nfkd()
        .filter(|letter| !is_combining_mark(*letter));
    for character in letters.flat_map(char::to_lowercase) {
        let character = match character {
            character if character.is_ascii_alphanumeric() || character == '.' => character,
            _ => '-',
        };
        if character != '-' || !slug.ends_with('-') {
            slug.push(character);
        }
    }
    slug.trim_matches(['.', '-']).to_owned()
}

/// The latest tag and a proposal for the next one, empty where no tag shows
/// how they are numbered here.
pub fn next_tag(tags: &[String]) -> (Option<&str>, String) {
    let latest = tags
        .iter()
        .map(String::as_str)
        .max_by(|a, b| compare_tags(a, b));
    let Some(tag) = latest else {
        return (None, String::new());
    };
    let end = tag
        .rfind(|character: char| character.is_ascii_digit())
        .map(|index| index + 1);
    let next = end.and_then(|end| {
        let start = tag[..end].rfind(|character: char| !character.is_ascii_digit());
        let start = start.map_or(0, |index| {
            index + tag[index..].chars().next().map_or(1, char::len_utf8)
        });
        let number: u64 = tag[start..end].parse().ok()?;
        let width = end - start;
        Some(format!(
            "{}{:0width$}{}",
            &tag[..start],
            number.checked_add(1)?,
            &tag[end..]
        ))
    });
    (Some(tag), next.unwrap_or_default())
}

/// Order of releases: numbers count as numbers, and `v1.0.0-rc.1` comes
/// before `v1.0.0`.
fn compare_tags(left: &str, right: &str) -> Ordering {
    let (mut a, mut b) = (left, right);
    loop {
        let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
        let (in_a, in_b) = (digits(a), digits(b));
        if in_a > 0 && in_b > 0 {
            let (x, y) = (
                a[..in_a].trim_start_matches('0'),
                b[..in_b].trim_start_matches('0'),
            );
            let order = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if order != Ordering::Equal {
                return order;
            }
            (a, b) = (&a[in_a..], &b[in_b..]);
            continue;
        }
        let (x, y) = (a.chars().next(), b.chars().next());
        match (x, y) {
            (None, None) => return left.cmp(right),
            (Some('-'), None) => return Ordering::Less,
            (None, Some('-')) => return Ordering::Greater,
            (x, y) if x != y => return x.cmp(&y),
            (x, _) => {
                let length = x.map_or(0, char::len_utf8);
                (a, b) = (&a[length..], &b[length..]);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Feature,
    Release,
    Hotfix,
}

impl Flow {
    pub const ALL: [Self; 3] = [Self::Feature, Self::Release, Self::Hotfix];

    pub fn name(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Release => "release",
            Self::Hotfix => "hotfix",
        }
    }

    pub fn of(branch: &str) -> Option<Self> {
        let (prefix, _) = branch.split_once('/')?;
        Self::ALL.into_iter().find(|flow| flow.name() == prefix)
    }

    /// The branch a new one starts from.
    pub fn base(self, branches: &BranchList) -> String {
        let (production, integration) = main_branches(branches);
        if self == Self::Hotfix {
            production
        } else {
            integration
        }
    }
}

/// Production and integration branch.
fn main_branches(branches: &BranchList) -> (String, String) {
    let exists = |name: &&str| {
        branches
            .branches
            .iter()
            .any(|branch| branch.kind == BranchKind::Local && branch.name == **name)
    };
    let first = branches.branches.iter();
    let first = first
        .filter(|branch| branch.kind == BranchKind::Local)
        .map(|branch| branch.name.as_str())
        .next();
    let production = ["main", "master"]
        .into_iter()
        .find(exists)
        .or(branches.current.as_deref())
        .or(first)
        .unwrap_or("main");
    let integration = ["develop"].into_iter().find(exists).unwrap_or(production);
    (production.to_owned(), integration.to_owned())
}

/// Merges a GitFlow branch where its type wants it, tags releases and hotfixes
/// and deletes the branch.
pub fn finish_flow(repository: &Repository, branch: &str, branches: &BranchList) -> Result<()> {
    let Some(flow) = Flow::of(branch) else {
        return Ok(());
    };
    let (production, integration) = main_branches(branches);
    let merge_into = |target: &str| {
        repository.checkout_branch(target)?;
        repository.merge(branch, MergeStrategy::NoFastForward)
    };
    let tag = || {
        let version = branch
            .split_once('/')
            .map_or("", |(_, rest)| rest)
            .replace('/', "-");
        let name = format!("v{}", version.strip_prefix('v').unwrap_or(&version));
        repository.create_tag(&name, "HEAD", branch)
    };
    match flow {
        Flow::Feature => merge_into(&integration)?,
        Flow::Release => {
            merge_into(&integration)?;
            if production != integration {
                merge_into(&production)?;
            }
            tag()?;
        }
        Flow::Hotfix => {
            merge_into(&production)?;
            tag()?;
            if production != integration {
                merge_into(&integration)?;
            }
        }
    }
    repository.delete_branch(branch, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gittree_core::git::Branch;

    fn branches(names: &[&str]) -> BranchList {
        let branches = names.iter().map(|name| Branch {
            full_name: format!("refs/heads/{name}"),
            name: (*name).to_owned(),
            kind: BranchKind::Local,
            commit: String::new(),
            current: false,
            upstream: None,
            remote: None,
            ahead: 0,
            behind: 0,
            upstream_gone: false,
        });
        BranchList {
            current: None,
            default_branch: None,
            branches: branches.collect(),
            remotes: Vec::new(),
        }
    }

    #[test]
    fn branch_names_follow_the_repository() {
        let list = branches(&["feat/a", "feat/b", "feature/c", "main"]);
        let name = BranchType::Feature.branch_name("  Profili àccount!  ", &list);
        assert_eq!(name, "feat/profili-account");
        assert_eq!(
            BranchType::Bugfix.branch_name("Crash", &list),
            "bugfix/crash"
        );
        assert_eq!(
            BranchType::Custom.branch_name("Release//V 2.", &list),
            "release/v-2"
        );
        assert_eq!(BranchType::Feature.branch_name("!!", &list), "");
    }

    #[test]
    fn the_next_tag_follows_the_latest_release() {
        let tags = |names: &[&str]| {
            names
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>()
        };
        let names = tags(&["v1.9.0", "v1.10.0-rc.1", "v1.10.0", "v0.99.9"]);
        assert_eq!(next_tag(&names), (Some("v1.10.0"), "v1.10.1".to_owned()));
        assert_eq!(next_tag(&tags(&["build-009"])).1, "build-010");
        assert_eq!(next_tag(&tags(&["nightly"])).1, "");
        assert_eq!(next_tag(&[]), (None, String::new()));
    }

    #[test]
    fn flows_start_from_the_right_branch() {
        let list = branches(&["master", "develop", "feature/a"]);
        assert_eq!(Flow::Feature.base(&list), "develop");
        assert_eq!(Flow::Hotfix.base(&list), "master");
        assert_eq!(Flow::Release.base(&branches(&["main"])), "main");
        assert_eq!(Flow::Hotfix.base(&branches(&["trunk"])), "trunk");
        assert_eq!(Flow::of("feature/a"), Some(Flow::Feature));
        assert_eq!(Flow::of("feature"), None);
    }

    /// A repository with `main`, `develop` and the given branch one commit ahead.
    fn flow_repository(
        branch: &str,
    ) -> (tempfile::TempDir, Repository, impl Fn(&[&str]) -> String) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_owned();
        let git = move |args: &[&str]| {
            let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&path)
                .args(identity)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["commit", "-q", "--allow-empty", "-m", "Start"]);
        git(&["branch", "develop"]);
        git(&["switch", "-q", "-c", branch]);
        git(&["commit", "-q", "--allow-empty", "-m", "Work"]);
        let repository = Repository::new(folder.path());
        (folder, repository, git)
    }

    #[test]
    fn finishing_a_release_merges_twice_and_tags_production() {
        let (_folder, repository, git) = flow_repository("release/1.4.0");
        let list = repository.branches().unwrap();
        finish_flow(&repository, "release/1.4.0", &list).unwrap();
        let subject = |name: &str| git(&["log", "-1", "--format=%s", name]);
        assert_eq!(subject("develop^2"), "Work");
        assert_eq!(subject("main^2"), "Work");
        assert_eq!(
            git(&["rev-parse", "v1.4.0^{commit}"]),
            git(&["rev-parse", "main"])
        );
        assert_eq!(git(&["cat-file", "-t", "v1.4.0"]), "tag");
        assert_eq!(git(&["branch", "--list", "release/*"]), "");
    }

    #[test]
    fn finishing_a_hotfix_ends_on_the_integration_branch() {
        let (_folder, repository, git) = flow_repository("hotfix/1.4.1");
        let list = repository.branches().unwrap();
        finish_flow(&repository, "hotfix/1.4.1", &list).unwrap();
        assert_eq!(
            git(&["rev-parse", "v1.4.1^{commit}"]),
            git(&["rev-parse", "main"])
        );
        assert_eq!(git(&["branch", "--show-current"]), "develop");
        assert_eq!(git(&["log", "-1", "--format=%s", "develop^2"]), "Work");
    }
}
