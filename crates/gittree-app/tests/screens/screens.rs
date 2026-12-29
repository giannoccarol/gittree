//! What happens in every screen, and what it looks like.

use super::fixture::{Stage, git};
use gittree_app::preferences::{
    Appearance, InspectorState, LanguageCode, Preferences, WorkspaceMode,
};
use gittree_app::services::Services;
use gittree_app::session::{Screen, Session, SessionEvent, Target};
use gittree_app::views::menus;
use gittree_app::views::new_pull_request::{self, NewRequest};
use gittree_app::views::pull_requests::hosted_remotes;
use gittree_app::views::search;
use gittree_app::views::shell::can_leave;
use gittree_core::git::{BranchKind, MergeStrategy};
use gittree_core::remote_url::Provider;
use gittree_services::agents::{AgentKind, NewTask, NewWorktree};
use gpui_component::WindowExt;

pub const ALL: [(&str, fn()); 11] = [
    ("history", history),
    ("changes", changes),
    ("dialogs", dialogs),
    ("settings", settings),
    ("merge_and_conflicts", merge_and_conflicts),
    ("pull_requests", pull_requests),
    ("comparisons", comparisons),
    ("agents", agents),
    ("welcome", welcome),
    ("sidebar", sidebar),
    ("tabs", tabs),
];

fn session(
    stage: &mut Stage,
    action: impl FnOnce(&mut Session, &mut gpui::Window, &mut gpui::Context<Session>),
) {
    stage.window(|window, cx| {
        Session::global(cx).update(cx, |session, cx| action(session, window, cx));
    });
}

fn history() {
    let mut stage = Stage::new();
    let still = stage.shot("history-light");
    // The table is wider than its panel, but the wheel only moves it down.
    stage.wheel(620., 700., 3.);
    assert!(
        stage.shot("history-wheel") == still,
        "the wheel moved the history sideways"
    );
    stage.right_click(150., 350.);
    let menu = stage.shot("branch-menu");
    assert!(menu != still, "the menu of a branch is not on the screen");
    stage.wheel(300., 500., 0.);
    stage.shot("branch-menu-later");
    stage.click(800., 860.);
    stage.preferences(|preferences| preferences.appearance = Appearance::Dark);
    stage.shot("history-dark");
    stage.preferences(|preferences| {
        preferences.appearance = Appearance::Light;
        preferences.language = Some(LanguageCode::Italian);
    });
    stage.shot("history-italian");
    stage.preferences(|preferences| preferences.language = Some(LanguageCode::English));
    inspector_states(&mut stage);
    search(&mut stage);
    slow_switch(&mut stage);
}

/// The inspector stays as the user left it.
fn inspector_states(stage: &mut Stage) {
    let read = |stage: &mut Stage| stage.window(|_, cx| Preferences::get(cx).inspector());
    stage.click(1378., 146.);
    stage.shot("inspector-full");
    stage.click(1378., 146.);
    assert_eq!(read(stage), InspectorState::Closed);
    // Choosing a commit does not open it again.
    stage.click(600., 405.);
    stage.shot("inspector-closed");
    assert_eq!(read(stage), InspectorState::Closed);
    stage.click(1378., 76.);
    assert_eq!(read(stage), InspectorState::Open);
    stage.shot("inspector-open");
    // Two clicks on its header give it the whole window, and back.
    stage.double_click(1300., 200.);
    assert_eq!(read(stage), InspectorState::Maximized);
    stage.double_click(900., 200.);
    assert_eq!(read(stage), InspectorState::Open);
}

/// Enter alone chooses nothing, and the same key closes the search.
fn search(stage: &mut Stage) {
    let open = |stage: &mut Stage| stage.window(|window, cx| window.has_active_dialog(cx));
    stage.window(search::open);
    stage.write("fluid");
    stage.key("enter");
    stage.shot("search-enter");
    assert!(open(stage), "Enter chose something nobody had marked");
    stage.window(search::open);
    assert!(!open(stage), "the key of the search does not close it");
}

/// The row of a branch turns until the switch to it is over.
fn slow_switch(stage: &mut Stage) {
    git(&stage.path(), &["branch", "same-commit"]);
    let hook = stage.path().join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\nsleep 4\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    session(stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    let idle = stage.shot("switch-before");
    let mut busy = false;
    session(stage, |session, window, cx| {
        session.checkout(BranchKind::Local, "same-commit".into(), window, cx);
        // Another one has to wait.
        session.checkout(BranchKind::Local, "main".into(), window, cx);
    });
    session(stage, |session, _, _| busy = session.switching.is_some());
    assert!(busy, "nothing says that the switch is running");
    assert!(stage.shot("switch-running") != idle);
    let mut current = String::new();
    for _ in 0..12 {
        session(stage, |session, _, _| {
            busy = session.switching.is_some();
            current = session.current_branch().to_owned();
        });
        if !busy {
            break;
        }
    }
    assert!(!busy, "the switch never ends");
    assert_eq!(current, "same-commit");
}

fn changes() {
    let mut stage = Stage::new();
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::Changes, window, cx);
        let path = "README.md".to_owned();
        session.inspect(
            Target::WorkingFile {
                path,
                staged: false,
            },
            cx,
        );
    });
    stage.shot("changes");
    stage.preferences(|preferences| preferences.split_diff = true);
    stage.shot("changes-split");
    // The keys of the window do nothing while somebody writes.
    let url = "https://example.invalid/gittree.git";
    git(&stage.path(), &["remote", "add", "origin", url]);
    session(&mut stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    stage.click(400., 760.);
    stage.write("a message");
    let mut started = true;
    stage.window(|window, cx| {
        let push = if cfg!(target_os = "macos") {
            "cmd-shift-p"
        } else {
            "ctrl-shift-p"
        };
        window.dispatch_keystroke(gpui::Keystroke::parse(push).unwrap(), cx);
        started = Session::global(cx).read(cx).running.is_some();
    });
    assert!(!started, "a push started while writing");
    stage.shot("changes-writing");
}

fn dialogs() {
    let mut stage = Stage::new();
    type Open = fn(&mut gpui::Window, &mut gpui::App);
    let dialogs: [(&str, Open); 4] = [
        ("new-branch", menus::new_branch),
        ("gitflow", menus::open_gitflow),
        ("search", menus::open_search),
        ("add-repository", menus::add_repository),
    ];
    let plain = stage.shot("dialogs");
    for (name, open) in dialogs {
        stage.window(open);
        assert!(stage.shot(name) != plain, "{name} is not on the screen");
        stage.close_dialogs();
    }
}

fn settings() {
    let mut stage = Stage::new();
    let plain = stage.shot("settings");
    let pages = [
        "appearance",
        "toolbar",
        "shortcuts",
        "auto-fetch",
        "remotes",
        "accounts",
        "agents",
        "ai",
        "about",
    ];
    let mut shown = vec![plain];
    for page in pages {
        stage.window(|window, cx| menus::open_settings(Some(page), window, cx));
        let picture = stage.shot(&format!("settings-{page}"));
        assert!(!shown.contains(&picture), "{page} is not on the screen");
        shown.push(picture);
        stage.close_dialogs();
    }
    // Enter in a field adds the remote and leaves the settings open.
    stage.window(|window, cx| menus::open_settings(Some("remotes"), window, cx));
    stage.click(592., 420.);
    stage.write("backup");
    stage.key("enter");
    stage.click(851., 420.);
    stage.write("https://example.com/backup.git");
    stage.key("enter");
    let open = stage.window(|window, cx| window.has_active_dialog(cx));
    assert!(open, "Enter closed the settings");
    let mut remotes = Vec::new();
    session(&mut stage, |session, _, _| {
        let names = session.branches.remotes.iter();
        remotes = names.map(|remote| remote.name.clone()).collect();
    });
    assert_eq!(remotes, ["backup"]);
}

fn merge_and_conflicts() {
    let mut stage = Stage::new();
    let (source, target) = ("feature/palette".to_owned(), "main".to_owned());
    stage.window(|_, cx| menus::show_screen(Screen::Merge { source, target }, cx));
    stage.shot("merge-blocked");
    git(&stage.path(), &["reset", "-q"]);
    session(&mut stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    stage.shot("merge");
    let repository = stage.window(|_, cx| Session::global(cx).read(cx).repository.clone().unwrap());
    let merged = repository.merge("feature/palette", MergeStrategy::NoFastForward);
    let state = repository.operation_state().unwrap();
    assert!(
        state.is_some_and(|state| !state.conflicts.is_empty()),
        "no conflict: {merged:?}"
    );
    session(&mut stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    let conflict = stage.shot("conflicts");
    stage.key("c");
    let solved = stage.shot("conflicts-solved");
    assert!(
        solved != conflict,
        "the shortcut of the current version does nothing"
    );
    // The solution is not saved yet, so the window asks before it closes.
    let closed = stage.window(|window, cx| can_leave(window, cx, |_, _| ()));
    assert!(!closed, "the window closes with an unsaved conflict");
    assert!(stage.shot("conflicts-close") != solved, "no question");
    stage.close_dialogs();
    stage.preferences(|preferences| preferences.vertical_merge = true);
    stage.shot("conflicts-vertical");
    // Mark as resolved, then continue the merge.
    stage.click(1334., 126.);
    stage.shot("conflicts-confirm");
    stage.key("enter");
    let left = repository
        .operation_state()
        .unwrap()
        .map(|state| state.conflicts);
    assert_eq!(left, Some(Vec::new()));
    assert!(stage.window(|window, cx| can_leave(window, cx, |_, _| ())));
    stage.shot("conflicts-ready");
    stage.click(1375., 856.);
    assert!(
        repository.operation_state().unwrap().is_none(),
        "the merge is still there"
    );
    stage.shot("conflicts-finished");
    abandoned_merge(&mut stage);
}

/// The push of "Merge and push" ends with its merge, and a closed banner comes
/// back with the next refresh.
fn abandoned_merge(stage: &mut Stage) {
    let repository = stage.window(|_, cx| Session::global(cx).read(cx).repository.clone().unwrap());
    git(&stage.path(), &["switch", "-q", "-c", "side", "HEAD~1"]);
    std::fs::write(stage.path().join("src/theme.js"), "another\n").unwrap();
    git(&stage.path(), &["commit", "-q", "-am", "Another theme"]);
    let merged = repository.merge("feature/palette", MergeStrategy::NoFastForward);
    session(stage, |session, window, cx| {
        session.push_after_merge = true;
        session.refresh(None, window, cx);
    });
    session(stage, |session, _, cx| {
        assert!(session.operation.is_some(), "no conflict: {merged:?}");
        session.show_screen(Screen::Workspace, cx);
    });
    let banner = stage.shot("banner");
    // Its close button.
    stage.click(1406., 132.);
    let closed = stage.shot("banner-closed");
    assert!(closed != banner, "the banner does not close");
    session(stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    assert!(stage.shot("banner-again") != closed, "no way back");
    repository.abort_operation().unwrap();
    session(stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    session(stage, |session, _, _| {
        assert!(session.operation.is_none());
        assert!(!session.push_after_merge, "the next operation would push");
    });
}

fn pull_requests() {
    let mut stage = Stage::new();
    let url = "https://github.com/acme/gittree.git";
    git(&stage.path(), &["remote", "add", "origin", url]);
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::PullRequests, window, cx);
        session.refresh(None, window, cx);
    });
    let signed_out = stage.shot("pulls-signed-out");
    stage.window(|_, cx| {
        let hosting = Services::get(cx).hosting.clone();
        hosting
            .set_token(Provider::GitHub, "a-token-for-the-tests", None)
            .unwrap();
        Session::global(cx).update(cx, |_, cx| cx.emit(SessionEvent::Accounts));
    });
    let list = stage.shot("pulls");
    assert!(list != signed_out, "no pull request is listed");
    // The first row.
    stage.click(600., 325.);
    stage.shot("pull-request");
    // The inspector takes the whole window.
    stage.click(1356., 146.);
    stage.shot("pull-request-wide");
    // A comment on the third line, then the whole review.
    stage.click(454., 642.);
    stage.write("too bright");
    stage.shot("pull-request-comment");
    stage.click(930., 560.);
    stage.wheel(850., 780., 20.);
    stage.click(850., 690.);
    stage.write("nice work");
    stage.shot("pull-request-review");
    assert!(
        stage.github.sent().is_empty(),
        "the review was sent before the user asked"
    );
    stage.click(1248., 809.);
    let sent = stage.github.sent();
    let (path, review) = sent.first().expect("the review was not sent");
    assert_eq!((path.as_str(), sent.len()), ("/pulls/42/reviews", 1));
    assert_eq!(review["body"], "nice work");
    let comment = serde_json::json!({
        "path": "src/theme.js", "line": 3, "side": "RIGHT", "body": "too bright",
    });
    assert_eq!(review["comments"], serde_json::json!([comment]));
    stage.click(1356., 146.);
    stage.window(|window, cx| {
        let hosted = hosted_remotes(Session::global(cx).read(cx)).remove(0);
        let source = Some("feature/palette".to_owned());
        new_pull_request::open(
            NewRequest {
                source,
                ..NewRequest::new(hosted)
            },
            window,
            cx,
        );
    });
    stage.write("A new palette");
    stage.shot("pull-request-new");
    // Without the push, which would reach the network.
    stage.click(471., 730.);
    stage.click(902., 798.);
    let sent = stage.github.sent();
    assert_eq!(sent.len(), 2, "the pull request was not created: {sent:?}");
    assert_eq!(sent[1].1["title"], "A new palette");
    assert_eq!(
        (&sent[1].1["head"], &sent[1].1["base"]),
        (&"feature/palette".into(), &"main".into())
    );
    stage.shot("pull-request-created");
}

fn comparisons() {
    let mut stage = Stage::new();
    let (source, target) = ("main".to_owned(), "feature/palette".to_owned());
    stage.window(|_, cx| menus::show_screen(Screen::CompareBranches { source, target }, cx));
    stage.shot("compare-branches");
    stage.window(|_, cx| menus::show_screen(Screen::Reflog, cx));
    stage.shot("reflog");
}

#[cfg(unix)]
fn agents() {
    let mut stage = Stage::new();
    let directory = stage.path().parent().unwrap().join("agent-worktree");
    let repository = stage.path();
    git(
        &repository,
        &["worktree", "add", "-q", "-b", "side", "../side"],
    );
    let id = stage.window(|_, cx| {
        let task = NewTask {
            title: "Refresh the palette".to_owned(),
            prompt: "Use calmer colors".to_owned(),
            agent: AgentKind::Codex,
            setup: None,
        };
        let worktree = NewWorktree {
            branch: Some("agent/palette".to_owned()),
            existing_branch: false,
            base: None,
            directory: Some(directory),
        };
        Services::get(cx)
            .agents
            .start_in_new_worktree(&repository, task, worktree)
            .unwrap()
    });
    session(&mut stage, |session, window, cx| {
        session.show_agents = true;
        session.show_agent(Some(id.clone()), cx);
        session.refresh(None, window, cx);
    });
    stage.shot("agents");
    // The arrows move the edge of the drawer.
    let height = |stage: &mut Stage| stage.window(|_, cx| Preferences::get(cx).drawer_height);
    let before = height(&mut stage);
    stage.click(675., 576.);
    stage.key("up");
    assert_eq!(height(&mut stage), before + 16.);
    // Without a task to do nothing starts.
    stage.click(137., 799.);
    stage.write("Empty");
    stage.shot("agents-form");
    stage.key("enter");
    stage.shot("agents-form-refused");
    let open = stage.window(|window, cx| window.has_active_dialog(cx));
    assert!(open, "a session without a task was accepted");
    stage.close_dialogs();
    let text = stage.window(|_, cx| Services::get(cx).agents.terminal(&id).unwrap().text());
    assert!(text.contains("Reading src/theme.js"), "{text}");
    let closed = stage.window(|window, cx| can_leave(window, cx, |_, _| ()));
    assert!(!closed, "the window closes while an agent works");
    stage.shot("agents-quit");
    stage.close_dialogs();
    stage.window(|_, cx| {
        Services::get(cx)
            .agents
            .shutdown(std::time::Duration::from_millis(200))
    });
}

/// Without a repository there is only the welcome, and the keyboard is enough
/// to choose how to add one.
fn welcome() {
    let mut stage = Stage::new();
    let path = stage.path();
    session(&mut stage, |session, window, cx| {
        session.close_repository(&path, window, cx);
    });
    let empty = stage.shot("welcome");
    let open = |stage: &mut Stage| stage.window(|window, cx| window.has_active_dialog(cx));
    stage.window(menus::add_repository);
    let first = stage.shot("welcome-add");
    assert!(first != empty, "no way to add a repository");
    stage.key("tab");
    assert!(stage.shot("welcome-add-second") != first, "no focus to see");
    // The second way asks for the address.
    stage.key("enter");
    assert!(open(&mut stage), "Enter chose nothing");
    assert!(stage.shot("welcome-clone") != first);
}

/// Several branches at once, and what the keys do with them.
fn sidebar() {
    let mut stage = Stage::new();
    let path = stage.path();
    // The remote is behind one branch and ahead of another.
    git(&path, &["init", "-q", "--bare", "../origin.git"]);
    git(&path, &["remote", "add", "origin", "../origin.git"]);
    let (main, known) = ("main~1:refs/heads/main", "main:refs/heads/known");
    git(&path, &["push", "-q", "origin", main, known]);
    git(&path, &["branch", "-q", "-u", "origin/main", "main"]);
    let known = ["branch", "-q", "-u", "origin/known", "feature/known-branch"];
    git(&path, &known);
    session(&mut stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    let plain = stage.shot("sidebar");
    let screen =
        |stage: &mut Stage| stage.window(|_, cx| Session::global(cx).read(cx).screen.clone());
    // The first one chosen is the source.
    stage.click(150., 449.);
    stage.also_click(150., 345.);
    let two = stage.shot("sidebar-two");
    assert!(two != plain, "no bar for the chosen branches");
    stage.click(150., 595.);
    let (source, target) = ("feature/known-branch".to_owned(), "main".to_owned());
    let compared = Screen::CompareBranches { source, target };
    assert_eq!(screen(&mut stage), compared);
    session(&mut stage, |session, _, cx| {
        session.show_screen(Screen::Workspace, cx);
    });
    stage.click(150., 561.);
    stage.shot("sidebar-pulled");
    let pulled = [
        "merge-base",
        "--is-ancestor",
        "main",
        "feature/known-branch",
    ];
    git(&path, &pulled);
    stage.click(150., 449.);
    stage.also_click(150., 413.);
    let chosen = stage.shot("sidebar-chosen");
    stage.key("escape");
    let escaped = stage.shot("sidebar-escape");
    assert!(escaped != chosen, "Escape keeps the selection");
    // What is not merged asks once more.
    stage.click(150., 449.);
    stage.also_click(150., 485.);
    stage.click(150., 629.);
    stage.shot("sidebar-delete");
    stage.key("enter");
    stage.shot("sidebar-force");
    let names = |stage: &mut Stage| {
        let mut names = Vec::new();
        session(stage, |session, _, _| {
            let branches = session.branches.branches.iter();
            names = branches.map(|branch| branch.name.clone()).collect();
        });
        names.join(" ")
    };
    let left = "feature/fluid-workspace feature/palette main origin/known origin/main";
    assert_eq!(names(&mut stage), left);
    // The answer that changes nothing comes first.
    stage.key("tab");
    stage.key("enter");
    let left = "feature/fluid-workspace main origin/known origin/main";
    assert_eq!(names(&mut stage), left);
    stage.shot("sidebar-deleted");
}

/// Six repositories: four tabs and a menu for the others.
fn tabs() {
    let mut stage = Stage::new();
    let parent = stage.path().parent().unwrap().to_path_buf();
    let names = ["alpha", "beta", "gamma", "delta", "epsilon"];
    let paths = names.map(|name| {
        let path = parent.join(name);
        std::fs::create_dir_all(&path).unwrap();
        git(&path, &["init", "-q", "-b", "main"]);
        path
    });
    let order = |stage: &mut Stage| {
        let mut names = Vec::new();
        session(stage, |session, _, _| {
            let entries = session.entries.iter();
            names = entries.map(|entry| entry.name.clone()).collect();
        });
        names.join(" ")
    };
    let open = |stage: &mut Stage| {
        let mut name = String::new();
        session(stage, |session, _, _| {
            name = session
                .path()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
        });
        name
    };
    session(&mut stage, |session, window, cx| {
        session.import(paths.to_vec(), window, cx);
    });
    assert_eq!(order(&mut stage), "repo alpha beta gamma delta epsilon");
    assert_eq!(open(&mut stage), "alpha", "the first new one opens");
    // The last one is found in the menu and takes the fourth place.
    let bar = stage.shot("tabs");
    stage.click(565., 27.);
    let menu = stage.shot("tabs-menu");
    assert!(menu != bar, "no menu for the other tabs");
    stage.write("psi");
    assert!(
        stage.shot("tabs-search") != menu,
        "the menu does not search"
    );
    stage.click(450., 113.);
    assert_eq!(open(&mut stage), "epsilon");
    assert_eq!(order(&mut stage), "repo alpha beta epsilon gamma delta");
    let chosen = stage.shot("tabs-chosen");
    // The second tab goes after the third one.
    stage.carry((190., 27.), (375., 27.));
    assert!(
        stage.shot("tabs-drag") != chosen,
        "no sign of where it goes"
    );
    stage.release();
    assert_eq!(order(&mut stage), "repo beta alpha epsilon gamma delta");
    assert_eq!(open(&mut stage), "epsilon", "moving is not choosing");
    // It is the third one now, and the keyboard brings it back.
    stage.click(310., 27.);
    assert_eq!(open(&mut stage), "alpha");
    stage.key("alt-left");
    stage.key("alt-left");
    assert_eq!(order(&mut stage), "alpha repo beta epsilon gamma delta");
    // A pinned tab comes first and stays apart from the others.
    let beta = paths[1].canonicalize().unwrap();
    session(&mut stage, |session, _, cx| session.pin_tab(&beta, cx));
    assert_eq!(order(&mut stage), "beta alpha repo epsilon gamma delta");
    stage.shot("tabs-pinned");
    stage.carry((190., 27.), (40., 27.));
    stage.release();
    assert_eq!(order(&mut stage), "beta alpha repo epsilon gamma delta");
    let pinned = |stage: &mut Stage| stage.window(|_, cx| Preferences::get(cx).is_pinned(&beta));
    assert!(pinned(&mut stage));
    session(&mut stage, |session, window, cx| {
        session.close_repository(&beta, window, cx);
    });
    assert_eq!(order(&mut stage), "alpha repo epsilon gamma delta");
    assert!(!pinned(&mut stage), "a closed tab is still pinned");
}
