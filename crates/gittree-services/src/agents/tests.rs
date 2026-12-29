use super::*;
use crate::registry::Registry;
use gittree_core::git::exec::GitRunner;
use std::os::unix::fs::PermissionsExt;

struct Fixture {
    root: PathBuf,
    repository: PathBuf,
    workspace: Arc<Workspace>,
    sessions: AgentSessions,
    events: Arc<Mutex<Vec<AgentEvent>>>,
    _directory: tempfile::TempDir,
}

/// The fake agent runs its prompt as a shell script.
const AGENT: &str =
    "#!/bin/sh\nif [ \"$1\" = -- ]; then eval \"$2\"; else echo \"resumed $*\"; fi\n";

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(directory.path()).unwrap();
        let repository = root.join("My App");
        std::fs::create_dir_all(&repository).unwrap();
        let git = GitRunner::new(&repository);
        git.run(&["init", "-q", "-b", "main"]).unwrap();
        git.run(&["config", "user.name", "T"]).unwrap();
        git.run(&["config", "user.email", "t@example.test"])
            .unwrap();
        git.run(&["config", "commit.gpgsign", "false"]).unwrap();
        std::fs::write(repository.join("package-lock.json"), "{}").unwrap();
        git.run(&["add", "."]).unwrap();
        git.run(&["commit", "-q", "-m", "first"]).unwrap();
        let program = root.join("agent");
        std::fs::write(&program, AGENT).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

        let workspace = Arc::new(Workspace::new(Registry::load(root.join("repos.json"))));
        workspace.add(std::slice::from_ref(&repository)).unwrap();
        std::fs::create_dir(root.join("worktrees")).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let launcher = Launcher {
            program: Box::new(move |_| Some(program.clone())),
            environment: Box::new(|| vec![("AGENT_KEY".into(), "from-gittree".into())]),
        };
        let file = root.join("agents.json");
        let notify = move |event| sink.lock().unwrap().push(event);
        let sessions = AgentSessions::new(file, workspace.clone(), launcher, notify);
        sessions.set_worktree_root(&root.join("worktrees")).unwrap();
        Self {
            root,
            repository,
            workspace,
            sessions,
            events,
            _directory: directory,
        }
    }

    fn start(&self, title: &str, prompt: &str) -> Result<String> {
        let task = task(title, prompt);
        self.sessions
            .start_in_new_worktree(&self.repository, task, NewWorktree::default())
    }

    fn wait(&self, id: &str, status: TaskStatus) -> AgentTask {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let task = self.sessions.task(id).unwrap();
            if task.status == status {
                return task;
            }
            assert!(
                Instant::now() < deadline,
                "{task:?} never became {status:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn task(title: &str, prompt: &str) -> NewTask {
    NewTask {
        title: title.into(),
        prompt: prompt.into(),
        agent: AgentKind::Claude,
        setup: None,
    }
}

#[test]
fn an_agent_works_in_its_own_worktree() {
    let fixture = Fixture::new();
    let id = fixture
        .start("Città: fix #3", "pwd; echo key=$AGENT_KEY; printf '\\a'")
        .unwrap();
    let task = fixture.wait(&id, TaskStatus::Completed);
    let short = &id[id.len() - 6..];
    assert_eq!(task.branch, format!("agent/citta-fix-3-{short}"));
    let expected = fixture
        .root
        .join(format!("worktrees/my-app/citta-fix-3-{short}"));
    assert_eq!(task.worktree_path, expected);
    let text = fixture.sessions.terminal(&id).unwrap().text();
    assert!(
        text.replace('\n', "")
            .contains(&*expected.to_string_lossy()),
        "{text}"
    );
    assert!(text.contains("key=from-gittree"), "{text}");
    assert!(task.needs_attention);
    assert!(
        fixture
            .events
            .lock()
            .unwrap()
            .contains(&AgentEvent::Attention(id.clone()))
    );
    fixture.sessions.acknowledge(&id).unwrap();
    assert!(!fixture.sessions.task(&id).unwrap().needs_attention);
    assert!(
        fixture.workspace.repository(&expected).is_ok(),
        "the worktree is a known repository"
    );
    assert_eq!(fixture.sessions.tasks(Some(&expected)).len(), 1);
    assert!(fixture.sessions.tasks(Some(&fixture.root)).is_empty());

    fixture.sessions.resume(&id).unwrap();
    fixture.wait(&id, TaskStatus::Completed);
    assert!(
        fixture
            .sessions
            .terminal(&id)
            .unwrap()
            .text()
            .ends_with("resumed --continue")
    );
    let saved = std::fs::read_to_string(fixture.root.join("agents.json")).unwrap();
    assert!(!saved.contains("AGENT_KEY"), "prompts are not saved");
}

#[test]
fn tasks_wait_for_a_free_place() {
    let fixture = Fixture::new();
    assert!(fixture.sessions.set_concurrency(0).is_err());
    fixture.sessions.set_concurrency(1).unwrap();
    let first = fixture.start("one", "read line").unwrap();
    let second = fixture.start("two", "exit 3").unwrap();
    let third = fixture.start("three", "true").unwrap();
    fixture.wait(&first, TaskStatus::Running);
    assert_eq!(
        fixture.sessions.queue(),
        QueueState {
            active: 1,
            queued: 2,
            limit: 1
        }
    );
    assert!(fixture.sessions.set_enabled(false).is_err());
    fixture.sessions.stop(&third).unwrap();
    fixture.sessions.terminal(&first).unwrap().write("\n");
    fixture.wait(&first, TaskStatus::Completed);
    let failed = fixture.wait(&second, TaskStatus::Failed);
    assert_eq!(
        failed.error.as_deref(),
        Some("The agent stopped with code 3")
    );
    fixture.wait(&third, TaskStatus::Stopped);
    fixture.sessions.set_enabled(false).unwrap();
    assert!(fixture.start("four", "true").is_err());
    fixture.sessions.archive(&first).unwrap();
    assert!(fixture.sessions.terminal(&first).is_none());
}

#[test]
fn a_worktree_has_one_agent_at_a_time() {
    let fixture = Fixture::new();
    let id = fixture.start("one", "sleep 30").unwrap();
    let worktree = fixture.wait(&id, TaskStatus::Running).worktree_path;
    let start = |path: &Path, confirmed| {
        fixture
            .sessions
            .start_in_worktree(&fixture.repository, path, task("x", "true"), confirmed)
    };
    assert!(start(&worktree, false).is_err());
    assert!(fixture.sessions.assert_removable(&worktree).is_err());
    fixture.sessions.stop(&id).unwrap();
    fixture.wait(&id, TaskStatus::Stopped);
    fixture.sessions.assert_removable(&worktree).unwrap();
    fixture.wait(&start(&worktree, false).unwrap(), TaskStatus::Completed);
    assert!(start(&fixture.repository, false).is_err());
    // Opened as a repository, a linked worktree is where the user works.
    let own = fixture
        .sessions
        .start_in_worktree(&worktree, &worktree, task("x", "true"), false);
    assert!(own.is_err());
    fixture.wait(
        &start(&fixture.repository, true).unwrap(),
        TaskStatus::Completed,
    );
    assert!(start(&fixture.root, true).is_err());
}

#[test]
fn untrusted_values_are_refused() {
    let fixture = Fixture::new();
    for (title, prompt) in [
        ("", "x"),
        ("a\nb", "x"),
        (&*"a".repeat(121), "x"),
        ("a", " "),
    ] {
        assert!(fixture.start(title, prompt).is_err(), "{title:?}");
    }
    let start = |worktree| {
        fixture
            .sessions
            .start_in_new_worktree(&fixture.repository, task("a", "true"), worktree)
    };
    let inside = Some(fixture.repository.join("sub/dir"));
    assert!(
        start(NewWorktree {
            directory: inside,
            ..NewWorktree::default()
        })
        .is_err()
    );
    let option = Some("--force".to_owned());
    assert!(
        start(NewWorktree {
            branch: option.clone(),
            ..NewWorktree::default()
        })
        .is_err()
    );
    assert!(
        start(NewWorktree {
            base: option,
            ..NewWorktree::default()
        })
        .is_err()
    );
    assert!(
        fixture
            .sessions
            .set_worktree_root(&fixture.repository)
            .is_err()
    );
    fixture.sessions.set_agents(&[AgentKind::Codex]);
    assert!(fixture.start("a", "true").is_err());
    assert!(fixture.sessions.tasks(None).is_empty());
}

#[test]
fn a_failed_setup_does_not_start_the_agent() {
    let fixture = Fixture::new();
    let wrong = NewTask {
        setup: Some(SetupRecipe::Yarn),
        ..task("a", "true")
    };
    let id = fixture
        .sessions
        .start_in_new_worktree(&fixture.repository, wrong, NewWorktree::default())
        .unwrap();
    let task = fixture.wait(&id, TaskStatus::Failed);
    assert!(task.error.unwrap().contains("does not match"));
    assert_eq!(
        SetupRecipe::detect(&fixture.repository),
        Some(SetupRecipe::Npm)
    );
    assert_eq!(SetupRecipe::detect(&fixture.root), None);
}

#[test]
fn shutdown_interrupts_everything() {
    let fixture = Fixture::new();
    fixture.sessions.set_concurrency(1).unwrap();
    let stubborn = fixture
        .start(
            "one",
            "trap '' INT; echo ready; while true; do sleep 1; done",
        )
        .unwrap();
    let queued = fixture.start("two", "true").unwrap();
    fixture.wait(&stubborn, TaskStatus::Running);
    fixture.sessions.shutdown(Duration::from_millis(100));
    for id in [&stubborn, &queued] {
        assert_eq!(
            fixture.sessions.task(id).unwrap().status,
            TaskStatus::Interrupted
        );
    }
    assert!(fixture.start("three", "true").is_err());
    let (_, tasks) = store::load(&fixture.root.join("agents.json"));
    assert!(
        tasks
            .iter()
            .all(|task| task.status == TaskStatus::Interrupted)
    );
}

#[test]
fn changes_in_the_worktree_are_counted() {
    let fixture = Fixture::new();
    let id = fixture
        .start("one", "touch a b; echo ready; sleep 30")
        .unwrap();
    fixture.wait(&id, TaskStatus::Running);
    let deadline = Instant::now() + Duration::from_secs(8);
    while fixture.sessions.task(&id).unwrap().changes != 2 {
        assert!(Instant::now() < deadline, "the changes were never seen");
        std::thread::sleep(Duration::from_millis(20));
    }
    fixture.sessions.stop(&id).unwrap();
    fixture.wait(&id, TaskStatus::Stopped);
}

#[test]
fn reads_the_file_of_the_electron_version() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("agent-workspace.json");
    let json = serde_json::json!({
        "version": 1,
        "settings": { "agentsEnabled": true, "worktreeRoot": "/w", "maxConcurrent": 99,
                      "enabledAdapters": ["claude", "unknown"] },
        "tasks": [
            { "id": "1", "repositoryPath": "/r", "worktreePath": "/w/1", "title": "t",
              "branch": "agent/t", "baseRef": "HEAD", "adapterId": "claude", "setupRecipeId": "",
              "status": "running", "needsAttention": false, "wip": 2, "ahead": 1, "behind": 0,
              "createdAt": "2026-01-01T00:00:00.000Z", "updatedAt": "2026-01-01T00:00:00.000Z",
              "exitCode": null, "signal": 0,
              "events": [{ "type": "queued", "timestamp": "x" },
                         { "type": "gitChanged", "timestamp": "y", "wip": 2 }, { "type": "?" }] },
            { "id": "2", "adapterId": "unknown" },
        ],
    });
    std::fs::write(&file, json.to_string()).unwrap();
    let (settings, tasks) = store::load(&file);
    assert_eq!(settings.max_concurrent, 32);
    assert_eq!(settings.enabled_adapters, [AgentKind::Claude]);
    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(
        (task.status, task.changes, task.setup),
        (TaskStatus::Interrupted, 2, None)
    );
    assert_eq!(task.events.len(), 2);
}
