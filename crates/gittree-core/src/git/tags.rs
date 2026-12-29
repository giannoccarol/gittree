use super::network_error::describe_network_error;
use super::repository::Repository;
use crate::error::{Error, Result, ResultExt};
use crate::validate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    /// The commit the tag leads to, also for an annotated tag.
    pub commit: String,
    pub annotated: bool,
    /// Seconds since the epoch, 0 when the tagged object has no date.
    pub date: i64,
}

const TAG_FORMAT: &str = "--format=%(refname:lstrip=2)%09%(objecttype)%09\
%(if)%(*objectname)%(then)%(*objectname)%(else)%(objectname)%(end)%09%(creatordate:unix)";

impl Repository {
    /// Newest first.
    pub fn tags(&self) -> Result<Vec<Tag>> {
        self.exclusive(|| {
            let raw = self
                .git
                .run(&[
                    "for-each-ref",
                    "--sort=-creatordate",
                    TAG_FORMAT,
                    "refs/tags",
                ])
                .context("Failed to get tags")?;
            Ok(super::lines(&raw)
                .filter_map(|line| {
                    let mut fields = line.split('\t');
                    let name = fields.next()?.to_owned();
                    let annotated = fields.next()? == "tag";
                    let commit = fields.next()?.to_owned();
                    let date = fields
                        .next()
                        .and_then(|date| date.parse().ok())
                        .unwrap_or(0);
                    Some(Tag {
                        name,
                        commit,
                        annotated,
                        date,
                    })
                })
                .collect())
        })
    }

    pub fn create_tag(&self, name: &str, commit: &str, message: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            self.assert_commit(commit)?;
            validate::tag_name(name)?;
            if self.ref_exists(&format!("refs/tags/{name}"))? {
                return Err(Error::rejected(format!("Tag already exists: {name}")));
            }
            let message = message.trim();
            if message.len() > 10_000 || message.contains('\0') {
                return Err(Error::rejected("Invalid tag annotation"));
            }
            let args = if message.is_empty() {
                vec!["tag", name, commit]
            } else {
                vec!["tag", "-a", name, commit, "-m", message]
            };
            self.git
                .run(&args)
                .map(drop)
                .context("Failed to create tag")
        })
    }

    pub fn delete_tag(&self, name: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_tag(name)?;
            self.git
                .run(&["tag", "-d", name])
                .map(drop)
                .context("Failed to delete tag")
        })
    }

    pub fn push_tags(&self, remote: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_remote(remote)?;
            self.git
                .run(&["push", remote, "--tags"])
                .map(drop)
                .map_err(|error| describe_network_error("Failed to push tags", error))
        })
    }

    pub fn delete_remote_tag(&self, remote: &str, name: &str) -> Result<()> {
        self.exclusive(|| {
            self.assert_remote(remote)?;
            self.assert_tag(name)?;
            self.git
                .run(&["push", remote, &format!(":refs/tags/{name}")])
                .map(drop)
                .map_err(|error| describe_network_error("Failed to delete remote tag", error))
        })
    }

    fn assert_tag(&self, name: &str) -> Result<()> {
        validate::tag_name(name)?;
        if self.ref_exists(&format!("refs/tags/{name}"))? {
            return Ok(());
        }
        Err(Error::rejected(format!("Tag not found: {name}")))
    }
}
