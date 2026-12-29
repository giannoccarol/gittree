//! What happens in every screen, and what it looks like.

use super::fixture::{Stage, git};
use super::github::{AI_BODY, AI_TITLE};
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
use gittree_services::ai::{AiProvider, AiSettings};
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
    ("commit_composer", commit_composer),
    ("merge_window", merge_window),
    ("resolver", resolver),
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
        selected_text(&mut stage, (424., 433.), (560., 453.)),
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
fn use_ai(stage: &mut Stage) {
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
