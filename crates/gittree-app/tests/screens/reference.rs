//! The menus and the small windows, in the state in which GitTree 1.2.0 was
//! photographed: the same repository, the same window, the same choices.

use super::fixture::{Stage, git};
use super::screens::{session, use_ai};
use gittree_app::preferences::{
    Appearance, InspectorState, LanguageCode, Preferences, WorkspaceMode,
};
use gittree_app::services::Services;
use gittree_app::session::{RemoteAction, Screen, Session, Target};
use gittree_app::ui::{Tone, toast};
use gittree_app::views::shell::Shell;
use gittree_app::views::{agents, compare, dialogs, menus, open_repository};
use gittree_core::git::{BlameRow, CommitAction, MergeStrategy};
use gittree_services::ai::AiText;
use gpui::{App, InputEvent, Keystroke, MouseMoveEvent, SharedString, Window, point, px};
use image::RgbaImage;
use std::time::{Duration, Instant};

pub const ALL: [(&str, fn()); 15] = [
    ("reference_menus", menus_of_branches),
    ("reference_dialogs", small_windows),
    ("reference_windows", windows),
    ("reference_views", views),
    ("reference_dark", dark),
    ("reference_inspector", inspector),
    ("commit_comes_in", commit_comes_in),
    ("frames", frames),
    ("movements", movements),
    ("reference_changes", changes),
    ("reference_merge", merge),
    ("reference_search", results),
    ("movements_of_work", movements_of_work),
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
    stage.click(1013., 656.);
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

/// A commit comes in from below and stops where it is without movements.
fn commit_comes_in() {
    let mut stage = Stage::new();
    let [parent, tip] = ["main", "feature/palette"].map(|name| stage.rev_parse(name));
    let choose = |hash: &str| {
        let target = Target::Commit(hash.to_owned());
        move |window: &mut Window, cx: &mut App| {
            window.refresh();
            Session::global(cx).update(cx, |session, cx| session.inspect(target, cx));
        }
    };
    let still = stage.shot("arrival-still");
    stage.window(choose(&parent));
    stage.start_moving(choose(&tip));
    let time = Duration::from_millis(60);
    let moving = stage.frame_after("arrival", time);
    assert!(moving != still, "the commit is there at once");
    stage.frame_after("arrival-later", time);
    let end = stage.frame_after("arrival-end", Duration::from_secs(1));
    assert!(end == still, "the commit does not stop in its place");

    // The list of the files at the side comes from the edge.
    let mut stage = Stage::new();
    stage.window(|_, cx| Shell::set_inspector(InspectorState::Maximized, cx));
    let open = stage.shot("files-still");
    stage.preferences(|preferences| preferences.inspector_files = false);
    let closed = stage.shot("files-closed");
    stage.start_moving(|window, cx| {
        Preferences::update(cx, |preferences| preferences.inspector_files = true);
        window.refresh();
    });
    let moving = stage.frame_after("files-opening", time);
    assert!(
        moving != open && moving != closed,
        "the files are at once there"
    );
    let end = stage.frame_after("files-open", Duration::from_secs(1));
    assert!(end == open, "the files do not stop in their place");
}

fn dark() {
    let mut stage = Stage::new();
    stage.preferences(|preferences| preferences.appearance = Appearance::Dark);
    stage.shot("dark");
    stage.right_click(560., COMMIT + ROW);
    stage.shot("dark-menu");
    stage.key("escape");
    stage.window(menus::new_branch);
    stage.shot("dark-new-branch");
    stage.close_dialogs();
    for page in ["appearance", "toolbar", "shortcuts", "agents", "ai"] {
        stage.window(|window, cx| menus::open_settings(Some(page), window, cx));
        stage.shot(&format!("dark-settings-{page}"));
        stage.close_dialogs();
    }
}

/// How long the program takes to prepare a frame. Only an optimized build says
/// something: a movement needs one every 16 milliseconds, or every 7.
fn frames() {
    const FRAMES: usize = 240;
    let mut stage = stage();
    let measure = |stage: &mut Stage, name: &str| {
        let frame = |_| {
            let start = Instant::now();
            stage.window_now(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            start.elapsed()
        };
        let mut times: Vec<Duration> = (0..FRAMES).map(frame).collect();
        times.sort_unstable();
        // What else the computer does shows only in the slowest ones.
        let [half, most] = [FRAMES / 2, FRAMES * 9 / 10].map(|it| times[it]);
        println!("frame of {name}: {half:.2?}, nine of ten within {most:.2?}");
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
fn movements_of_work() {
    let mut stage = Stage::new();
    let at = |image: &RgbaImage, x: f32, y: f32| {
        let scale = image.width() as f32 / 1440.;
        image.get_pixel((x * scale) as u32, (y * scale) as u32).0
    };
    // At the start, on the way and once it is over.
    let three = |stage: &mut Stage, name: &str| {
        [("start", 0), ("middle", 60), ("end", 500)].map(|(moment, time)| {
            stage.frame_after(
                &format!("film-{name}-{moment}"),
                Duration::from_millis(time),
            )
        })
    };
    let moves = |images: &[RgbaImage; 3], x: f32, y: f32| {
        let [start, middle, end] = images.each_ref().map(|image| at(image, x, y));
        assert!(start != end, "nothing changes at {x}, {y}");
        assert!(start != middle && middle != end, "it jumps at {x}, {y}");
    };
    let hash = |name| stage.rev_parse(name);
    let commits = Screen::CompareCommits(hash("main"), hash("feature/palette"));
    stage.window(|_, cx| menus::show_screen(commits, cx));
    stage.start_moving(|window, cx| {
        let over = MouseMoveEvent {
            position: point(px(150.), px(110.)),
            ..MouseMoveEvent::default()
        };
        window.dispatch_event(over.to_platform_input(), cx);
    });
    let row = three(&mut stage, "row");
    moves(&row, 200., 98.);
    // The row leaves its first two points.
    assert_eq!(at(&row[2], 27., 98.), at(&row[0], 27., 98.));

    git(&stage.path(), &["reset", "-q"]);
    refresh(&mut stage);
    let (source, target) = ("feature/palette".to_owned(), "main".to_owned());
    stage.start_moving(|_, cx| menus::show_screen(Screen::Merge { source, target }, cx));
    moves(&three(&mut stage, "merge"), 720., 100.);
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
    stage.window(|_, cx| cx.set_reduce_motion(true));
    refresh(&mut stage);
    stage.start_moving(|window, cx| {
        window.dispatch_keystroke(Keystroke::parse("alt-down").unwrap(), cx);
    });
    let conflicts = three(&mut stage, "conflicts");
    moves(&conflicts, 700., 304.);
    moves(&conflicts, 700., 430.);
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

/// What moves has to end exactly where it is without movements.
fn movements() {
    let mut stage = stage();
    let ends = |stage: &mut Stage, name: &str, times: &[u64], action: &dyn Fn(&mut Stage)| {
        let before = stage.shot(&format!("film-{name}-before"));
        let end = stage.film(name, times, action);
        let still = stage.shot(&format!("film-{name}-still"));
        let changed = |a: &RgbaImage, b: &RgbaImage| {
            let pairs = a.pixels().zip(b.pixels());
            pairs.filter(|(a, b)| a != b).count()
        };
        assert_eq!(changed(&end, &still), 0, "{name} does not end in place");
        assert!(changed(&before, &still) > 1000, "{name} shows nothing");
    };
    let quick = [0, 40, 80, 120, 180];
    let slow = [0, 60, 120, 180, 280];
    ends(&mut stage, "menu", &quick, &|stage| {
        stage.right_click(PALETTE.0, PALETTE.1);
    });
    stage.key("escape");
    ends(&mut stage, "sidebar-out", &slow, &|stage| {
        stage.click(64., 77.)
    });
    ends(&mut stage, "sidebar-in", &slow, &|stage| {
        stage.click(64., 77.)
    });
    ends(&mut stage, "inspector-out", &slow, &|stage| {
        stage.click(1371., 77.)
    });
    ends(&mut stage, "inspector-in", &slow, &|stage| {
        stage.click(1371., 77.)
    });
    // The button of what has just ended.
    let fetching = |stage: &mut Stage, busy: bool| {
        session(stage, |session, _, cx| {
            let path = session.path().unwrap().to_owned();
            session.running = busy.then_some((path, RemoteAction::Fetch));
            cx.notify();
        });
    };
    fetching(&mut stage, true);
    ends(&mut stage, "fetch-ended", &slow, &|stage| {
        fetching(stage, false)
    });
    ends(&mut stage, "modes", &quick, &|stage| {
        stage.click(455., 151.)
    });
    ends(&mut stage, "dialog", &slow, &|stage| {
        stage.window(menus::open_search)
    });
    stage.close_dialogs();
    ends(&mut stage, "toast", &quick, &|stage| {
        stage.window(|window, cx| toast(Tone::Success, "Repository refreshed", window, cx));
    });
}
