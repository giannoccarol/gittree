use super::opencode::collect_text;
use super::*;
use crate::http::fake::{FakeHttp, answer};
use crate::http::{Request, Response};
use crate::vault::KeyStore;
use gittree_core::git::exec::GitRunner;
use serde_json::json;

struct NoKeyring;

impl KeyStore for NoKeyring {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        Err(Error::Io("no keyring".into()))
    }

    fn store(&self, _: &[u8]) -> Result<()> {
        self.load().map(drop)
    }
}

struct Fixture {
    service: AiService,
    http: FakeHttp,
    repository: Repository,
    git: GitRunner,
    root: PathBuf,
    _directory: tempfile::TempDir,
}

impl Fixture {
    fn new(answer: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(directory.path()).unwrap().join("repo");
        std::fs::create_dir(&root).unwrap();
        let git = GitRunner::new(&root);
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Ada"],
            &["config", "user.email", "ada@example.test"],
            &["config", "commit.gpgsign", "false"],
        ] {
            git.run(args).unwrap();
        }
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        git.run(&["add", "."]).unwrap();
        git.run(&["commit", "-q", "-m", "feat: login page"])
            .unwrap();
        let http = FakeHttp::new(answer);
        let vault = Arc::new(Vault::new("unused", NoKeyring));
        let file = directory.path().join("ai-settings.json");
        let service = AiService::new(file, vault, Arc::new(http.clone()));
        let settings = AiSettings {
            provider: AiProvider::OpenAi,
            base_url: "https://api.example.test/v1/".into(),
            model: "m".into(),
            language: LanguageChoice::Auto,
        };
        service.set_settings(settings).unwrap();
        service.set_key("secret-key").unwrap();
        let repository = Repository::new(&root);
        Self {
            service,
            http,
            repository,
            git,
            root,
            _directory: directory,
        }
    }

    fn openai(text: &'static str) -> Self {
        Self::new(move |_| {
            answer(
                200,
                json!({ "choices": [{ "message": { "content": text } }] }),
            )
        })
    }

    fn prompt(&self) -> String {
        let body = self.http.body("/chat/completions");
        body["messages"][0]["content"].as_str().unwrap().to_owned()
    }
}

#[test]
fn a_commit_message_prefers_the_staged_changes() {
    let fixture = Fixture::openai("TITLE: \"feat: two\"\nBODY: Adds two.\n\nAnd why.");
    let message = |hint| {
        fixture
            .service
            .commit_message(&fixture.repository, hint, Language::Italian)
    };
    assert!(message("").unwrap_err().to_string().contains("no changes"));
    std::fs::write(fixture.root.join("a.txt"), "one\nunstaged\n").unwrap();
    let text = message("short").unwrap();
    assert_eq!(
        (text.title.as_str(), text.body.as_str()),
        ("feat: two", "Adds two.\n\nAnd why.")
    );
    let prompt = fixture.prompt();
    assert!(
        prompt.contains("+unstaged") && prompt.contains("in Italian"),
        "{prompt}"
    );
    assert!(prompt.contains("hint from the user: short"), "{prompt}");
    std::fs::write(fixture.root.join("b.txt"), "staged\n").unwrap();
    fixture.git.run(&["add", "b.txt"]).unwrap();
    message("").unwrap();
    let prompt = fixture.prompt();
    assert!(
        prompt.contains("+staged") && !prompt.contains("+unstaged"),
        "{prompt}"
    );
    let request = fixture.http.request(0);
    assert_eq!(request.url, "https://api.example.test/v1/chat/completions");
    assert!(
        request
            .headers
            .contains(&("authorization", "Bearer secret-key".into()))
    );
}

#[test]
fn large_diffs_are_cut() {
    let fixture = Fixture::openai("TITLE: x");
    std::fs::write(fixture.root.join("a.txt"), "è\n".repeat(40_000)).unwrap();
    fixture
        .service
        .explain_changes(&fixture.repository, Language::English)
        .unwrap();
    let prompt = fixture.prompt();
    assert!(prompt.len() < DIFF_LIMIT + 1500, "{}", prompt.len());
    assert!(prompt.contains("truncated"));
}

#[test]
fn history_answers_are_limited_to_known_commits() {
    let fixture = Fixture::new(|request| {
        let body = request.body.as_ref().unwrap();
        let listed = body.split("candidate commits ---\\n").nth(1).unwrap();
        let hash = &listed[..12];
        let text = format!("HASH: {hash} — the login\nHASH: {hash} - again\nHASH: deadbeef — no");
        answer(
            200,
            json!({ "choices": [{ "message": { "content": text } }] }),
        )
    });
    let search = |question| {
        fixture
            .service
            .search_history(&fixture.repository, question, Language::English)
    };
    let matches = search("where is the login?").unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].commit.subject, "feat: login page");
    assert_eq!(matches[0].reason, "the login");
    assert!(search(" a ").is_err());
}

#[test]
fn commits_files_and_branches_are_explained() {
    let fixture = Fixture::openai("**TITLE:** A title\n**BODY:** Text");
    let (service, repository) = (&fixture.service, &fixture.repository);
    let hash = repository.log(None, 1).unwrap()[0].hash.clone();
    let text = service
        .explain_commit(repository, &hash, Language::English)
        .unwrap();
    assert_eq!(
        (text.title.as_str(), text.body.as_str()),
        ("A title", "Text")
    );
    let prompt = fixture.prompt();
    assert!(
        prompt.contains("Commit: feat: login page") && prompt.contains("+one"),
        "{prompt}"
    );
    assert!(prompt.contains("Author: Ada (20"), "{prompt}");
    service
        .explain_file(repository, "a.txt", &hash, Language::English)
        .unwrap();
    assert!(
        fixture.prompt().contains("Ada feat: login page, 1"),
        "{}",
        fixture.prompt()
    );
    fixture.git.run(&["checkout", "-q", "-b", "topic"]).unwrap();
    fixture
        .git
        .run(&["commit", "-q", "--allow-empty", "-m", "fix: more"])
        .unwrap();
    let describe = |source, target| {
        service.pull_request_description(repository, source, target, "", Language::English)
    };
    describe("topic", "main").unwrap();
    assert!(
        fixture.prompt().contains("- fix: more"),
        "{}",
        fixture.prompt()
    );
    assert!(describe("missing", "main").is_err());
}

#[test]
fn a_conflict_is_explained_block_by_block() {
    let fixture = Fixture::openai("TITLE: Keep both\nBODY: x");
    let write = |text: &str| std::fs::write(fixture.root.join("a.txt"), text).unwrap();
    fixture.git.run(&["checkout", "-q", "-b", "topic"]).unwrap();
    write("theirs\n");
    fixture.git.run(&["commit", "-q", "-am", "theirs"]).unwrap();
    fixture.git.run(&["checkout", "-q", "main"]).unwrap();
    write("ours\n");
    fixture.git.run(&["commit", "-q", "-am", "ours"]).unwrap();
    assert!(fixture.git.run(&["merge", "topic"]).is_err());
    let file = fixture.repository.read_conflict("a.txt").unwrap();
    let explain = |block: &str| {
        fixture
            .service
            .explain_conflict(&fixture.repository, "a.txt", block, Language::English)
    };
    assert_eq!(explain(&file.blocks[0].id).unwrap().title, "Keep both");
    let prompt = fixture.prompt();
    assert!(
        prompt.contains("(ours) ---\nours") && prompt.contains("(theirs) ---\ntheirs"),
        "{prompt}"
    );
    assert!(explain("gone").is_err());
}

#[test]
fn anthropic_and_errors() {
    let fixture = Fixture::new(|request| match request.url.contains("anthropic") {
        true => answer(
            200,
            json!({ "content": [{ "text": "O" }, { "type": "x" }, { "text": "K" }] }),
        ),
        false => answer(401, json!({ "error": { "message": "bad key" } })),
    });
    let service = &fixture.service;
    let saved = service.settings();
    assert_eq!(
        service
            .test_connection(saved.clone())
            .unwrap_err()
            .to_string(),
        "bad key"
    );
    let anthropic = AiSettings {
        provider: AiProvider::Anthropic,
        model: "claude".into(),
        ..service.settings()
    };
    // Tried before they are saved.
    assert_eq!(service.test_connection(anthropic.clone()).unwrap(), "OK");
    assert_eq!(service.settings(), saved);
    service.set_settings(anthropic.clone()).unwrap();
    let request = fixture.http.request(1);
    assert!(
        request
            .headers
            .contains(&("x-api-key", "secret-key".into()))
    );
    assert_eq!(
        service.agent_environment(),
        [("ANTHROPIC_API_KEY".into(), "secret-key".into())]
    );
    service.remove_key().unwrap();
    assert!(!service.has_key().unwrap() && service.agent_environment().is_empty());
    assert!(
        service
            .test_connection(anthropic)
            .unwrap_err()
            .to_string()
            .contains("Configure the AI API key")
    );
}

#[test]
fn settings_are_checked_and_saved() {
    let fixture = Fixture::openai("");
    let base = fixture.service.settings();
    let with = |base_url: &str| AiSettings {
        base_url: base_url.into(),
        ..base.clone()
    };
    for url in [
        "http://example.test",
        "ftp://a",
        "",
        "http://localhost.evil.test",
    ] {
        assert!(fixture.service.set_settings(with(url)).is_err(), "{url}");
    }
    let local = with("http://127.0.0.1:8080/v1");
    fixture.service.set_settings(local.clone()).unwrap();
    let file = fixture.root.with_file_name("ai-settings.json");
    assert_eq!(AiSettings::load(&file), local);
    assert!(
        fixture
            .service
            .set_settings(AiSettings {
                model: " ".into(),
                ..local.clone()
            })
            .is_err()
    );
    let option = AiSettings {
        provider: AiProvider::OpenCode,
        model: "--auto".into(),
        ..local.clone()
    };
    assert!(fixture.service.set_settings(option).is_err());
    std::fs::write(
        &file,
        r#"{"version":1,"settings":{"provider":"openai","baseUrl":"http://x.test"}}"#,
    )
    .unwrap();
    assert_eq!(AiSettings::load(&file), AiSettings::default());
    assert!(fixture.service.set_key("a b c d").is_err());
    let deepseek = with("https://api.deepseek.com");
    assert_eq!(
        deepseek.environment("k"),
        [("DEEPSEEK_API_KEY".into(), "k".into())]
    );
}

#[test]
fn answers_without_the_format_still_have_a_title() {
    let text = parse_text("\n A line \nmore\ntext", 200).unwrap();
    assert_eq!(
        (text.title.as_str(), text.body.as_str()),
        ("A line", "more\ntext")
    );
    assert_eq!(parse_text("TITLE: x\nrest", 200).unwrap().body, "rest");
    assert_eq!(
        parse_text(&format!("TITLE: {}", "è".repeat(90)), 72)
            .unwrap()
            .title
            .chars()
            .count(),
        72
    );
    assert!(parse_text("  \n ", 200).is_err() && parse_text("TITLE:\nBODY: x", 200).is_err());
}

#[test]
fn opencode_events_are_joined() {
    let events = "\x1b]0;title\x07noise\r\n\x1b[1m{\"type\":\"text\",\"part\":{\"text\":\"TITLE: a\"}}\x1b[0m\r\n\
        {\"type\":\"step\"}\r\n{\"type\":\"text\",\"part\":{\"text\":\"BODY: b\"}}\r\n{broken";
    assert_eq!(collect_text(events).unwrap(), "TITLE: a\nBODY: b");
    let failure = r#"{"type":"error","error":{"data":{"message":"no credit"}}}"#;
    assert_eq!(collect_text(failure).unwrap_err().to_string(), "no credit");
    assert!(collect_text("").is_err());
}

#[cfg(unix)]
#[test]
fn opencode_runs_in_a_terminal() {
    use crate::pty::{PtyCommand, PtySize};
    use std::time::Duration;
    let run = |script: &str, timeout| {
        let command = PtyCommand {
            program: "/bin/sh".into(),
            arguments: vec!["-c".into(), script.into()],
            directory: std::env::temp_dir(),
            environment: Vec::new(),
            size: PtySize {
                columns: 120,
                rows: 30,
            },
        };
        opencode::run(command, timeout)
    };
    let long = Duration::from_secs(10);
    let script = r#"[ -t 1 ] && echo '{"type":"text","part":{"text":"hello"}}'"#;
    assert_eq!(run(script, long).unwrap(), "hello");
    assert_eq!(
        run("exit 4", long).unwrap_err().to_string(),
        "OpenCode stopped with code 4"
    );
    let error = run("sleep 20", Duration::from_millis(100)).unwrap_err();
    assert_eq!(error.to_string(), "OpenCode did not answer in time");
}
