//! The menus and the small windows, in the state in which GitTree 1.2.0 was
//! photographed: the same repository, the same window, the same choices.

use super::fixture::{Stage, git};
use super::screens::session;
use gittree_app::preferences::{Appearance, InspectorState, WorkspaceMode};
use gittree_app::session::{Screen, Target};
use gittree_app::ui::{Tone, toast};
use gittree_app::views::menus;
use gittree_app::views::shell::Shell;

pub const ALL: [(&str, fn()); 5] = [
    ("reference_menus", menus_of_branches),
    ("reference_dialogs", dialogs),
    ("reference_views", views),
    ("reference_dark", dark),
    ("reference_inspector", inspector),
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
    let still = stage.shot("m-still");
    stage.click(188., 728.);
    assert!(
        stage.shot("m-worktree") != still,
        "the button of the worktree opens no menu"
    );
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

/// The details of a commit in the whole window, and those of a changed file.
fn inspector() {
    let mut stage = Stage::new();
    stage.window(|_, cx| Shell::set_inspector(InspectorState::Maximized, cx));
    let split = stage.shot("maximized");
    // The other layout, on the left of the toolbar.
    stage.click(70., 322.);
    let unified = stage.shot("maximized-unified");
    assert!(unified != split, "the layout of the diff does not change");
    stage.preferences(|preferences| preferences.appearance = Appearance::Dark);
    stage.shot("maximized-dark");
    stage.preferences(|preferences| {
        preferences.appearance = Appearance::Light;
        preferences.split_diff = true;
    });
    stage.window(|_, cx| Shell::set_inspector(InspectorState::Open, cx));
    stage.shot("narrow-split");
    stage.preferences(|preferences| preferences.split_diff = false);
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::Changes, window, cx);
        let path = "dirty.txt".to_owned();
        let staged = false;
        session.inspect(Target::WorkingFile { path, staged }, cx);
    });
    stage.shot("changed-file");
}

fn dark() {
    let mut stage = Stage::new();
    stage.preferences(|preferences| preferences.appearance = Appearance::Dark);
    stage.shot("dark");
    stage.right_click(560., COMMIT + ROW);
    stage.shot("dark-menu");
}
