//! What happens in every screen, and what it looks like.

use super::fixture::{Stage, git};
use super::github::{AI_BODY, AI_TITLE};
use gittree_app::app;
use gittree_app::preferences::{
    Appearance, GitProfile, InspectorState, LanguageCode, Preferences, WorkspaceMode,
};
use gittree_app::services::{ServiceEvent, Services};
use gittree_app::session::{RemoteAction, Screen, Session, SessionEvent, Target};
use gittree_app::ui::{Question, Translated};
use gittree_app::views::menus;
use gittree_app::views::new_pull_request::{self, NewRequest};
use gittree_app::views::pull_requests::hosted_remotes;
use gittree_app::views::search;
use gittree_app::views::shell::can_leave;
use gittree_core::git::{BranchKind, MergeStrategy};
use gittree_core::remote_url::Provider;
use gittree_services::agents::{AgentKind, NewTask, NewWorktree};
use gittree_services::ai::{AiProvider, AiSettings};
use gittree_services::updates::{Package, UpdateState, UpdateStatus};
use gpui::AppContext;
use gpui_component::WindowExt;
use gpui_component::input::InputState;
use gpui_component::scroll::ScrollbarMode;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const ALL: [(&str, fn()); 22] = [
    ("history", history),
    ("changes", changes),
    ("files_by_themselves", files_by_themselves),
    ("narrow", narrow),
    ("first_image", first_image),
    ("author", author),
    ("dialogs", dialogs),
    ("settings", settings),
    ("settings_window", settings_window),
    ("schedule_and_updates", schedule_and_updates),
    ("merge_and_conflicts", merge_and_conflicts),
    ("pull_requests", pull_requests),
    ("pull_request_accounts", pull_request_accounts),
    ("comparisons", comparisons),
    ("wide", wide),
    ("agents", agents),
    ("welcome", welcome),
    ("sidebar", sidebar),
    ("tabs", tabs),
    ("commit_composer", commit_composer),
    ("merge_window", merge_window),
    ("resolver", resolver),
];

pub fn session(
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

/// The author of the commits, from the changes and from the settings.
fn author() {
    let mut stage = Stage::new();
    let used = |stage: &Stage| {
        let output = std::process::Command::new("git")
            .current_dir(stage.path())
            .args(["config", "--local", "user.name"])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::Changes, window, cx);
    });
    stage.shot("author-changes");
    stage.click(1013., 657.);
    stage.shot("author-dialog");
    stage.key(select_all());
    stage.write("Ada Lovelace");
    stage.key("enter");
    stage.shot("author-saved");
    assert_eq!(used(&stage), "Ada Lovelace");

    let profile = GitProfile {
        label: "Work".to_owned(),
        name: "Grace Hopper".to_owned(),
        email: "grace@example.com".to_owned(),
        detected: false,
    };
    stage.preferences(|preferences| preferences.profiles = vec![profile]);
    stage.window(|window, cx| menus::open_settings(Some("accounts"), window, cx));
    stage.shot("author-profiles");
    stage.click(1050., 322.);
    stage.shot("author-profile-used");
    assert_eq!(used(&stage), "Grace Hopper");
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

/// The clock of the timers stands still, so only the notice of the system can
/// bring the file.
fn files_by_themselves() {
    let mut stage = Stage::new();
    let known = |stage: &mut Stage, name: &str| {
        let mut found = false;
        stage.window_now(|_, cx| {
            let tree = Session::global(cx).read(cx).worktree.clone();
            found = tree.is_some_and(|tree| tree.files.iter().any(|file| file.path == name));
        });
        found
    };
    stage.window(|window, _| window.activate_window());
    let arrives = |stage: &mut Stage, name: &str| {
        let end = Instant::now() + Duration::from_secs(20);
        while !known(stage, name) && Instant::now() < end {
            stage.work_now();
        }
        known(stage, name)
    };
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::Changes, window, cx);
    });
    std::fs::write(stage.path().join("by-itself.txt"), "1\n").unwrap();
    assert!(arrives(&mut stage, "by-itself.txt"));
    // Away from the changes nobody looks.
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::History, window, cx);
    });
    std::fs::write(stage.path().join("unseen.txt"), "1\n").unwrap();
    stage.settle();
    assert!(!known(&mut stage, "unseen.txt"));
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::Changes, window, cx);
    });
    assert!(arrives(&mut stage, "unseen.txt"));
}

/// The smallest window with the narrowest columns: nothing is cut.
fn narrow() {
    let mut stage = Stage::of_size(1240., 780.);
    stage.preferences(|preferences| preferences.sidebar_width = 220.);
    session(&mut stage, |session, window, cx| {
        session.set_mode(WorkspaceMode::Changes, window, cx);
    });
    stage.shot("narrow");
    stage.preferences(|preferences| preferences.inspector_width = 420.);
    stage.shot("narrow-icons");
    stage.preferences(|preferences| {
        preferences.inspector_width = 340.;
        preferences.language = Some(LanguageCode::Italian);
    });
    stage.window(|_, cx| {
        let language = Preferences::get(cx).language();
        gittree_app::i18n::set_language(language, cx);
    });
    stage.shot("narrow-it");
}

/// What was read while there was no window is in its first image.
fn first_image() {
    let mut stage = Stage::new();
    stage.read_ahead();
    let mut loaded = false;
    stage.open_again();
    stage.window_now(|_, cx| loaded = Session::global(cx).read(cx).loaded);
    assert!(loaded, "the window waited for Git");
    stage.shot("first-image");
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
        let shown = stage.shot(name);
        assert!(shown != plain, "{name} is not on the screen");
        if name == "gitflow" {
            // The half that ends a branch.
            stage.click(580., 311.);
            assert!(stage.shot("gitflow-finish") != shown);
        }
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
    stage.shot("settings-remote");
    stage.close_dialogs();
    stage.window(|window, cx| menus::open_settings(Some("auto-fetch"), window, cx));
    stage.shot("settings-fetch-from");
    stage.close_dialogs();
    // A provider with a key has more rows.
    use_ai(&mut stage);
    stage.window(|window, cx| menus::open_settings(Some("ai"), window, cx));
    stage.shot("settings-ai-key");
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

    // A scrollbar that fades away is not the same in two pictures.
    stage.window(|_, cx| {
        gpui_component::Theme::global_mut(cx).scrollbar_mode = ScrollbarMode::Always
    });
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

fn select_all() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    }
}

fn agent_limit(stage: &mut Stage) {
    let limit = |stage: &mut Stage| {
        stage.window(|_, cx| Services::get(cx).agents.settings().max_concurrent)
    };
    stage.window(|window, cx| menus::open_settings(Some("agents"), window, cx));
    let before = limit(stage);
    stage.shot("settings-limit");
    // The arrow up, then the number.
    stage.click(1131., 376.);
    assert_eq!(limit(stage), before + 1);
    stage.click(1092., 383.);
    stage.key(select_all());
    stage.write("12");
    assert_eq!(limit(stage), 12);
    stage.key(select_all());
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
    stage.click(1048., 254.);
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
    stage.click(889., 482.);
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
    stage.click(385., 678.);
    stage.write("too bright");
    stage.shot("pull-request-comment");
    stage.click(930., 560.);
    stage.wheel(850., 780., 20.);
    stage.click(850., 640.);
    stage.write("nice work");
    stage.shot("pull-request-review");
    assert!(
        stage.github.sent().is_empty(),
        "the review was sent before the user asked"
    );
    stage.click(1327., 801.);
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
    stage.click(473., 747.);
    stage.click(902., 815.);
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
    stage.click(905., 248.);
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
    let show = |stage: &mut Stage, screen| stage.window(|_, cx| menus::show_screen(screen, cx));
    let shown = |stage: &mut Stage| {
        stage.settle();
        stage.window(|_, cx| Session::global(cx).read(cx).screen.clone())
    };
    let (source, target) = ("main".to_owned(), "feature/palette".to_owned());
    let branches = Screen::CompareBranches { source, target };
    show(&mut stage, branches.clone());
    stage.shot("compare-branches");
    // Its commit is chosen behind the comparison, which stays.
    stage.click(600., 200.);
    assert_eq!(shown(&mut stage), branches);
    let names = ["main", "feature/palette", "feature/fluid-workspace"];
    let names = names.map(ToOwned::to_owned).to_vec();
    show(&mut stage, Screen::CompareMatrix(names));
    stage.shot("compare-matrix");
    let hash = |name| stage.rev_parse(name);
    let commits = Screen::CompareCommits(hash("main"), hash("feature/palette"));
    show(&mut stage, commits);
    stage.shot("compare-commits");
    stage.click(150., 112.);
    stage.shot("compare-commits-file");
    show(&mut stage, Screen::Reflog);
    stage.wheel(700., 120., 0.);
    stage.shot("reflog");
    // The branch is created at an entry, and the reflog closes.
    stage.click(1365., 102.);
    stage.write("recovered");
    stage.shot("reflog-branch");
    stage.key("enter");
    assert_eq!(shown(&mut stage), Screen::Workspace);
    assert_eq!(stage.rev_parse("recovered"), stage.rev_parse("main"));
    stage.shot("reflog-done");
    commit_menu(&mut stage);
}

/// In a wide window the panel in the middle has its title.
fn wide() {
    let mut stage = Stage::of_size(1680., 940.);
    let still = stage.shot("wide");
    stage.preferences(|preferences| preferences.sidebar_open = false);
    stage.settle();
    stage.preferences(|preferences| preferences.sidebar_open = true);
    assert!(
        stage.shot("wide-again") == still,
        "the sidebar did not settle"
    );
    session(&mut stage, |session, _, _| {
        session.ended = Some((RemoteAction::Push, true));
        if let Some(status) = &mut session.status {
            (status.ahead, status.behind) = (2, 12);
        }
        session.update.available = Some("9.9.9".parse().unwrap());
        session.update.status = UpdateStatus::Available;
    });
    stage.window(|window, _| window.refresh());
    stage.shot("wide-update");
}

/// The menu of a commit says at once why something cannot be done.
fn commit_menu(stage: &mut Stage) {
    stage.right_click(700., 365.);
    stage.shot("commit-menu-blocked");
    stage.key("escape");
    git(&stage.path(), &["stash", "-q", "-u"]);
    session(stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    stage.settle();
    stage.right_click(700., 291.);
    stage.shot("commit-menu");
    // Rebase, whose preview is confirmed with Enter.
    stage.click(845., 489.);
    stage.shot("commit-preview");
    stage.key("enter");
    stage.shot("commit-rebased");
    assert_eq!(stage.rev_parse("HEAD"), stage.rev_parse("feature/palette"));
    let screen = stage.window(|_, cx| Session::global(cx).read(cx).screen.clone());
    assert_eq!(screen, Screen::Conflicts, "both sides change the colors");
    question(stage);
}

/// Enter agrees to a question, and a click next to it does not.
fn question(stage: &mut Stage) {
    let answers = std::rc::Rc::new(std::cell::Cell::new(0));
    let ask = |stage: &mut Stage| {
        let answers = answers.clone();
        stage.window(|window, cx| {
            let question = Question {
                title: "Throw it away?".into(),
                message: "What is not committed is lost.".into(),
                action: "Throw away".into(),
                danger: true,
            };
            question.ask(window, cx, move |_, _| answers.set(answers.get() + 1));
        });
        stage.settle();
    };
    ask(stage);
    stage.shot("question");
    stage.click(200., 200.);
    let open = |stage: &mut Stage| stage.window(|window, cx| window.has_active_dialog(cx));
    assert!(!open(stage));
    assert_eq!(answers.get(), 0);
    ask(stage);
    stage.key("enter");
    stage.settle();
    assert!(!open(stage));
    assert_eq!(answers.get(), 1);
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
    stage.key("enter");
    let left = "feature/fluid-workspace main origin/known origin/main";
    assert_eq!(names(&mut stage), left);
    stage.shot("sidebar-deleted");
}

/// Six repositories: four tabs and a menu for the others.
fn tabs() {
    // On macOS the buttons of the system come before the tabs.
    let moved = if cfg!(target_os = "macos") { 64. } else { 0. };
    let at = |x: f32| x + moved;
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
    stage.click(at(565.), 27.);
    let menu = stage.shot("tabs-menu");
    assert!(menu != bar, "no menu for the other tabs");
    stage.write("psi");
    assert!(
        stage.shot("tabs-search") != menu,
        "the menu does not search"
    );
    stage.click(at(450.), 113.);
    assert_eq!(open(&mut stage), "epsilon");
    assert_eq!(order(&mut stage), "repo alpha beta epsilon gamma delta");
    let chosen = stage.shot("tabs-chosen");
    // The second tab goes after the third one.
    stage.carry((at(190.), 27.), (at(375.), 27.));
    assert!(
        stage.shot("tabs-drag") != chosen,
        "no sign of where it goes"
    );
    stage.release();
    assert_eq!(order(&mut stage), "repo beta alpha epsilon gamma delta");
    assert_eq!(open(&mut stage), "epsilon", "moving is not choosing");
    // It is the third one now, and the keyboard brings it back.
    stage.click(at(310.), 27.);
    assert_eq!(open(&mut stage), "alpha");
    stage.key("alt-left");
    stage.key("alt-left");
    assert_eq!(order(&mut stage), "alpha repo beta epsilon gamma delta");
    // A pinned tab comes first and stays apart from the others.
    let beta = paths[1].canonicalize().unwrap();
    session(&mut stage, |session, _, cx| session.pin_tab(&beta, cx));
    assert_eq!(order(&mut stage), "beta alpha repo epsilon gamma delta");
    stage.shot("tabs-pinned");
    stage.carry((at(190.), 27.), (at(40.), 27.));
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

/// The composer keeps every choice, and Enter commits.
fn commit_composer() {
    let mut stage = Stage::new();
    let path = stage.path();
    let read = |arguments: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&path)
            .args(arguments)
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let head = read(&["rev-parse", "HEAD"]);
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
    // The hunk is shown where it went.
    stage.click(1359., 222.);
    assert_eq!(
        read(&["diff", "--cached", "--name-only"]),
        "README.md\nsrc/staged.js"
    );
    stage.shot("composer-hunk-staged");
    let short = body_bottom(&mut stage);
    stage.drag((1051., 773.), (1051., 830.));
    assert!(
        body_bottom(&mut stage) != short,
        "the description is as before"
    );
    stage.drag((1051., 773.), (1051., 700.));
    use_ai(&mut stage);
    stage.click(887., 657.);
    stage.shot("composer-explained");
    assert_eq!(
        selected_text(&mut stage, (300., 633.), (440., 652.)),
        AI_BODY
    );
    // Without a summary Commit shows where to write it.
    stage.click(1008., 829.);
    stage.shot("composer-no-summary");
    assert_eq!(read(&["rev-parse", "HEAD"]), head);
    stage.write("a message");
    stage.click(402., 798.);
    let saved = |stage: &mut Stage| stage.window(|_, cx| Preferences::get(cx).repository(&path));
    let draft = saved(&mut stage);
    assert_eq!(draft.commit_draft.unwrap().0, "a message");
    assert!(draft.commit_choices.signoff);
    stage.click(600., 699.);
    stage.key("enter");
    stage.shot("composer-committed");
    let message = read(&["log", "-1", "--format=%B"]);
    assert!(message.starts_with("a message"), "{message}");
    assert!(message.contains("Signed-off-by"), "{message}");
    let draft = saved(&mut stage);
    assert_eq!(draft.commit_draft, None);
    assert!(draft.commit_choices.signoff, "the choice was forgotten");
    // Without an identity it asks for one, and then goes on. A computer with
    // a global one has nothing to ask.
    let asks = read(&["config", "--global", "user.name"]).is_empty();
    git(&path, &["config", "--unset", "user.name"]);
    git(&path, &["add", "dirty.txt"]);
    session(&mut stage, |session, window, cx| {
        cx.emit(SessionEvent::Identity);
        session.refresh(None, window, cx);
    });
    stage.click(738., 657.);
    stage.click(600., 699.);
    stage.key("enter");
    let open = stage.window(|window, cx| window.has_active_dialog(cx));
    assert_eq!(open, asks);
    if asks {
        stage.write("Somebody");
        stage.shot("composer-identity");
        stage.key("enter");
        assert_eq!(read(&["log", "-1", "--format=%an"]), "Somebody");
    }
    assert_eq!(read(&["log", "-1", "--format=%s"]), AI_TITLE);
    // The other explanations can be copied too.
    stage.window(|window, cx| menus::explain_file("README.md".into(), head, window, cx));
    stage.shot("explain-file");
    assert_eq!(
        selected_text(&mut stage, (518., 404.), (640., 424.)),
        AI_BODY
    );
    stage.close_dialogs();
    let itself = path.to_str().unwrap();
    git(
        &path,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            itself,
            "lib",
        ],
    );
    session(&mut stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    stage.shot("changes-submodules");
}

/// A strip that crosses the lower border of the description.
fn body_bottom(stage: &mut Stage) -> Vec<u8> {
    let picture = stage.shot("composer-description");
    (1300..1700)
        .flat_map(|y| picture.get_pixel(1200, y).0)
        .collect()
}

/// Its answers come from the tests.
pub fn use_ai(stage: &mut Stage) {
    stage.window(|_, cx| {
        let ai = &Services::get(cx).ai;
        ai.set_settings(AiSettings {
            provider: AiProvider::Anthropic,
            model: "model".into(),
            ..AiSettings::default()
        })
        .unwrap();
        ai.set_key("key-of-the-tests").unwrap();
    });
}

/// Selects from a point to another and copies.
fn selected_text(stage: &mut Stage, from: (f32, f32), to: (f32, f32)) -> String {
    // What was copied before must not pass for this.
    stage.window(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new())));
    stage.drag(from, to);
    stage.key(if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    });
    let copied = stage.window(|_, cx| cx.read_from_clipboard());
    copied.and_then(|item| item.text()).unwrap_or_default()
}

fn output(folder: &std::path::Path, arguments: &[&str]) -> String {
    let mut command = std::process::Command::new("git");
    let output = command.current_dir(folder).args(arguments).output();
    let text = String::from_utf8(output.unwrap().stdout).unwrap();
    text.trim().to_owned()
}

fn screen(stage: &mut Stage) -> Screen {
    stage.window(|_, cx| Session::global(cx).read(cx).screen.clone())
}

fn merge_window() {
    let mut stage = Stage::new();
    let path = stage.path();
    let remote = path.with_file_name("remote.git");
    git(&path, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    git(
        &path,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&path, &["push", "-q", "origin", "main"]);
    let pushed = || output(&remote, &["rev-parse", "main"]);
    let head = || output(&path, &["rev-parse", "main"]);
    session(&mut stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    let open = |stage: &mut Stage, source: &str| {
        let (source, target) = (source.to_owned(), "main".to_owned());
        stage.window(|_, cx| menus::show_screen(Screen::Merge { source, target }, cx));
    };
    open(&mut stage, "feature/known-branch");
    stage.shot("merge-nothing");
    stage.key("escape");
    // The staged file is in the way until it is put aside.
    open(&mut stage, "feature/palette");
    stage.shot("merge-dirty");
    stage.drag((1267., 818.), (1187., 758.));
    stage.shot("merge-smaller");
    let staged = || output(&path, &["diff", "--cached", "--name-only"]);
    assert_eq!(staged(), "src/staged.js");
    stage.click(487., 612.);
    stage.shot("merge-stashed");
    assert_eq!(staged(), "");
    assert_eq!(output(&path, &["stash", "list"]).lines().count(), 2);
    // The merge stops; the push it asked for comes after its last step.
    let before = head();
    stage.click(1122., 736.);
    assert_eq!(screen(&mut stage), Screen::Conflicts);
    assert_eq!(pushed(), before);
    stage.key("i");
    stage.click(1334., 126.);
    stage.click(889., 482.);
    stage.shot("merge-solved");
    stage.click(1375., 856.);
    stage.shot("merge-pushed");
    assert_eq!(screen(&mut stage), Screen::Workspace);
    assert!(head() != before, "nothing was merged");
    assert_eq!(pushed(), head());
    // Without conflicts both happen at once.
    git(&path, &["switch", "-q", "-c", "more"]);
    git(&path, &["commit", "-q", "--allow-empty", "-m", "More"]);
    git(&path, &["switch", "-q", "main"]);
    session(&mut stage, |session, window, cx| {
        session.refresh(None, window, cx)
    });
    open(&mut stage, "more");
    let before = head();
    stage.click(1202., 800.);
    stage.shot("merge-and-push");
    assert_eq!(screen(&mut stage), Screen::Workspace);
    assert!(head() != before, "nothing was merged");
    assert_eq!(pushed(), head());
}

fn resolver() {
    let mut stage = Stage::new();
    let path = stage.path();
    let theme = |color: &str| {
        let text = format!("one\n{color}\n\n2\n3\n4\n5\n6\n7\n8\n9\n{color}\nten\n");
        std::fs::write(path.join("src/theme.js"), text).unwrap();
    };
    let commit = |message: &str| git(&path, &["commit", "-q", "-am", message]);
    git(&path, &["reset", "-q", "--hard"]);
    git(&path, &["clean", "-fdq"]);
    theme("base");
    commit("Base");
    git(&path, &["switch", "-q", "-c", "topic"]);
    theme("first");
    std::fs::write(path.join("README.md"), "topic\n").unwrap();
    commit("First");
    theme("second");
    commit("Second");
    git(&path, &["switch", "-q", "main"]);
    theme("main");
    std::fs::write(path.join("README.md"), "main\n").unwrap();
    commit("Main");
    git(&path, &["switch", "-q", "topic"]);
    let repository = stage.window(|_, cx| Session::global(cx).read(cx).repository.clone().unwrap());
    let stopped = repository.rebase_onto_branch("main");
    assert!(stopped.is_err(), "nothing in conflict");
    let refresh = |stage: &mut Stage| {
        session(stage, |session, window, cx| {
            session.refresh(None, window, cx)
        });
    };
    refresh(&mut stage);
    assert_eq!(screen(&mut stage), Screen::Conflicts);
    stage.shot("resolver");
    // Once it is minimized it stays so.
    stage.key("escape");
    refresh(&mut stage);
    assert_eq!(screen(&mut stage), Screen::Workspace);
    stage.window(|_, cx| menus::show_screen(Screen::Conflicts, cx));
    stage.click(900., 700.);
    stage.write("typed");
    stage.shot("resolver-by-hand");
    // Escape in the text leaves it there.
    stage.key("escape");
    assert_eq!(screen(&mut stage), Screen::Conflicts);
    // The file changed meanwhile: the new text is shown, Undo has the other.
    let select = if cfg!(target_os = "macos") {
        ["cmd-a", "cmd-c"]
    } else {
        ["ctrl-a", "ctrl-c"]
    };
    let text = |stage: &mut Stage| {
        stage.click(1000., 800.);
        select.into_iter().for_each(|keys| stage.key(keys));
        let copied = stage.window(|_, cx| cx.read_from_clipboard());
        copied.and_then(|item| item.text()).unwrap_or_default()
    };
    stage.key(select[0]);
    stage.write("typed");
    assert_eq!(text(&mut stage), "typed");
    std::fs::write(path.join("README.md"), "elsewhere\n").unwrap();
    stage.click(1334., 126.);
    stage.click(889., 482.);
    stage.shot("resolver-changed");
    assert_eq!(text(&mut stage), "elsewhere\n");
    stage.click(1210., 126.);
    assert_eq!(text(&mut stage), "typed");
    // Now it is saved and the next file comes.
    let mark = |stage: &mut Stage| {
        stage.click(1334., 126.);
        stage.click(889., 482.);
    };
    mark(&mut stage);
    assert_eq!(
        std::fs::read_to_string(path.join("README.md")).unwrap(),
        "typed\n"
    );
    // The keys work in the text until somebody writes there.
    stage.click(1000., 800.);
    stage.key("i");
    stage.shot("resolver-next-file");
    stage.key("c");
    mark(&mut stage);
    // The rebase stops again at the second commit.
    let stopped_at = || output(&path, &["log", "-1", "--format=%s", "REBASE_HEAD"]);
    assert_eq!(stopped_at(), "First");
    stage.click(1375., 856.);
    stage.shot("resolver-second-commit");
    assert_eq!(stopped_at(), "Second");
    assert_eq!(screen(&mut stage), Screen::Conflicts);
    // Solved in another program, while something is written here.
    stage.click(1000., 800.);
    stage.write("late");
    std::fs::write(path.join("src/theme.js"), "elsewhere\n").unwrap();
    git(&path, &["add", "src/theme.js"]);
    refresh(&mut stage);
    let kept = stage.shot("resolver-solved-elsewhere");
    assert!(text(&mut stage).contains("late"));
    stage.click(1375., 856.);
    assert!(stage.shot("resolver-late-question") != kept);
    assert_eq!(stopped_at(), "Second");
    stage.click(889., 482.);
    stage.shot("resolver-finished");
    assert_eq!(screen(&mut stage), Screen::Workspace);
    assert_eq!(repository.operation_state().unwrap(), None);
    assert_eq!(output(&path, &["log", "-1", "--format=%s"]), "Second");
    // Giving up also forgets the push.
    let stopped = repository.merge("feature/palette", MergeStrategy::NoFastForward);
    assert!(stopped.is_err(), "nothing in conflict");
    session(&mut stage, |session, window, cx| {
        session.push_after_merge = true;
        session.refresh(None, window, cx);
    });
    assert_eq!(screen(&mut stage), Screen::Conflicts);
    stage.window(menus::abort_operation);
    stage.shot("resolver-abort");
    stage.click(889., 482.);
    assert_eq!(screen(&mut stage), Screen::Workspace);
    assert_eq!(repository.operation_state().unwrap(), None);
    session(&mut stage, |session, _, _| {
        assert!(!session.push_after_merge)
    });
}
