//! The menus and the small windows, in the state in which GitTree 1.2.0 was
//! photographed: the same repository, the same window, the same choices.

use super::fixture::{Stage, git};
use super::screens::{session, use_ai};
use gittree_app::preferences::{Appearance, LanguageCode, WorkspaceMode};
use gittree_app::session::Screen;
use gittree_app::ui::{Tone, toast};
use gittree_app::views::menus;

pub const ALL: [(&str, fn()); 8] = [
    ("reference_menus", menus_of_branches),
    ("reference_dialogs", dialogs),
    ("reference_views", views),
    ("reference_dark", dark),
    ("reference_changes", changes),
    ("reference_merge", merge),
    ("reference_conflicts", conflicts),
    ("reference_comparisons", comparisons),
];

/// Rows of the sidebar and of the history, in a window of 1440 points.
const MAIN: (f32, f32) = (110., 351.);
const KNOWN: (f32, f32) = (110., 454.);
const PALETTE: (f32, f32) = (110., 490.);
const COMMIT: f32 = 297.;
const ROW: f32 = 38.;

fn stage() -> Stage {
    let mut stage = Stage::new();
    let path = stage.path();
    let origin = path.parent().unwrap().join("origin.git");
    let origin = origin.to_str().unwrap();
    git(&path, &["init", "-q", "--bare", origin]);
    git(&path, &["remote", "add", "origin", origin]);
    git(&path, &["push", "-q", "origin", "main", "feature/palette"]);
    git(&path, &["branch", "-q", "-u", "origin/main", "main"]);
    git(&path, &["fetch", "-q"]);
    session(&mut stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    stage
}

fn menus_of_branches() {
    let mut stage = stage();
    stage.shot("m-still");
    stage.right_click(PALETTE.0, PALETTE.1);
    stage.shot("m-branch");
    stage.key("escape");
    stage.right_click(MAIN.0, MAIN.1);
    stage.shot("m-branch-current");
    stage.key("escape");
    stage.click(PALETTE.0, PALETTE.1);
    stage.also_click(KNOWN.0, KNOWN.1);
    stage.shot("m-two-selected");
    stage.right_click(KNOWN.0, KNOWN.1);
    stage.shot("m-branch-multi");
    stage.key("escape");
    stage.click(246., 728.);
    stage.shot("m-worktree");
    stage.key("escape");
    stage.right_click(560., COMMIT + ROW);
    stage.shot("m-commit");
    stage.key("escape");
}

fn dialogs() {
    let mut stage = stage();
    for (name, open) in [
        ("new-branch", menus::new_branch as fn(&mut _, &mut _)),
        ("gitflow", menus::open_gitflow),
        ("search", menus::open_search),
    ] {
        stage.window(open);
        stage.shot(&format!("r-{name}"));
        stage.close_dialogs();
    }
    let head = stage.rev_parse("feature/palette");
    stage.window(|window, cx| menus::branch_at_commit(head, window, cx));
    stage.shot("d-branch-at");
    stage.close_dialogs();
    for (tone, name) in [
        (Tone::Success, "t-success"),
        (Tone::Error, "t-error"),
        (Tone::Info, "t-info"),
    ] {
        let text = "The branch was created and is ready to use";
        stage.window(|window, cx| toast(tone, text, window, cx));
        stage.shot(name);
    }
}

fn views() {
    let mut stage = stage();
    stage.window(|_, cx| menus::show_screen(Screen::Reflog, cx));
    stage.shot("r-reflog");
    let compare = Screen::CompareBranches {
        source: "feature/palette".to_owned(),
        target: "main".to_owned(),
    };
    stage.window(|_, cx| menus::show_screen(compare, cx));
    stage.shot("r-compare-branches");
    stage.window(|_, cx| menus::show_screen(Screen::Workspace, cx));
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::Changes, window, cx);
    });
    stage.shot("r-changes");
}

fn dark() {
    let mut stage = Stage::new();
    stage.preferences(|preferences| preferences.appearance = Appearance::Dark);
    stage.shot("dark");
    stage.right_click(560., COMMIT + ROW);
    stage.shot("dark-menu");
}

fn refresh(stage: &mut Stage) {
    session(stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
}

fn changes() {
    let mut stage = Stage::new();
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::Changes, window, cx);
    });
    stage.click(400., 303.);
    stage.shot("r-changes-file");
    use_ai(&mut stage);
    stage.click(888., 657.);
    // From the last one: each of them moves what is above.
    for (x, y) in [(650., 797.), (440., 754.), (330., 754.), (600., 655.)] {
        stage.click(x, y);
    }
    stage.write("a summary");
    stage.shot("r-composer");
    stage.preferences(|preferences| preferences.appearance = Appearance::Dark);
    stage.shot("r-dark-changes");
    git(&stage.path(), &["stash", "-u", "-q"]);
    refresh(&mut stage);
    stage.preferences(|preferences| preferences.appearance = Appearance::Light);
    stage.shot("r-nothing");
}

/// Nothing in the index: what is changed stays where it is.
fn merge() {
    let mut stage = Stage::new();
    git(&stage.path(), &["reset", "-q"]);
    let open = |stage: &mut Stage| {
        let (source, target) = ("feature/palette".to_owned(), "main".to_owned());
        stage.window(|_, cx| menus::show_screen(Screen::Merge { source, target }, cx));
    };
    open(&mut stage);
    stage.shot("r-merge");
    stage.preferences(|preferences| preferences.appearance = Appearance::Dark);
    stage.shot("r-dark-merge");
    stage.preferences(|preferences| preferences.appearance = Appearance::Light);
    stage.key("escape");
    std::fs::write(stage.path().join("src/theme.js"), "changed\n").unwrap();
    open(&mut stage);
    stage.shot("r-merge-blocked");
}

fn conflicts() {
    let mut stage = Stage::new();
    git(&stage.path(), &["stash", "-u", "-q"]);
    let repository = stage.window(|_, cx| {
        let session = gittree_app::session::Session::global(cx).read(cx);
        session.repository.clone().unwrap()
    });
    let strategy = gittree_core::git::MergeStrategy::NoFastForward;
    assert!(repository.merge("feature/palette", strategy).is_err());
    refresh(&mut stage);
    stage.shot("r-conflicts");
    stage.preferences(|preferences| preferences.appearance = Appearance::Dark);
    stage.shot("r-dark-conflicts");
    stage.preferences(|preferences| preferences.language = Some(LanguageCode::Italian));
    // Its words are longer.
    stage.shot("r-conflicts-italian");
    stage.preferences(|preferences| preferences.language = Some(LanguageCode::English));
    stage.preferences(|preferences| {
        preferences.appearance = Appearance::Light;
        preferences.vertical_merge = true;
    });
    stage.shot("r-conflicts-vertical");
    stage.preferences(|preferences| preferences.vertical_merge = false);
    stage.click(340., 214.);
    stage.shot("r-conflicts-base");
    stage.click(340., 214.);
    stage.key("c");
    stage.shot("r-conflicts-solved");
    drop(stage);
    let mut stage = Stage::new();
    let path = stage.path();
    let commit = |text: &str| {
        std::fs::write(path.join("logo.bin"), text).unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", "Logo"]);
    };
    git(&path, &["stash", "-u", "-q"]);
    git(&path, &["switch", "-q", "-c", "other"]);
    commit("a\0b");
    git(&path, &["switch", "-q", "main"]);
    commit("c\0d");
    let repository = stage.window(|_, cx| {
        let session = gittree_app::session::Session::global(cx).read(cx);
        session.repository.clone().unwrap()
    });
    assert!(repository.merge("other", strategy).is_err());
    refresh(&mut stage);
    stage.shot("r-binary");
}

fn comparisons() {
    let mut stage = Stage::new();
    let names = ["main", "feature/palette", "feature/fluid-workspace"];
    let names = names.map(ToOwned::to_owned).to_vec();
    stage.window(|_, cx| menus::show_screen(Screen::CompareMatrix(names), cx));
    stage.shot("r-matrix");
    let hash = |name| stage.rev_parse(name);
    let commits = Screen::CompareCommits(hash("main"), hash("feature/palette"));
    stage.window(|_, cx| menus::show_screen(commits, cx));
    stage.shot("r-commits");
    stage.click(150., 110.);
    stage.shot("r-commits-file");
}
