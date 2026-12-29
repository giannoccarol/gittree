//! The menus and the small windows, in the state in which GitTree 1.2.0 was
//! photographed: the same repository, the same window, the same choices.

use super::fixture::{Stage, git};
use super::screens::{session, use_ai};
use gittree_app::preferences::{Appearance, LanguageCode, WorkspaceMode};
use gittree_app::services::Services;
use gittree_app::session::{Screen, Session};
use gittree_app::ui::{Tone, toast};
use gittree_app::views::{agents, compare, dialogs, menus, open_repository};
use gittree_core::git::{BlameRow, CommitAction, MergeStrategy};
use gittree_services::ai::AiText;
use gpui::{Keystroke, SharedString};
use std::time::{Duration, Instant};

pub const ALL: [(&str, fn()); 12] = [
    ("reference_menus", menus_of_branches),
    ("reference_dialogs", small_windows),
    ("reference_windows", windows),
    ("reference_views", views),
    ("reference_dark", dark),
    ("frames", frames),
    ("reference_changes", changes),
    ("reference_merge", merge),
    ("reference_search", results),
    ("movements", movements),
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

fn small_windows() {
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

/// The other windows inside the window, each opened as its menu does.
fn windows() {
    let mut stage = stage();
    let show = |stage: &mut Stage, name: &str| {
        stage.shot(name);
        stage.close_dialogs();
    };
    let branch = "feature/palette".to_owned();
    stage.window(|window, cx| menus::rename_branch(branch.clone(), window, cx));
    show(&mut stage, "d-rename");
    stage.window(|window, cx| {
        let session = Session::global(cx).read(cx);
        let mut branches = session.branches.branches.iter();
        let branch = branches.find(|it| it.name == branch).unwrap().clone();
        menus::delete_branch(branch, window, cx);
    });
    show(&mut stage, "d-delete");
    let remotes = vec!["origin".to_owned()];
    stage.window(|window, cx| menus::push_tags(remotes, "origin".to_owned(), window, cx));
    show(&mut stage, "d-push-tags");
    let (head, first) = (stage.rev_parse("main"), stage.rev_parse("v0.1.0"));
    let picked = vec![stage.rev_parse("feature/palette")];
    type Open = fn(String, &mut gpui::Window, &mut gpui::App);
    let open: [(&str, &str, Open); 4] = [
        ("d-create-tag", &head, menus::create_tag),
        ("d-delete-tag", &first, dialogs::delete_tags),
        ("d-restore-file", &head, dialogs::checkout_file),
        ("d-reflog-branch", &head, compare::branch_here),
    ];
    for (name, hash, open) in open {
        stage.window(|window, cx| open(hash.to_owned(), window, cx));
        show(&mut stage, name);
    }
    stage.window(open_repository::clone_repository);
    show(&mut stage, "clone");
    stage.window(menus::add_repository);
    show(&mut stage, "discovery");
    let folder = stage.path().parent().unwrap().to_owned();
    stage.window(|window, cx| open_repository::scan(folder, window, cx));
    show(&mut stage, "discovery-scan");
    let worktrees = stage.path().parent().unwrap().join("worktrees");
    std::fs::create_dir_all(&worktrees).unwrap();
    stage.window(|window, cx| {
        let agents = &Services::get(cx).agents;
        agents.set_worktree_root(&worktrees).unwrap();
        agents::new_session(None, String::new(), window, cx);
    });
    show(&mut stage, "agent-form");
    let answer = || {
        let blame = |hash: &str, author: &str, summary: &str| BlameRow {
            hash: hash.repeat(10),
            author: author.to_owned(),
            summary: summary.to_owned(),
            original_line: 1,
            final_line: 1,
            text: String::new(),
        };
        let text = AiText {
            title: "Teal replaces blue".to_owned(),
            body: "The primary color becomes teal and the accent orange.\n\
                   Nothing else changes in the module."
                .to_owned(),
        };
        let rows = vec![
            blame("4cd9", "Ada Lovelace", "Use the new palette"),
            blame("ede8", "Alan Turing", "First version"),
        ];
        (text, rows)
    };
    let wait = SharedString::from("Explaining");
    let caption = "src/theme.js · 4cd9d36";
    stage.window(|window, cx| {
        dialogs::explain(caption, wait.clone(), window, cx, move |_| Ok(answer()));
    });
    show(&mut stage, "ai-blame");
    let (sender, never) = std::sync::mpsc::channel::<()>();
    stage.window(|window, cx| {
        dialogs::explain(caption, wait, window, cx, move |_| {
            let _ = never.recv();
            Ok(answer())
        });
    });
    show(&mut stage, "ai-loading");
    drop(sender);
    git(&stage.path(), &["stash", "-u", "-q"]);
    refresh(&mut stage);
    stage.window(|window, cx| {
        let repository = Session::global(cx).read(cx).repository.clone().unwrap();
        let action = CommitAction::CherryPick;
        let preview = repository.preview_commit_action(action, &picked).unwrap();
        dialogs::preview(action, picked, preview.into(), window, cx);
    });
    show(&mut stage, "d-cherry-pick");
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::Changes, window, cx);
    });
    stage.click(330., 797.);
    show(&mut stage, "d-identity");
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

/// How long the program takes to prepare a frame. Only an optimized build says
/// something: a movement needs one every 16 milliseconds, or every 7.
fn frames() {
    const FRAMES: u32 = 120;
    let mut stage = stage();
    let measure = |stage: &mut Stage, name: &str| {
        let mut slowest = Duration::ZERO;
        let start = Instant::now();
        for _ in 0..FRAMES {
            let start = Instant::now();
            stage.window_now(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            slowest = slowest.max(start.elapsed());
        }
        let mean = start.elapsed() / FRAMES;
        println!("frame of {name}: {mean:.2?}, at most {slowest:.2?}");
    };
    measure(&mut stage, "the history");
    stage.right_click(PALETTE.0, PALETTE.1);
    measure(&mut stage, "a menu over the history");
    stage.key("escape");
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::Changes, window, cx);
    });
    measure(&mut stage, "the changes");
    stage.window(|window, cx| menus::open_settings(None, window, cx));
    measure(&mut stage, "the settings");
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

fn results() {
    let mut stage = Stage::new();
    stage.window(menus::open_search);
    stage.shot("r-search-open");
    stage.write("palette");
    stage.shot("r-search-found");
    stage.key("down");
    stage.shot("r-search-chosen");
    stage.write("zzzz");
    stage.shot("r-search-none");
    stage.close_dialogs();
    stage.preferences(|preferences| preferences.appearance = Appearance::Dark);
    stage.window(menus::open_search);
    stage.write("palette");
    stage.shot("r-dark-search");
}

/// The movements of the working views go through the middle and arrive.
fn movements() {
    let mut stage = Stage::new();
    let still = |stage: &mut Stage, still| {
        stage.window(|_, cx| cx.set_reduce_motion(still));
    };
    let at = |image: &image::RgbaImage, x: f32, y: f32| {
        let scale = image.width() as f32 / 1440.;
        image.get_pixel((x * scale) as u32, (y * scale) as u32).0
    };
    let hash = |name| stage.rev_parse(name);
    let commits = Screen::CompareCommits(hash("main"), hash("feature/palette"));
    stage.window(|_, cx| menus::show_screen(commits, cx));
    still(&mut stage, false);
    let rest = stage.frame_after(0);
    stage.point_at(150., 110.);
    let (middle, end) = (stage.frame_after(60), stage.frame_after(400));
    let row = |image| at(image, 200., 98.);
    assert!(row(&rest) != row(&middle) && row(&middle) != row(&end));
    // The row leaves its first two points.
    assert_eq!(at(&end, 27., 98.), at(&rest, 27., 98.));

    git(&stage.path(), &["reset", "-q"]);
    refresh(&mut stage);
    let (source, target) = ("feature/palette".to_owned(), "main".to_owned());
    stage.window_now(|_, cx| menus::show_screen(Screen::Merge { source, target }, cx));
    let start = stage.frame_after(0);
    let (middle, end) = (stage.frame_after(60), stage.frame_after(400));
    let card = |image| at(image, 720., 100.);
    assert!(card(&start) != card(&middle) && card(&middle) != card(&end));
    stage.window(|_, cx| menus::show_screen(Screen::Workspace, cx));

    // Two conflicts: the next one becomes the chosen one.
    let path = stage.path();
    let write = |color: &str| {
        let text = format!("one\n{color}\n2\n3\n4\n5\n6\n{color} too\nlast\n");
        std::fs::write(path.join("src/theme.js"), text).unwrap();
        git(&path, &["commit", "-q", "-am", color]);
    };
    git(&path, &["reset", "-q", "--hard"]);
    git(&path, &["clean", "-fdq"]);
    write("base");
    git(&path, &["switch", "-q", "-c", "topic"]);
    write("topic");
    git(&path, &["switch", "-q", "main"]);
    write("main");
    let repository = stage.window(|_, cx| Session::global(cx).read(cx).repository.clone().unwrap());
    let _ = repository.merge("topic", MergeStrategy::NoFastForward);
    still(&mut stage, true);
    refresh(&mut stage);
    still(&mut stage, false);
    let rest = stage.frame_after(0);
    let next = Keystroke::parse("alt-down").unwrap();
    stage.window_now(|window, cx| {
        window.dispatch_keystroke(next, cx);
    });
    let (middle, end) = (stage.frame_after(60), stage.frame_after(400));
    for y in [304., 430.] {
        let line = |image| at(image, 700., y);
        assert!(line(&rest) != line(&end), "nothing changed at {y}");
        assert!(line(&middle) != line(&rest) && line(&middle) != line(&end));
    }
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
