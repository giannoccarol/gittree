use super::network_error::describe_network_error;
use super::repository::Repository;
use crate::error::{Result, ResultExt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmoduleState {
    UpToDate,
    NotInitialized,
    /// Another commit is checked out than the one the repository records.
    Modified,
    Conflicted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    pub path: String,
    pub commit: String,
    pub state: SubmoduleState,
}

impl Repository {
    pub fn submodules(&self) -> Result<Vec<Submodule>> {
        if !self.path().join(".gitmodules").exists() {
            return Ok(Vec::new());
        }
        self.exclusive(|| {
            let raw = self
                .git
                .run(&["submodule", "status"])
                .context("Failed to get submodules")?;
            Ok(super::lines(&raw).filter_map(parse_line).collect())
        })
    }

    /// Checks out the recorded commits. `init` also sets up new submodules.
    pub fn update_submodules(&self, init: bool) -> Result<()> {
        self.exclusive(|| {
            self.assert_no_pending_operation()?;
            let mut args = vec!["submodule", "update", "--recursive"];
            if init {
                args.push("--init");
            }
            self.git
                .run_network(&args)
                .map(drop)
                .map_err(|error| describe_network_error("Failed to update submodules", error))
        })
    }
}

/// `<state><commit> <path>[ (<description>)]`
fn parse_line(line: &str) -> Option<Submodule> {
    let state = match line.chars().next()? {
        '-' => SubmoduleState::NotInitialized,
        '+' => SubmoduleState::Modified,
        'U' => SubmoduleState::Conflicted,
        _ => SubmoduleState::UpToDate,
    };
    let (commit, rest) = line.get(1..)?.split_once(' ')?;
    let path = match rest.rsplit_once(" (") {
        Some((path, _)) if rest.ends_with(')') => path,
        _ => rest,
    };
    Some(Submodule {
        path: path.to_owned(),
        commit: commit.to_owned(),
        state,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_state_and_paths_with_spaces() {
        let hash = "a".repeat(40);
        let parse = |line: String| parse_line(&line).unwrap();
        let clean = parse(format!(" {hash} libs/my lib (v1.0-2-gabc)"));
        assert_eq!(
            (clean.path.as_str(), clean.state),
            ("libs/my lib", SubmoduleState::UpToDate)
        );
        let missing = parse(format!("-{hash} libs/other"));
        assert_eq!(
            (missing.path.as_str(), missing.state),
            ("libs/other", SubmoduleState::NotInitialized)
        );
        assert_eq!(
            parse(format!("+{hash} x (heads/main)")).state,
            SubmoduleState::Modified
        );
    }
}
