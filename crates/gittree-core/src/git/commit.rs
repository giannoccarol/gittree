use super::repository::Repository;
use crate::error::{Error, Result, ResultExt};
use crate::validate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityScope {
    Local,
    Global,
}

impl IdentityScope {
    fn name(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Global => "global",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signing {
    pub enabled_by_default: bool,
    /// `openpgp`, `ssh` or `x509`.
    pub format: String,
    pub key: String,
}

impl Signing {
    pub fn available(&self) -> bool {
        !self.key.is_empty() && ["openpgp", "ssh", "x509"].contains(&self.format.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identity {
    pub name: Option<(String, IdentityScope)>,
    pub email: Option<(String, IdentityScope)>,
    pub signing: Signing,
}

impl Identity {
    pub fn is_configured(&self) -> bool {
        self.name.is_some() && self.email.is_some()
    }
}

#[derive(Debug, Clone, Default)]
pub struct CommitOptions<'a> {
    pub summary: &'a str,
    pub body: &'a str,
    pub amend: bool,
    pub signoff: bool,
    /// None follows the Git configuration.
    pub sign: Option<bool>,
    /// Name and email used instead of the configured identity.
    pub author: Option<(&'a str, &'a str)>,
}

impl Repository {
    pub fn identity(&self) -> Result<Identity> {
        self.exclusive(|| {
            // Scoped lookups ignore include directives, unscoped ones follow them.
            let direct = self.config(false)?;
            let effective = self.config(true)?;
            let scoped = |key: &str| {
                [IdentityScope::Local, IdentityScope::Global]
                    .into_iter()
                    .find_map(|scope| {
                        let value = last_value(&direct, key, Some(scope.name()))?;
                        Some((value.to_owned(), scope))
                    })
            };
            let value = |key: &str| last_value(&effective, key, None).unwrap_or("").to_owned();
            let format = value("gpg.format");
            Ok(Identity {
                name: scoped("user.name"),
                email: scoped("user.email"),
                signing: Signing {
                    enabled_by_default: ["true", "yes", "on", "1"]
                        .contains(&value("commit.gpgsign").to_lowercase().as_str()),
                    format: if format.is_empty() {
                        "openpgp".to_owned()
                    } else {
                        format
                    },
                    key: value("user.signingkey"),
                },
            })
        })
    }

    pub fn set_identity(&self, name: &str, email: &str, scope: IdentityScope) -> Result<()> {
        self.exclusive(|| {
            let name = validate::single_line(name, "name", 200)?;
            let email = validate::email(email)?;
            let scope = format!("--{}", scope.name());
            self.git.run(&["config", &scope, "user.name", name])?;
            self.git.run(&["config", &scope, "user.email", email])?;
            Ok(())
        })
    }

    /// Commits what is staged and returns the new hash.
    pub fn commit(&self, options: &CommitOptions<'_>) -> Result<String> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            let summary = validate::single_line(options.summary, "commit summary", 200)?;
            let body = options.body.trim();
            if body.len() > 100_000 || body.contains('\0') {
                return Err(Error::rejected("Invalid Git commit body"));
            }
            let identity = self.identity()?;
            if !identity.is_configured() {
                return Err(Error::rejected(
                    "Git identity is missing; configure user.name and user.email",
                ));
            }
            let mut args = vec!["commit", "-m", summary];
            if !body.is_empty() {
                args.extend(["-m", body]);
            }
            if options.amend {
                self.assert_commit("HEAD")?;
                args.push("--amend");
            } else if self
                .git
                .run(&["diff", "--cached", "--name-only", "-z"])?
                .is_empty()
            {
                return Err(Error::rejected("There are no staged changes to commit"));
            }
            if options.signoff {
                args.push("--signoff");
            }
            match options.sign {
                Some(true) if !identity.signing.available() => {
                    return Err(Error::rejected(
                        "Commit signing requires a configured signing key (user.signingKey)",
                    ));
                }
                Some(true) => args.push("-S"),
                Some(false) => args.push("--no-gpg-sign"),
                None => {}
            }
            let author = match options.author {
                Some((name, email)) => {
                    let name = validate::single_line(name, "author name", 200)?;
                    Some(format!("--author={name} <{}>", validate::email(email)?))
                }
                None => None,
            };
            args.extend(author.as_deref());
            self.git.run(&args).context("Commit failed")?;
            self.head()
        })
    }

    /// `(scope, key, value)` in the order Git applies them.
    fn config(&self, includes: bool) -> Result<Vec<(String, String, String)>> {
        let includes = if includes {
            "--includes"
        } else {
            "--no-includes"
        };
        let raw = self
            .git
            .run(&["config", "--list", "-z", "--show-scope", includes])?;
        let mut fields = raw.split('\0');
        let mut entries = Vec::new();
        while let (Some(scope), Some(entry)) = (fields.next(), fields.next()) {
            let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
            entries.push((scope.to_owned(), key.to_owned(), value.to_owned()));
        }
        Ok(entries)
    }
}

fn last_value<'a>(
    entries: &'a [(String, String, String)],
    key: &str,
    scope: Option<&str>,
) -> Option<&'a str> {
    entries
        .iter()
        .rev()
        .find(|entry| entry.1 == key && scope.is_none_or(|scope| entry.0 == scope))
        .map(|entry| entry.2.trim())
        .filter(|value| !value.is_empty())
}
