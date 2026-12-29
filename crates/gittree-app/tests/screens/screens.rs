//! What happens in every screen, and what it looks like.

use super::fixture::{Stage, git};
use gittree_app::app;
use gittree_app::preferences::{
    Appearance, GitProfile, InspectorState, LanguageCode, Preferences, WorkspaceMode,
};
use gittree_app::services::{ServiceEvent, Services};
use gittree_app::session::{Screen, Session, SessionEvent, Target};
use gittree_app::ui::Translated;
use gittree_app::views::menus;
use gittree_app::views::new_pull_request::{self, NewRequest};
use gittree_app::views::pull_requests::hosted_remotes;
use gittree_app::views::search;
use gittree_app::views::shell::can_leave;
use gittree_core::git::{BranchKind, MergeStrategy};
use gittree_core::remote_url::Provider;
use gittree_services::agents::{AgentKind, NewTask, NewWorktree};
use gittree_services::updates::{Package, UpdateState, UpdateStatus};
use gpui::AppContext;
use gpui_component::WindowExt;
use gpui_component::input::InputState;
use std::cell::Cell;
use std::rc::Rc;

pub const ALL: [(&str, fn()); 11] = [
    ("history", history),
    ("changes", changes),
    ("dialogs", dialogs),
    ("settings", settings),
    ("settings_window", settings_window),
    ("schedule_and_updates", schedule_and_updates),
    ("merge_and_conflicts", merge_and_conflicts),
    ("pull_requests", pull_requests),
    ("pull_request_accounts", pull_request_accounts),
    ("comparisons", comparisons),
    ("agents", agents),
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

/// The keyboard, the last page, the size, and what is left without a
/// repository.
fn settings_window() {
    let mut stage = Stage::new();
    stage.window(|window, cx| menus::open_settings(None, window, cx));
    let appearance = stage.shot("settings-first");
    // The close button has the focus. Nine pages, then the first switch.
    stage.window(|window, cx| {
        window.close_all_dialogs(cx);
        menus::open_settings(Some("toolbar"), window, cx);
    });
    let gitflow = |stage: &mut Stage| stage.window(|_, cx| Preferences::get(cx).toolbar.gitflow);
    assert!(gitflow(&mut stage));
    for _ in 0..10 {
        stage.key("tab");
    }
    stage.shot("settings-focus");
    stage.key("space");
    assert!(!gitflow(&mut stage), "Space does not turn the switch");
    stage.key("enter");
    assert!(gitflow(&mut stage), "Enter does not turn the switch");
    // Back to the page of the remotes.
    for _ in 0..5 {
        stage.key("shift-tab");
    }
    stage.key("enter");
    stage.close_dialogs();
    stage.window(|window, cx| menus::open_settings(None, window, cx));
    let last = stage.shot("settings-last");
    assert!(last != appearance, "always the first page");
    stage.close_dialogs();
    stage.window(|window, cx| menus::open_settings(Some("remotes"), window, cx));
    let remotes = stage.shot("settings-remotes-direct");
    assert!(last == remotes, "not the page of the last time");

    // The corner. The dialog stays in the middle, also far outside.
    stage.drag((1205., 805.), (1020., 700.));
    let small = stage.shot("settings-small");
    assert!(small != remotes, "the corner does nothing");
    stage.close_dialogs();
    stage.window(|window, cx| menus::open_settings(None, window, cx));
    assert!(stage.shot("settings-small-again") == small, "not the size");
    stage.drag((1015., 695.), (1439., 899.));
    let open = stage.window(|window, cx| window.has_active_dialog(cx));
    assert!(open, "the end of the drag closed the settings");
    assert!(stage.shot("settings-large") != small);
    stage.close_dialogs();

    agent_limit(&mut stage);
    git_profiles(&mut stage);
    placeholders(&mut stage);

    let path = stage.path();
    session(&mut stage, |session, window, cx| {
        session.close_repository(&path, window, cx)
    });
    stage.window(|window, cx| menus::open_settings(Some("remotes"), window, cx));
    let asked = stage.shot("settings-without-repository");
    stage.close_dialogs();
    stage.window(|window, cx| menus::open_settings(Some("about"), window, cx));
    let about = stage.shot("settings-without-repository");
    assert!(asked == about, "another page than About");
}

fn agent_limit(stage: &mut Stage) {
    let limit = |stage: &mut Stage| {
        stage.window(|_, cx| Services::get(cx).agents.settings().max_concurrent)
    };
    stage.window(|window, cx| menus::open_settings(Some("agents"), window, cx));
    let before = limit(stage);
    stage.shot("settings-limit");
    // The plus, then the number.
    stage.click(1344., 383.);
    assert_eq!(limit(stage), before + 1);
    stage.click(1296., 383.);
    stage.key("ctrl-a");
    stage.write("12");
    assert_eq!(limit(stage), 12);
    stage.key("ctrl-a");
    stage.write("99");
    assert_eq!(limit(stage), 12, "99 is out of range");
    // Only an active window says that a field was left.
    stage.window(|window, _| window.activate_window());
    stage.key("tab");
    assert_eq!(limit(stage), 32, "the field keeps what is out of range");
    stage.close_dialogs();
}

/// The author of the repository stays in the list when another one is used.
fn git_profiles(stage: &mut Stage) {
    let work = GitProfile {
        label: "Work".to_owned(),
        name: "Ada Lovelace".to_owned(),
        email: "ada@example.com".to_owned(),
        detected: false,
    };
    stage.preferences(|preferences| preferences.profiles = vec![work]);
    stage.window(|window, cx| menus::open_settings(Some("accounts"), window, cx));
    let names = |stage: &mut Stage| {
        let profiles = stage.window(|_, cx| Preferences::get(cx).profiles.clone());
        let names = profiles.into_iter().map(|profile| profile.name);
        names.collect::<Vec<_>>()
    };
    assert_eq!(names(stage), ["Ada Lovelace", "GitTree Tests"]);
    stage.shot("settings-profiles");
    // Use the first one for the repository.
    stage.click(1256., 256.);
    let path = stage.path();
    let used = std::process::Command::new("git")
        .current_dir(&path)
        .args(["config", "--local", "user.name"])
        .output()
        .unwrap();
    assert_eq!(used.stdout, b"Ada Lovelace\n");
    assert_eq!(names(stage), ["Ada Lovelace", "GitTree Tests"]);
    stage.shot("settings-profile-used");
    stage.close_dialogs();
}

/// What an empty field says follows the language.
fn placeholders(stage: &mut Stage) {
    let field = stage.window(|window, cx| {
        cx.new(|cx| InputState::new(window, cx).translated("sidebar.filter", window, cx))
    });
    let shown = |stage: &mut Stage| {
        stage.window(|_, cx| field.read(cx).presentation().placeholder().to_string())
    };
    let english = shown(stage);
    stage.preferences(|preferences| preferences.language = Some(LanguageCode::Italian));
    assert_ne!(shown(stage), english);
    stage.preferences(|preferences| preferences.language = Some(LanguageCode::English));
    assert_eq!(shown(stage), english);
}

fn schedule_and_updates() {
    let mut stage = Stage::new();
    let path = stage.path();
    let server = path.with_file_name("server.git");
    let url = server.to_string_lossy().into_owned();
    git(&path, &["clone", "-q", "--bare", ".", &url]);
    git(&path, &["remote", "add", "origin", &url]);
    session(&mut stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    let fetched = |path: &std::path::Path| path.join(".git/FETCH_HEAD").exists();
    let next = |stage: &mut Stage| {
        let path = stage.path();
        stage.window(|_, cx| Preferences::get(cx).repository(&path).next_fetch)
    };
    let now = || jiff::Timestamp::now().as_second();
    let plan = |stage: &mut Stage, next| {
        let path = stage.path();
        stage.preferences(|preferences| {
            let repository = preferences.repositories.entry(path).or_default();
            repository.auto_fetch = Some(60);
            repository.next_fetch = Some(next);
        });
    };
    // Not yet.
    plan(&mut stage, now() + 600);
    stage.wait(35);
    assert!(!fetched(&path), "the fetch did not wait");
    // It was due while GitTree was closed.
    plan(&mut stage, now() - 600);
    stage.wait(35);
    assert!(fetched(&path), "a missed fetch did not run");
    assert!(next(&mut stage) > Some(now() + 3000));
    // A failure is said, and the next try waits too.
    std::fs::remove_dir_all(&server).unwrap();
    let quiet = stage.shot("fetch-quiet");
    plan(&mut stage, now() - 600);
    stage.wait(35);
    assert!(stage.shot("fetch-failed") != quiet, "nothing says it");
    assert!(next(&mut stage) > Some(now() + 3000));

    let mut shown = Vec::new();
    for (name, package) in [
        ("update-package", Package::Deb),
        ("update-image", Package::AppImage),
    ] {
        for status in [UpdateStatus::Idle, UpdateStatus::Downloaded] {
            let state = UpdateState {
                status,
                current: semver::Version::new(2, 0, 0),
                available: Some(semver::Version::new(2, 1, 0)),
                error: None,
                package,
            };
            stage.window(|window, cx| {
                app::service_event(ServiceEvent::Update(state), window, cx);
            });
        }
        shown.push(stage.shot(name));
        stage.window(|window, cx| menus::open_settings(Some("about"), window, cx));
        stage.shot(&format!("{name}-about"));
        stage.close_dialogs();
    }
    assert!(shown[0] != shown[1], "every package has the same button");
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

/// Providers that cannot be used, a refused token, and rows from the keyboard.
fn pull_request_accounts() {
    let mut stage = Stage::new();
    let url = "https://github.com/acme/gittree.git";
    git(&stage.path(), &["remote", "add", "origin", url]);
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::PullRequests, window, cx);
        session.refresh(None, window, cx);
    });
    let signed_out = stage.shot("pulls-before");
    // GitLab, which no remote uses.
    stage.click(440., 213.);
    let chosen = stage.window(|_, cx| Preferences::get(cx).pull_request_provider.clone());
    assert_eq!(chosen, None);
    // Connect.
    stage.click(860., 260.);
    stage.shot("pulls-token");
    stage.write("a-wrong-token");
    stage.key("enter");
    assert!(stage.shot("pulls-refused") != signed_out, "no reason");

    stage.window(|_, cx| {
        let hosting = Services::get(cx).hosting.clone();
        hosting
            .set_token(Provider::GitHub, "a-token-for-the-tests", None)
            .unwrap();
        Session::global(cx).update(cx, |_, cx| cx.emit(SessionEvent::Accounts));
    });
    let seen = Rc::new(Cell::new(0));
    let number = seen.clone();
    let listening = stage.window(|_, cx| {
        cx.subscribe(&Session::global(cx), move |_, event, _| {
            if let SessionEvent::Inspect(Target::PullRequest(_, pull)) = event {
                number.set(pull.number);
            }
        })
    });
    stage.click(600., 325.);
    assert_eq!(seen.get(), 42);
    stage.key("tab");
    stage.shot("pulls-focus");
    stage.key("enter");
    assert_eq!(seen.get(), 41, "Enter does not open the next row");
    drop(listening);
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
