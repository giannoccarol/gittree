use super::repository::Repository;
use crate::error::{Result, ResultExt};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashEntry {
    pub index: usize,
    pub commit: String,
    pub date: i64,
    pub message: String,
}

impl Repository {
    pub fn stashes(&self) -> Result<Vec<StashEntry>> {
        self.exclusive(|| {
            let raw = self
                .git
                .run(&["stash", "list", "-z", "--format=%H%x1f%ct%x1f%gs"])
                .context("Failed to get stash list")?;
            Ok(super::nul_separated(&raw)
                .enumerate()
                .filter_map(|(index, record)| {
                    let mut fields = record.splitn(3, '\x1f');
                    Some(StashEntry {
                        index,
                        commit: fields.next()?.to_owned(),
                        date: fields.next()?.parse().ok()?,
                        message: fields.next()?.to_owned(),
                    })
                })
                .collect())
        })
    }

    /// Stashes every change, untracked files included.
    pub fn stash(&self, message: Option<&str>) -> Result<()> {
        self.exclusive(|| {
            let mut args = vec!["stash", "push", "-u"];
            if let Some(message) = message.map(str::trim).filter(|message| !message.is_empty()) {
                args.extend(["-m", message]);
            }
            self.git.run(&args).map(drop).context("Failed to stash")
        })
    }

    pub fn stash_pop(&self, index: usize) -> Result<()> {
        self.stash_command("pop", index)
    }

    pub fn stash_apply(&self, index: usize) -> Result<()> {
        self.stash_command("apply", index)
    }

    pub fn stash_drop(&self, index: usize) -> Result<()> {
        self.stash_command("drop", index)
    }

    fn stash_command(&self, command: &str, index: usize) -> Result<()> {
        self.exclusive(|| {
            self.git
                .run(&["stash", command, &format!("stash@{{{index}}}")])
                .map(drop)
                .context(format!("Failed to {command} stash"))
        })
    }
}
