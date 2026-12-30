//! Runs the public operations against real, isolated repositories.

use gittree_core::Error;
use gittree_core::git::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

struct Fixture {
    root: TempDir,
    path: PathBuf,
    repo: Repository,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("repo");
        std::fs::create_dir(&path).unwrap();
        git(&path, &["init", "-q", "-b", "main"]);
        Self::open(root, path)
    }

    fn open(root: TempDir, path: PathBuf) -> Self {
        for (key, value) in [
            ("user.name", "GitTree Tests"),
            ("user.email", "gittree@example.test"),
            ("commit.gpgsign", "false"),
            ("tag.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            git(&path, &["config", key, value]);
        }
        let repo = Repository::new(&path);
        Self { root, path, repo }
    }

    /// A repository with one commit, pushed to a bare `origin`.
    fn with_remote() -> Self {
        let fixture = Self::new();
        fixture.commit("base.txt", "base\n", "base");
        let remote = fixture.remote();
        git(
            &fixture.path,
            &["init", "-q", "--bare", "-b", "main", &remote],
        );
        fixture.git(&["remote", "add", "origin", &remote]);
        fixture.git(&["push", "-q", "-u", "origin", "main"]);
        fixture
    }

    fn remote(&self) -> String {
        self.root
            .path()
            .join("remote.git")
            .to_str()
            .unwrap()
            .to_owned()
    }

    /// Another clone of the remote, to move it from outside.
    fn colleague(&self) -> PathBuf {
        let path = self.root.path().join("colleague");
        git(
            self.root.path(),
            &["clone", "-q", &self.remote(), path.to_str().unwrap()],
        );
        git(&path, &["config", "user.name", "Colleague"]);
        git(&path, &["config", "user.email", "colleague@example.test"]);
        git(&path, &["config", "commit.gpgsign", "false"]);
        path
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.path, args)
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.path.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.path.join(path)).unwrap()
    }

    fn commit(&self, path: &str, content: &str, message: &str) -> String {
        self.write(path, content);
        commit_all(&self.path, message)
    }

    /// `main` and `topic` change the same line; `main` is checked out.
    fn with_conflict() -> Self {
        let fixture = Self::new();
        fixture.commit("file.txt", "one\nbase\nthree\n", "base");
        fixture.git(&["checkout", "-q", "-b", "topic"]);
        fixture.commit("file.txt", "one\ntopic\nthree\n", "topic");
        fixture.git(&["checkout", "-q", "main"]);
        fixture.commit("file.txt", "one\nmain\nthree\n", "main");
        fixture
    }
}

fn git(directory: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn commit_all(directory: &Path, message: &str) -> String {
    git(directory, &["add", "-A"]);
    git(directory, &["commit", "-q", "-m", message]);
    git(directory, &["rev-parse", "HEAD"])
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[track_caller]
fn assert_fails<T: std::fmt::Debug>(result: Result<T, Error>, expected: &str) {
    let message = result.unwrap_err().to_string();
    assert!(
        message.contains(expected),
        "{message:?} does not contain {expected:?}"
    );
}

#[test]
fn branches_report_tracking_and_the_default_branch() {
    let fixture = Fixture::with_remote();
    fixture.git(&["checkout", "-q", "-b", "feat/a", "--track", "origin/main"]);
    fixture.commit("a.txt", "a\n", "ahead");
    fixture.git(&["branch", "orphan", "--track", "main"]);
    fixture.git(&["config", "branch.orphan.merge", "refs/heads/missing"]);

    let list = fixture.repo.branches().unwrap();
    assert_eq!(list.current.as_deref(), Some("feat/a"));
    assert_eq!(list.default_branch.as_deref(), Some("main"));
    let find = |name: &str| {
        list.branches
            .iter()
            .find(|branch| branch.name == name)
            .unwrap()
    };
    let current = find("feat/a");
    assert!(current.current);
    assert_eq!(current.upstream.as_deref(), Some("origin/main"));
    assert_eq!((current.ahead, current.behind), (1, 0));
    assert_eq!(find("origin/main").kind, BranchKind::Remote);
    assert!(find("orphan").upstream_gone);
    assert_eq!(list.remotes[0].name, "origin");
}

#[test]
fn branches_handle_detached_and_unborn_heads() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.repo.branches().unwrap().current.as_deref(),
        Some("main")
    );
    fixture.commit("a.txt", "a\n", "first");
    fixture.git(&["checkout", "-q", "--detach"]);
    let list = fixture.repo.branches().unwrap();
    assert_eq!(list.current, None);
    assert_eq!(list.default_branch.as_deref(), Some("main"));
}

#[test]
fn branches_are_created_renamed_and_deleted() {
    let fixture = Fixture::new();
    let first = fixture.commit("a.txt", "a\n", "first");
    fixture.commit("a.txt", "b\n", "second");
    fixture
        .repo
        .create_branch("from-first", Some(&first))
        .unwrap();
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), first);
    fixture.repo.rename_branch("from-first", "renamed").unwrap();
    assert_fails(
        fixture.repo.delete_branch("renamed", true),
        "current branch",
    );
    fixture.repo.checkout_branch("main").unwrap();

    fixture.git(&["branch", "other"]);
    let results = fixture
        .repo
        .delete_branches(&strings(&["main", "renamed", "missing", "other"]), false);
    let succeeded: Vec<bool> = results
        .unwrap()
        .iter()
        .map(|item| item.result.is_ok())
        .collect();
    assert_eq!(succeeded, [false, true, false, true]);

    for name in ["", "-x", "a b", "a..b", "@{-1}", "a\nb"] {
        assert_fails(
            fixture.repo.create_branch(name, None),
            "Invalid branch name",
        );
    }
    assert_fails(
        fixture.repo.checkout_branch("a.txt"),
        "Local branch not found",
    );
}

#[test]
fn a_branch_named_like_a_file_is_still_a_branch() {
    let fixture = Fixture::new();
    fixture.commit("docs", "a\n", "first");
    fixture.git(&["branch", "docs"]);
    fixture.repo.checkout_branch("docs").unwrap();
    assert_eq!(fixture.git(&["branch", "--show-current"]), "docs");
}

#[test]
fn remote_branches_are_checked_out_with_tracking() {
    let fixture = Fixture::with_remote();
    fixture.git(&["push", "-q", "origin", "main:feat/deep/name"]);
    let local = fixture
        .repo
        .checkout_tracking_branch("origin/feat/deep/name")
        .unwrap();
    assert_eq!(local, "feat/deep/name");
    assert_eq!(
        fixture.git(&["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/feat/deep/name"
    );
    fixture.repo.checkout_branch("main").unwrap();
    fixture
        .repo
        .checkout_tracking_branch("origin/feat/deep/name")
        .unwrap();
    assert_fails(
        fixture.repo.checkout_tracking_branch("origin/none"),
        "not found",
    );
    assert_fails(
        fixture.repo.checkout_tracking_branch("origin"),
        "Invalid remote branch",
    );
}

#[test]
fn fast_forward_never_loses_commits() {
    let fixture = Fixture::with_remote();
    fixture.git(&["checkout", "-q", "-b", "work"]);
    let colleague = fixture.colleague();
    std::fs::write(colleague.join("new.txt"), "new\n").unwrap();
    let tip = commit_all(&colleague, "remote work");
    git(&colleague, &["push", "-q"]);

    let result = fixture
        .repo
        .fast_forward_branch("origin", "main", "main")
        .unwrap();
    assert!(result.updated());
    assert_eq!(fixture.git(&["rev-parse", "main"]), tip);
    assert!(
        !fixture
            .repo
            .fast_forward_branch("origin", "main", "main")
            .unwrap()
            .updated()
    );

    assert_fails(
        fixture.repo.fast_forward_branch("origin", "main", "work"),
        "is the current branch",
    );
    fixture.git(&["branch", "-f", "main", "work"]);
    fixture.git(&["checkout", "-q", "main"]);
    let own = fixture.commit("own.txt", "own\n", "local work");
    fixture.git(&["checkout", "-q", "work"]);
    assert_fails(
        fixture.repo.fast_forward_branch("origin", "main", "main"),
        "Cannot fast-forward",
    );
    assert_eq!(fixture.git(&["rev-parse", "main"]), own);
}

#[test]
fn push_fetch_and_pull_talk_to_the_remote() {
    let fixture = Fixture::with_remote();
    let colleague = fixture.colleague();
    fixture.repo.create_branch("topic", None).unwrap();
    fixture.repo.push("origin", Some("topic"), true).unwrap();
    git(&colleague, &["fetch", "-q"]);
    git(&colleague, &["rev-parse", "origin/topic"]);

    fixture.repo.checkout_branch("main").unwrap();
    std::fs::write(colleague.join("theirs.txt"), "theirs\n").unwrap();
    commit_all(&colleague, "theirs");
    git(&colleague, &["push", "-q"]);
    git(&colleague, &["push", "-q", "origin", "--delete", "topic"]);
    fixture.commit("ours.txt", "ours\n", "ours");
    // Diverged, and the user never chose between merge and rebase.
    fixture.repo.pull("origin", None).unwrap();
    assert_eq!(fixture.read("theirs.txt"), "theirs\n");
    assert_eq!(
        fixture.git(&["rev-list", "--count", "--merges", "HEAD"]),
        "1"
    );

    fixture.repo.fetch("origin").unwrap();
    let names: Vec<_> = fixture
        .repo
        .branches()
        .unwrap()
        .branches
        .into_iter()
        .map(|branch| branch.name)
        .collect();
    assert!(
        !names.contains(&"origin/topic".to_owned()),
        "pruned: {names:?}"
    );
    assert_fails(fixture.repo.fetch("missing"), "Remote not found");
    assert_fails(
        fixture.repo.push("--force", None, false),
        "Remote not found",
    );
}

#[test]
fn a_configured_pull_strategy_is_respected() {
    let fixture = Fixture::with_remote();
    let colleague = fixture.colleague();
    std::fs::write(colleague.join("theirs.txt"), "theirs\n").unwrap();
    commit_all(&colleague, "theirs");
    git(&colleague, &["push", "-q"]);
    fixture.commit("ours.txt", "ours\n", "ours");
    fixture.git(&["config", "branch.main.rebase", "true"]);
    fixture.repo.pull("origin", None).unwrap();
    assert_eq!(
        fixture.git(&["rev-list", "--count", "--merges", "HEAD"]),
        "0"
    );
}

#[test]
fn remotes_are_edited_and_recognized() {
    let fixture = Fixture::new();
    fixture
        .repo
        .add_remote("origin", " https://github.com/me/app.git ")
        .unwrap();
    fixture.repo.rename_remote("origin", "upstream").unwrap();
    fixture
        .repo
        .set_remote_url("upstream", "git@github.com:me/other.git")
        .unwrap();
    let remotes = fixture.repo.remotes().unwrap();
    assert_eq!(remotes[0].name, "upstream");
    assert_eq!(remotes[0].hosted.as_ref().unwrap().repository, "other");
    fixture.repo.remove_remote("upstream").unwrap();
    assert!(fixture.repo.remotes().unwrap().is_empty());
    assert_fails(
        fixture.repo.add_remote("-x", "https://a.b/c/d"),
        "Invalid remote name",
    );
    assert_fails(
        fixture.repo.add_remote("x", "--upload-pack=evil"),
        "Invalid remote URL",
    );
}

#[test]
fn files_are_staged_unstaged_and_discarded() {
    let fixture = Fixture::new();
    fixture.commit("tracked file.txt", "one\n", "first");
    fixture.write("tracked file.txt", "two\n");
    fixture.write("dir/nuovo è.txt", "new\n");
    let paths = strings(&["tracked file.txt", "dir/nuovo è.txt"]);

    let tree = fixture.repo.working_tree().unwrap();
    assert_eq!((tree.staged().count(), tree.unstaged().count()), (0, 2));
    let staged = fixture.repo.stage(&tree.snapshot, &paths).unwrap();
    assert_eq!((staged.staged().count(), staged.unstaged().count()), (2, 0));
    assert_fails(
        fixture.repo.unstage(&tree.snapshot, &paths),
        "Working tree changed",
    );

    let unstaged = fixture.repo.unstage(&staged.snapshot, &paths).unwrap();
    assert_eq!(unstaged.staged().count(), 0);
    let clean = fixture.repo.discard(&unstaged.snapshot, &paths).unwrap();
    assert!(clean.files.is_empty());
    assert_eq!(fixture.read("tracked file.txt"), "one\n");
    assert!(!fixture.path.join("dir/nuovo è.txt").exists());
}

#[test]
fn the_snapshot_notices_edits_with_the_same_status() {
    let fixture = Fixture::new();
    fixture.commit("a.txt", "one\n", "first");
    fixture.write("a.txt", "two\n");
    let tree = fixture.repo.working_tree().unwrap();
    assert_eq!(tree.snapshot, fixture.repo.working_tree().unwrap().snapshot);
    fixture.write("a.txt", "three\n");
    assert_fails(
        fixture.repo.discard(&tree.snapshot, &strings(&["a.txt"])),
        "Working tree changed",
    );
    assert_eq!(fixture.read("a.txt"), "three\n");
}

#[test]
fn the_first_commit_can_be_unstaged() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "a\n");
    let tree = fixture.repo.working_tree().unwrap();
    let staged = fixture
        .repo
        .stage(&tree.snapshot, &strings(&["a.txt"]))
        .unwrap();
    let tree = fixture
        .repo
        .unstage(&staged.snapshot, &strings(&["a.txt"]))
        .unwrap();
    assert!(tree.files[0].untracked());
    assert_eq!(fixture.read("a.txt"), "a\n");
}

#[test]
fn paths_outside_the_repository_are_refused() {
    let fixture = Fixture::new();
    fixture.commit("a.txt", "a\n", "first");
    std::fs::write(fixture.root.path().join("secret"), "secret").unwrap();
    let tree = fixture.repo.working_tree().unwrap();
    for path in ["../secret", "/etc/passwd", "a/../../secret"] {
        assert!(
            fixture
                .repo
                .discard(&tree.snapshot, &strings(&[path]))
                .is_err(),
            "{path}"
        );
        assert!(
            fixture.repo.working_diff(path, Side::Unstaged).is_err(),
            "{path}"
        );
    }
    assert!(fixture.root.path().join("secret").exists());
}

#[test]
fn a_nested_repository_is_never_deleted() {
    let fixture = Fixture::new();
    fixture.commit("a.txt", "a\n", "first");
    git(&fixture.path, &["init", "-q", "nested"]);
    fixture.write("nested/work.txt", "work\n");
    let tree = fixture.repo.working_tree().unwrap();
    assert_eq!(tree.files[0].path, "nested");
    assert_fails(
        fixture.repo.discard(&tree.snapshot, &strings(&["nested"])),
        "another Git repository",
    );
    assert_eq!(fixture.read("nested/work.txt"), "work\n");
}

#[cfg(unix)]
#[test]
fn a_file_named_like_a_pattern_or_a_link_matches_only_itself() {
    let fixture = Fixture::new();
    fixture.commit("keep.txt", "one\n", "first");
    fixture.write("keep.txt", "changed\n");
    fixture.write(":(glob)*", "odd\n");
    fixture.write("*", "star\n");
    std::os::unix::fs::symlink(fixture.root.path(), fixture.path.join("link")).unwrap();
    let paths = strings(&[":(glob)*", "*", "link"]);
    let tree = fixture.repo.working_tree().unwrap();
    let tree = fixture.repo.stage(&tree.snapshot, &paths).unwrap();
    let staged: HashSet<_> = tree.staged().map(|file| file.path.clone()).collect();
    assert_eq!(staged, paths.iter().cloned().collect());
    let tree = fixture.repo.unstage(&tree.snapshot, &paths).unwrap();
    fixture.repo.discard(&tree.snapshot, &paths).unwrap();
    assert_eq!(fixture.read("keep.txt"), "changed\n");
    assert!(
        fixture.root.path().exists(),
        "the link is deleted, not its target"
    );
    assert!(!fixture.path.join("link").exists());
}

#[test]
fn single_hunks_are_staged_and_unstaged() {
    let fixture = Fixture::new();
    // Settings that change the text of a diff must not break the patch.
    fixture.git(&["config", "diff.noprefix", "true"]);
    fixture.git(&["config", "color.ui", "always"]);
    let lines: Vec<String> = (1..=30).map(|line| format!("line {line}\n")).collect();
    fixture.commit("a.txt", &lines.concat(), "first");
    let mut edited = lines.clone();
    edited[1] = "changed 2\n".into();
    edited[27] = "changed 28\n".into();
    fixture.write("a.txt", &edited.concat());

    let hunks = |side| match fixture.repo.working_diff("a.txt", side).unwrap() {
        WorkingFileDiff::Patch(patch) => patch.hunks,
        WorkingFileDiff::MatchesIndex => Vec::new(),
    };
    let tree = fixture.repo.working_tree().unwrap();
    let all = hunks(Side::Unstaged);
    assert_eq!(all.len(), 2);
    let tree = fixture
        .repo
        .stage_hunks(&tree.snapshot, "a.txt", &[all[1].id.clone()])
        .unwrap();
    let staged = hunks(Side::Staged);
    assert_eq!(staged.len(), 1);
    assert!(staged[0].raw.contains("+changed 28"));
    assert_eq!(hunks(Side::Unstaged).len(), 1);

    assert_fails(
        fixture
            .repo
            .stage_hunks(&tree.snapshot, "a.txt", &["0".repeat(64)]),
        "Working tree changed",
    );
    fixture
        .repo
        .unstage_hunks(&tree.snapshot, "a.txt", &[staged[0].id.clone()])
        .unwrap();
    assert_eq!(
        (hunks(Side::Staged).len(), hunks(Side::Unstaged).len()),
        (0, 2)
    );
}

#[test]
fn an_untracked_file_is_shown_as_an_addition() {
    let fixture = Fixture::new();
    fixture.commit("a.txt", "a\n", "first");
    fixture.write("new file.txt", "one\ntwo\n");
    std::fs::write(fixture.path.join("image.bin"), [0u8, 1, 2, 255]).unwrap();
    let WorkingFileDiff::Patch(patch) = fixture
        .repo
        .working_diff("new file.txt", Side::Unstaged)
        .unwrap()
    else {
        panic!("expected a patch")
    };
    assert_eq!(patch.hunks[0].lines.len(), 2);
    let WorkingFileDiff::Patch(patch) = fixture
        .repo
        .working_diff("image.bin", Side::Unstaged)
        .unwrap()
    else {
        panic!("expected a patch")
    };
    assert!(patch.binary);
}

#[test]
fn commits_need_staged_changes_and_follow_the_options() {
    let fixture = Fixture::new();
    let commit = |options| fixture.repo.commit(&options);
    let first = CommitOptions {
        summary: "first",
        ..Default::default()
    };
    assert_fails(commit(first.clone()), "no staged changes");
    fixture.write("a.txt", "a\n");
    fixture.git(&["add", "-A"]);
    let hash = commit(CommitOptions {
        body: "# not a comment\nbody",
        signoff: true,
        author: Some(("Ada", "ada@example.test")),
        ..first.clone()
    })
    .unwrap();
    let detail = fixture.repo.commit_detail(&hash).unwrap();
    assert_eq!(
        (detail.subject.as_str(), detail.author_name.as_str()),
        ("first", "Ada")
    );
    assert!(detail.body.starts_with("# not a comment\nbody"));
    assert!(detail.body.contains("Signed-off-by: GitTree Tests"));

    let amended = commit(CommitOptions {
        summary: "amended",
        amend: true,
        ..Default::default()
    });
    assert_ne!(amended.unwrap(), hash);
    assert_eq!(fixture.git(&["rev-list", "--count", "HEAD"]), "1");
    assert_fails(
        commit(CommitOptions {
            summary: "two\nlines",
            ..first.clone()
        }),
        "commit summary",
    );
    let bad_author = CommitOptions {
        author: Some(("Ada", "nobody")),
        amend: true,
        ..first
    };
    assert_fails(commit(bad_author), "Invalid Git email");
}

#[test]
fn the_local_identity_wins_and_can_be_changed() {
    let fixture = Fixture::new();
    fixture
        .repo
        .set_identity(" Ada ", "ada@example.test", IdentityScope::Local)
        .unwrap();
    fixture.git(&["config", "user.signingkey", "KEY"]);
    let identity = fixture.repo.identity().unwrap();
    assert_eq!(identity.name, Some(("Ada".into(), IdentityScope::Local)));
    assert!(identity.is_configured() && identity.signing.available());
    assert!(!identity.signing.enabled_by_default);
    assert_fails(
        fixture
            .repo
            .set_identity("a\nb", "a@b", IdentityScope::Local),
        "Invalid Git name",
    );
}

#[test]
fn graph_pages_cover_the_history_once() {
    let fixture = Fixture::new();
    for number in 0..25 {
        fixture.commit("a.txt", &format!("{number}\n"), &format!("commit {number}"));
    }
    let first = fixture.repo.graph_page(0, 10, None).unwrap();
    assert!(first.has_more && first.refs.is_some());
    assert_eq!(first.commits[0].subject, "commit 24");
    assert_eq!(first.commits[0].parents, [first.commits[1].hash.clone()]);

    // A commit made between two pages does not shift the later ones.
    fixture.commit("a.txt", "late\n", "late");
    let mut seen: Vec<String> = first
        .commits
        .iter()
        .map(|commit| commit.subject.clone())
        .collect();
    let mut offset = first.next_offset;
    let mut token = first.snapshot.clone();
    loop {
        let page = fixture.repo.graph_page(offset, 10, Some(&token)).unwrap();
        if page.snapshot != token {
            // The refs moved, and the page says so with its new id and refs.
            assert!(page.refs.is_some());
            (offset, token) = (0, page.snapshot);
            seen.clear();
            continue;
        }
        seen.extend(page.commits.iter().map(|commit| commit.subject.clone()));
        offset = page.next_offset;
        if !page.has_more {
            break;
        }
    }
    let expected: Vec<String> = std::iter::once("late".to_owned())
        .chain((0..25).rev().map(|number| format!("commit {number}")))
        .collect();
    assert_eq!(seen, expected);
    let unchanged = fixture.repo.graph_page(0, 10, Some(&token)).unwrap();
    assert!(unchanged.refs.is_none());
}

#[test]
fn the_graph_has_labels_and_leaves_out_the_stash() {
    let fixture = Fixture::with_remote();
    fixture.git(&["tag", "-a", "v1", "-m", "one"]);
    fixture.write("base.txt", "stashed\n");
    fixture.git(&["stash", "-q"]);
    let page = fixture.repo.graph_page(0, 10, None).unwrap();
    assert_eq!(page.commits.len(), 1);
    let refs = page.refs.unwrap();
    let kinds: HashSet<_> = refs
        .iter()
        .map(|item| (item.name.as_str(), item.kind))
        .collect();
    let expected = [
        ("main", RefKind::Branch),
        ("origin/main", RefKind::Remote),
        ("v1", RefKind::Tag),
        ("HEAD", RefKind::Head),
    ];
    assert_eq!(kinds, expected.into_iter().collect());
    assert!(
        refs.iter().all(|item| item.commit == page.commits[0].hash),
        "tags are peeled"
    );
}

#[test]
fn an_empty_repository_has_an_empty_graph() {
    let page = Fixture::new().repo.graph_page(0, 10, None).unwrap();
    assert!(page.commits.is_empty() && !page.has_more);
}

#[test]
fn commit_details_cover_root_and_merge_commits() {
    let fixture = Fixture::with_conflict();
    let root = fixture.git(&["rev-list", "--max-parents=0", "HEAD"]);
    let detail = fixture.repo.commit_detail(&root).unwrap();
    assert!(detail.parents.is_empty() && detail.body.is_empty());
    assert!(
        detail
            .diff
            .text
            .starts_with("diff --git a/file.txt b/file.txt\nnew file mode")
    );

    fixture.git(&["merge", "-q", "-s", "ours", "--no-edit", "topic"]);
    let merge = fixture.repo.commit_detail("HEAD").unwrap();
    assert_eq!(merge.parents.len(), 2);
    assert!(
        merge.diff.text.is_empty(),
        "nothing changed against the first parent"
    );
    assert!(fixture.repo.commit_detail("--all").is_err());
}

#[test]
fn branches_and_commits_are_compared() {
    let fixture = Fixture::with_conflict();
    fixture.git(&["checkout", "-q", "topic"]);
    fixture.git(&["mv", "file.txt", "moved.txt"]);
    commit_all(&fixture.path, "move");
    let comparison = fixture.repo.compare_branches("main", "topic", 1).unwrap();
    assert_eq!((comparison.commits.len(), comparison.total_commits), (1, 2));
    assert!(comparison.diff.text.contains("+topic") && !comparison.diff.truncated);

    let commits = fixture.repo.compare_commits("topic~1", "topic").unwrap();
    assert_eq!(commits.files.len(), 1);
    assert_eq!(
        (commits.files[0].status, commits.files[0].path.as_str()),
        ('R', "moved.txt")
    );
    let patch = fixture
        .repo
        .commit_file_diff("topic~2", "topic~1", "file.txt")
        .unwrap();
    assert_eq!(patch.hunks.len(), 1);
}

#[test]
fn a_merge_conflict_is_resolved_and_continued() {
    let fixture = Fixture::with_conflict();
    assert_eq!(
        fixture.repo.preview_merge("topic").unwrap().conflicts,
        ["file.txt"]
    );
    assert!(
        fixture
            .repo
            .merge("topic", MergeStrategy::FastForward)
            .is_err()
    );
    let state = fixture.repo.operation_state().unwrap().unwrap();
    assert_eq!(
        (state.kind, state.conflicts.len()),
        (OperationKind::Merge, 1)
    );
    assert_fails(fixture.repo.create_branch("x", None), "pending merge");
    assert_fails(fixture.repo.continue_operation(), "Resolve all conflicts");

    let conflict = fixture.repo.read_conflict("file.txt").unwrap();
    assert_eq!(conflict.blocks.len(), 1);
    assert_eq!(conflict.current.as_deref(), Some("one\nmain\nthree\n"));
    let resolve = |snapshot: &str, content: &str| {
        fixture
            .repo
            .resolve_conflict("file.txt", snapshot, Resolution::Manual(content))
    };
    assert_fails(
        resolve(&conflict.snapshot, &conflict.result),
        "unresolved conflict markers",
    );
    assert_fails(resolve("other", "x"), "changed externally");
    let state = resolve(&conflict.snapshot, "one\nboth\nthree\n")
        .unwrap()
        .unwrap();
    assert!(state.can_continue());
    assert_eq!(fixture.repo.continue_operation().unwrap(), None);
    assert_eq!(
        fixture.git(&["rev-list", "--count", "--merges", "HEAD"]),
        "1"
    );
    assert_eq!(fixture.read("file.txt"), "one\nboth\nthree\n");
}

#[test]
fn a_side_that_deleted_the_file_can_be_chosen() {
    for (resolution, exists) in [(Resolution::Current, true), (Resolution::Incoming, false)] {
        let fixture = Fixture::new();
        fixture.commit("file.txt", "base\n", "base");
        fixture.git(&["checkout", "-q", "-b", "topic"]);
        fixture.git(&["rm", "-q", "file.txt"]);
        git(&fixture.path, &["commit", "-q", "-m", "delete"]);
        fixture.git(&["checkout", "-q", "main"]);
        fixture.commit("file.txt", "edited\n", "edit");
        assert!(
            fixture
                .repo
                .merge("topic", MergeStrategy::FastForward)
                .is_err()
        );
        let conflict = fixture.repo.read_conflict("file.txt").unwrap();
        assert!(conflict.incoming.is_none() && conflict.current.is_some());
        let state = fixture
            .repo
            .resolve_conflict("file.txt", &conflict.snapshot, resolution)
            .unwrap();
        assert!(state.unwrap().can_continue());
        assert_eq!(fixture.path.join("file.txt").exists(), exists);
    }
}

#[test]
fn an_operation_can_be_aborted_or_skipped() {
    let fixture = Fixture::with_conflict();
    let before = fixture.git(&["rev-parse", "HEAD"]);
    assert!(
        fixture
            .repo
            .merge("topic", MergeStrategy::FastForward)
            .is_err()
    );
    assert_fails(fixture.repo.skip_operation(), "Only rebase and cherry-pick");
    assert_eq!(fixture.repo.abort_operation().unwrap(), None);
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), before);

    assert!(fixture.repo.rebase_onto_branch("topic").is_err());
    assert_eq!(
        fixture.repo.operation_state().unwrap().unwrap().kind,
        OperationKind::Rebase
    );
    assert_eq!(fixture.repo.skip_operation().unwrap(), None);
    assert_eq!(
        fixture.git(&["rev-parse", "HEAD"]),
        fixture.git(&["rev-parse", "topic"])
    );
    assert_fails(fixture.repo.abort_operation(), "No Git operation");
}

#[test]
fn a_merge_does_not_overwrite_local_changes() {
    let fixture = Fixture::new();
    fixture.commit("a.txt", "a\n", "first");
    fixture.git(&["checkout", "-q", "-b", "topic"]);
    fixture.commit("b.txt", "b\n", "topic");
    fixture.git(&["checkout", "-q", "main"]);
    let preview = fixture.repo.preview_merge("topic").unwrap();
    assert_eq!(preview.can_fast_forward, Some(true));
    assert_eq!(preview.changed_files, ["b.txt"]);

    fixture.write("b.txt", "mine\n");
    assert_fails(
        fixture.repo.merge("topic", MergeStrategy::FastForward),
        "local changes in: b.txt",
    );
    std::fs::remove_file(fixture.path.join("b.txt")).unwrap();
    fixture.write("a.txt", "unrelated\n");
    fixture.git(&["add", "a.txt"]);
    assert_fails(
        fixture.repo.merge("topic", MergeStrategy::NoFastForward),
        "local changes in: a.txt",
    );
    fixture.git(&["reset", "-q", "a.txt"]);
    fixture
        .repo
        .merge("topic", MergeStrategy::NoFastForward)
        .unwrap();
    assert_eq!(
        fixture.git(&["rev-list", "--count", "--merges", "HEAD"]),
        "1"
    );
    assert_eq!(fixture.read("a.txt"), "unrelated\n");
}

#[test]
fn commits_are_cherry_picked_parents_first() {
    let fixture = Fixture::new();
    fixture.commit("base.txt", "base\n", "base");
    fixture.git(&["checkout", "-q", "-b", "topic"]);
    let one = fixture.commit("a.txt", "one\n", "one");
    let two = fixture.commit("a.txt", "two\n", "two");
    fixture.git(&["checkout", "-q", "main"]);

    let selection = [two[..10].to_owned(), one.clone(), two.clone()];
    let preview = fixture
        .repo
        .preview_commit_action(CommitAction::CherryPick, &selection)
        .unwrap();
    let order: Vec<_> = preview
        .commits
        .iter()
        .map(|commit| commit.hash.clone())
        .collect();
    assert_eq!(order, [one.clone(), two]);
    assert_eq!(
        (preview.files, preview.blocker),
        (strings(&["a.txt"]), None)
    );
    fixture.repo.cherry_pick(&selection).unwrap();
    assert_eq!(fixture.read("a.txt"), "two\n");
    assert_eq!(fixture.git(&["rev-list", "--count", "HEAD"]), "3");

    fixture.write("base.txt", "dirty\n");
    assert_fails(fixture.repo.cherry_pick(&[one]), "must be clean");
    assert_fails(
        fixture.repo.cherry_pick(&strings(&["--abort"])),
        "Invalid commit hash",
    );
}

#[test]
fn a_rebase_is_checked_before_it_starts() {
    let fixture = Fixture::new();
    let base = fixture.commit("base.txt", "base\n", "base");
    fixture.git(&["checkout", "-q", "-b", "topic"]);
    let own = fixture.commit("own.txt", "own\n", "own");
    fixture.git(&["checkout", "-q", "main"]);
    let target = fixture.commit("main.txt", "main\n", "main");
    fixture.git(&["checkout", "-q", "topic"]);

    let preview = |hash: &str| {
        fixture
            .repo
            .preview_commit_action(CommitAction::Rebase, &[hash.to_owned()])
            .unwrap()
    };
    assert_eq!(
        preview(&base).blocker,
        Some(ActionBlocker::TargetIsAncestor)
    );
    assert_eq!(preview(&own).blocker, Some(ActionBlocker::AlreadyAtTarget));
    let plan = preview(&target);
    assert_eq!(
        (plan.commits.len(), plan.files.as_slice()),
        (1, &strings(&["own.txt"])[..])
    );
    fixture.repo.rebase_onto_commit(&target).unwrap();
    assert_eq!(fixture.git(&["rev-parse", "HEAD~1"]), target);
}

#[test]
fn tags_are_managed_locally_and_on_the_remote() {
    let fixture = Fixture::with_remote();
    let head = fixture.git(&["rev-parse", "HEAD"]);
    fixture.repo.create_tag("light", &head, "").unwrap();
    fixture.repo.create_tag("v1.0", &head, "Release").unwrap();
    assert_fails(fixture.repo.create_tag("v1.0", &head, ""), "already exists");
    let tags = fixture.repo.tags().unwrap();
    assert!(tags.iter().all(|tag| tag.commit == head));
    assert_eq!(tags.iter().filter(|tag| tag.annotated).count(), 1);
    fixture.repo.push_tags("origin").unwrap();
    fixture.repo.delete_remote_tag("origin", "v1.0").unwrap();
    assert_eq!(git(Path::new(&fixture.remote()), &["tag"]), "light");
    fixture.repo.delete_tag("light").unwrap();
    assert_fails(fixture.repo.delete_tag("light"), "Tag not found");
}

#[test]
fn stashes_keep_untracked_files() {
    let fixture = Fixture::new();
    fixture.commit("a.txt", "a\n", "first");
    fixture.write("new.txt", "new\n");
    fixture.repo.stash(Some("my work")).unwrap();
    assert!(!fixture.path.join("new.txt").exists());
    let stashes = fixture.repo.stashes().unwrap();
    assert_eq!(
        (stashes.len(), stashes[0].message.as_str()),
        (1, "On main: my work")
    );
    fixture.repo.stash_apply(0).unwrap();
    std::fs::remove_file(fixture.path.join("new.txt")).unwrap();
    fixture.repo.stash_pop(0).unwrap();
    assert_eq!(fixture.read("new.txt"), "new\n");
    assert!(fixture.repo.stash_drop(0).is_err());
}

#[test]
fn worktrees_share_the_repository() {
    let fixture = Fixture::new();
    fixture.commit("a.txt", "a\n", "first");
    let directory = fixture.root.path().join("linked tree");
    let request = WorktreeRequest {
        directory: &directory,
        branch: "linked",
        new_branch_from: Some("HEAD"),
    };
    fixture.repo.create_worktree(&request).unwrap();
    std::fs::write(directory.join("b.txt"), "b\n").unwrap();
    fixture.repo.lock_worktree(&directory, "in use").unwrap();
    let list = fixture.repo.worktrees().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(
        (list[1].branch.as_deref(), list[1].locked.as_deref()),
        (Some("linked"), Some("in use"))
    );
    assert_eq!(list[1].status.unwrap().changes, 1);

    fixture.repo.unlock_worktree(&directory).unwrap();
    assert!(
        fixture.repo.remove_worktree(&directory).is_err(),
        "it has changes"
    );
    std::fs::remove_file(directory.join("b.txt")).unwrap();
    fixture.repo.remove_worktree(&directory).unwrap();
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 1);
    assert_fails(
        fixture.repo.remove_worktree(Path::new("relative")),
        "Invalid worktree directory",
    );
}

#[test]
fn files_are_read_from_and_restored_to_older_versions() {
    let fixture = Fixture::new();
    let first = fixture.commit("dir/a è.txt", "one\n", "first");
    fixture.commit("dir/a è.txt", "one\ntwo\n", "second");
    assert_eq!(fixture.repo.file_tree("HEAD").unwrap(), ["dir/a è.txt"]);
    let blame = fixture.repo.blame("dir/a è.txt", "HEAD").unwrap();
    let summaries: Vec<_> = blame
        .iter()
        .map(|row| (row.summary.as_str(), row.text.as_str()))
        .collect();
    assert_eq!(summaries, [("first", "one"), ("second", "two")]);
    fixture.repo.restore_file(&first, "dir/a è.txt").unwrap();
    assert_eq!(fixture.read("dir/a è.txt"), "one\n");
    let reflog = fixture.repo.reflog(10).unwrap();
    assert_eq!((reflog.len(), reflog[0].selector.as_str()), (2, "HEAD@{0}"));
    assert_eq!(fixture.repo.log(None, 1).unwrap()[0].subject, "second");
}

#[test]
fn a_pull_request_from_a_fork_is_checked_out() {
    let fixture = Fixture::with_remote();
    let colleague = fixture.colleague();
    std::fs::write(colleague.join("pr.txt"), "pr\n").unwrap();
    let head = commit_all(&colleague, "from a fork");
    git(
        &colleague,
        &["push", "-q", "origin", "HEAD:refs/pull/7/head"],
    );
    let source = PullRequestSource {
        provider: gittree_core::remote_url::Provider::GitHub,
        remote: "origin",
        number: 7,
        source_branch: "their-feature",
        local_branch: None,
        head: Some(&head),
    };
    let plan = fixture.repo.preview_pull_request_checkout(&source).unwrap();
    assert!(plan.allowed() && !plan.tracks_remote);
    let other = "0".repeat(40);
    let wrong = PullRequestSource {
        head: Some(&other),
        ..source.clone()
    };
    assert_fails(
        fixture.repo.checkout_pull_request(&wrong),
        "does not match the provider",
    );
    assert_eq!(
        fixture.repo.checkout_pull_request(&source).unwrap(),
        "their-feature"
    );
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), head);
    assert_fails(
        fixture.repo.checkout_pull_request(&source),
        "already exists",
    );
}

#[test]
fn only_the_top_directory_is_a_repository() {
    let fixture = Fixture::new();
    fixture.commit("dir/a.txt", "a\n", "first");
    assert!(is_repository_root(&fixture.path));
    assert!(!is_repository_root(&fixture.path.join("dir")));
    assert!(!is_repository_root(fixture.root.path()));
    assert!(!is_repository_root(Path::new("relative")));
}

#[test]
fn a_rejecting_hook_keeps_the_staged_changes() {
    let fixture = Fixture::new();
    let hook = fixture.path.join(".git/hooks/commit-msg");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho 'message refused' >&2\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    fixture.git(&["config", "core.hooksPath", ".git/hooks"]);
    fixture.write("a.txt", "a\n");
    fixture.git(&["add", "-A"]);
    let options = CommitOptions {
        summary: "first",
        ..Default::default()
    };
    assert_fails(fixture.repo.commit(&options), "message refused");
    assert_eq!(fixture.repo.working_tree().unwrap().staged().count(), 1);
}

#[test]
fn large_selections_do_not_depend_on_the_command_line_limit() {
    let fixture = Fixture::new();
    let name = |number: usize| format!("{}/{number}.txt", "long directory name ".repeat(5).trim());
    let paths: Vec<String> = (0..3000).map(name).collect();
    for path in &paths {
        fixture.write(path, "x\n");
    }
    let tree = fixture.repo.working_tree().unwrap();
    let tree = fixture.repo.stage(&tree.snapshot, &paths).unwrap();
    assert_eq!(tree.staged().count(), paths.len());
    let tree = fixture.repo.unstage(&tree.snapshot, &paths).unwrap();
    assert!(
        fixture
            .repo
            .discard(&tree.snapshot, &paths)
            .unwrap()
            .files
            .is_empty()
    );
}

#[test]
fn renames_keep_the_old_path() {
    let fixture = Fixture::new();
    fixture.commit("old name.txt", "content\nthat is\nlong enough\n", "first");
    fixture.git(&["mv", "old name.txt", "new name.txt"]);
    let tree = fixture.repo.working_tree().unwrap();
    assert_eq!(tree.files.len(), 1);
    assert_eq!(
        (tree.files[0].index, tree.files[0].path.as_str()),
        ('R', "new name.txt")
    );
    assert_eq!(tree.files[0].old_path.as_deref(), Some("old name.txt"));
}

#[test]
fn an_only_fast_forward_pull_still_refuses_diverged_branches() {
    let fixture = Fixture::with_remote();
    let colleague = fixture.colleague();
    std::fs::write(colleague.join("theirs.txt"), "theirs\n").unwrap();
    commit_all(&colleague, "theirs");
    git(&colleague, &["push", "-q"]);
    let own = fixture.commit("ours.txt", "ours\n", "ours");
    fixture.git(&["config", "pull.ff", "only"]);
    assert!(fixture.repo.pull("origin", None).is_err());
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), own);
}

#[test]
fn a_linked_worktree_sees_only_its_own_operation() {
    let fixture = Fixture::with_conflict();
    let directory = fixture.root.path().join("linked");
    let request = WorktreeRequest {
        directory: &directory,
        branch: "linked",
        new_branch_from: Some("main"),
    };
    fixture.repo.create_worktree(&request).unwrap();
    let linked = Repository::new(&directory);
    assert_eq!(linked.operation_state().unwrap(), None);
    assert!(linked.merge("topic", MergeStrategy::FastForward).is_err());
    assert_eq!(
        linked.operation_state().unwrap().unwrap().kind,
        OperationKind::Merge
    );
    assert_eq!(fixture.repo.operation_state().unwrap(), None);
}

#[test]
fn a_rebase_conflict_continues_with_the_replayed_commit() {
    let fixture = Fixture::with_conflict();
    assert!(fixture.repo.rebase_onto_branch("topic").is_err());
    let conflict = fixture.repo.read_conflict("file.txt").unwrap();
    // During a rebase Git calls "ours" the branch the commits move onto.
    assert_eq!(conflict.current.as_deref(), Some("one\ntopic\nthree\n"));
    assert_eq!(conflict.incoming.as_deref(), Some("one\nmain\nthree\n"));
    fixture
        .repo
        .resolve_conflict("file.txt", &conflict.snapshot, Resolution::Incoming)
        .unwrap();
    assert_eq!(fixture.repo.continue_operation().unwrap(), None);
    assert_eq!(fixture.git(&["log", "-1", "--format=%s"]), "main");
    assert_eq!(
        fixture.git(&["rev-parse", "HEAD~1"]),
        fixture.git(&["rev-parse", "topic"])
    );
}

#[test]
fn submodules_are_listed_and_initialized() {
    let fixture = Fixture::with_remote();
    let submodule = ["-c", "protocol.file.allow=always", "submodule"];
    let remote = fixture.remote();
    fixture.git(&[&submodule[..], &["add", "-q", &remote, "libs/my lib"]].concat());
    commit_all(&fixture.path, "add submodule");
    let list = fixture.repo.submodules().unwrap();
    assert_eq!(
        (list[0].path.as_str(), list[0].state),
        ("libs/my lib", SubmoduleState::UpToDate)
    );
    fixture.git(&["submodule", "deinit", "-q", "-f", "libs/my lib"]);
    assert_eq!(
        fixture.repo.submodules().unwrap()[0].state,
        SubmoduleState::NotInitialized
    );
    // The objects are already in the repository, so no transport is involved.
    fixture.repo.update_submodules(true).unwrap();
    assert_eq!(
        fixture.repo.submodules().unwrap()[0].state,
        SubmoduleState::UpToDate
    );
}

#[test]
fn the_graph_follows_detached_worktrees_and_replaced_commits() {
    let fixture = Fixture::new();
    let first = fixture.commit("a.txt", "a\n", "first");
    let second = fixture.commit("a.txt", "b\n", "second");
    let before = fixture.repo.graph_page(0, 10, None).unwrap();
    let directory = fixture.root.path().join("detached");
    fixture.git(&[
        "worktree",
        "add",
        "-q",
        "--detach",
        directory.to_str().unwrap(),
    ]);
    std::fs::write(directory.join("b.txt"), "b\n").unwrap();
    git(&directory, &["add", "-A"]);
    git(&directory, &["commit", "-q", "-m", "detached"]);
    let page = fixture
        .repo
        .graph_page(0, 10, Some(&before.snapshot))
        .unwrap();
    assert_ne!(page.snapshot, before.snapshot);
    assert_eq!(page.commits.len(), 3);

    fixture.git(&["replace", "--graft", &second]);
    let page = fixture.repo.graph_page(0, 10, None).unwrap();
    let replaced = page
        .commits
        .iter()
        .find(|commit| commit.hash == second)
        .unwrap();
    assert!(
        replaced.parents.is_empty(),
        "the cached parent {first} is forgotten"
    );
}

#[test]
fn clone_errors_leave_nothing_behind() {
    let root = tempfile::tempdir().unwrap();
    assert_fails(
        clone_repository("/local/path", root.path()),
        "Only remote repository URLs",
    );
    std::fs::create_dir(root.path().join("app")).unwrap();
    let url = "ssh://git@127.0.0.1:1/me/app.git";
    assert_fails(
        clone_repository(url, root.path()),
        "Destination already exists",
    );
    std::fs::remove_dir(root.path().join("app")).unwrap();
    assert_fails(clone_repository(url, root.path()), "Failed to clone");
    assert!(!root.path().join("app").exists());
    assert_fails(
        clone_repository(url, &root.path().join("none")),
        "Destination folder",
    );
}

#[test]
fn the_position_says_the_same_as_the_status() {
    let fixture = Fixture::with_remote();
    let same = |branch: &str, ahead, behind| {
        let (position, status) = (
            fixture.repo.position().unwrap(),
            fixture.repo.status().unwrap(),
        );
        assert_eq!(
            (position.branch.as_str(), position.ahead, position.behind),
            (branch, ahead, behind)
        );
        assert_eq!(
            (status.current.as_str(), status.ahead, status.behind),
            (branch, ahead, behind)
        );
    };
    same("main", 0, 0);
    fixture.commit("mine.txt", "1\n", "mine");
    fixture.commit("mine.txt", "2\n", "mine again");
    same("main", 2, 0);
    let colleague = fixture.colleague();
    std::fs::write(colleague.join("theirs.txt"), "1\n").unwrap();
    commit_all(&colleague, "theirs");
    git(&colleague, &["push", "-q"]);
    fixture.git(&["fetch", "-q"]);
    same("main", 2, 1);
    fixture.git(&["checkout", "-q", "-b", "feature/alone"]);
    same("feature/alone", 0, 0);
    fixture.git(&["checkout", "-q", "--detach"]);
    same("HEAD", 0, 0);
    let empty = Fixture::new();
    let position = empty.repo.position().unwrap();
    assert_eq!((position.branch.as_str(), position.ahead), ("main", 0));
}

#[test]
fn the_state_is_read_at_once() {
    let fixture = Fixture::with_conflict();
    fixture.write("new.txt", "1\n");
    let state = fixture.repo.state().unwrap();
    let tree = fixture.repo.working_tree().unwrap();
    assert_eq!(state.status, fixture.repo.status().unwrap());
    assert_eq!(state.worktree.unwrap().snapshot, tree.snapshot);
    assert!(state.operation.is_none());

    let (seen, status) = fixture.repo.look_at_changes().unwrap();
    assert_eq!(seen.snapshot, tree.snapshot);
    assert_eq!(status, state.status);

    let worktrees = fixture.repo.worktrees_knowing(Some(&status)).unwrap();
    assert_eq!(worktrees[0].status.unwrap().changes, 1);

    std::fs::remove_file(fixture.path.join("new.txt")).unwrap();
    let merge = Command::new("git")
        .args(["merge", "-q", "topic"])
        .current_dir(&fixture.path)
        .output();
    assert!(!merge.unwrap().status.success());
    // The rest is there also while an operation waits.
    let state = fixture.repo.state().unwrap();
    assert!(state.operation.is_some());
    assert!(state.worktree.is_none());
    assert_eq!(state.status.files.len(), 1);
}
