//! The services of the program, shared by the views.

use gittree_services::agents::{AgentEvent, AgentKind, AgentSessions, Launcher};
use gittree_services::ai::AiService;
use gittree_services::hosting::HostingService;
use gittree_services::http::HttpClient;
use gittree_services::registry::Registry;
use gittree_services::updates::{Package, UpdateService, UpdateState};
use gittree_services::vault::{KeyStore, Vault};
use gittree_services::workspace::Workspace;
use gpui::{App, Global};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Where the program keeps its files.
#[derive(Debug, Clone)]
pub struct Folders {
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl Folders {
    /// The folder of the 1.x versions, so that repositories and agent tasks
    /// are found again. Electron named it after the package, in lower case.
    pub fn system() -> Self {
        let base = |folder: Option<PathBuf>| folder.unwrap_or_else(std::env::temp_dir);
        Self {
            data: base(dirs::config_dir()).join("gittree"),
            cache: base(dirs::cache_dir()).join("gittree"),
        }
    }

    pub fn logs(&self) -> PathBuf {
        self.data.join("logs")
    }

    /// Before 1.0 the program had another name.
    fn import_old_workspace(&self) {
        let current = self.data.join("repos.json");
        let old = self
            .data
            .with_file_name("gittree-minimal")
            .join("repos.json");
        if !current.exists() && old.is_file() {
            let copied = std::fs::create_dir_all(&self.data)
                .and_then(|()| std::fs::copy(&old, &current).map(drop));
            if let Err(error) = copied {
                log::warn!("Could not import {}: {error}", old.display());
            }
        }
    }
}

#[derive(Clone)]
pub struct Services {
    pub folders: Folders,
    pub workspace: Arc<Workspace>,
    pub hosting: Arc<HostingService>,
    pub ai: Arc<AiService>,
    pub agents: Arc<AgentSessions>,
    pub updates: Arc<UpdateService>,
}

impl Global for Services {}

/// What a service reports from its own threads.
pub enum ServiceEvent {
    Agent(AgentEvent),
    Update(UpdateState),
}

impl Services {
    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn new(
        folders: Folders,
        keys: impl KeyStore + 'static,
        http: Arc<dyn HttpClient>,
        agent_program: impl Fn(AgentKind) -> Option<PathBuf> + Send + Sync + 'static,
        notify: impl Fn(ServiceEvent) + Send + Sync + Clone + 'static,
    ) -> Self {
        folders.import_old_workspace();
        let file = |name: &str| folders.data.join(name);
        let vault = Arc::new(Vault::new(file("hosting-vault.bin"), keys));
        let workspace = Arc::new(Workspace::new(Registry::load(file("repos.json"))));
        let ai = Arc::new(AiService::new(
            file("ai-settings.json"),
            vault.clone(),
            http.clone(),
        ));
        let (for_agents, keys) = (notify.clone(), ai.clone());
        let launcher = Launcher {
            program: Box::new(agent_program),
            environment: Box::new(move || keys.agent_environment()),
        };
        let agents = AgentSessions::new(
            file("agent-workspace.json"),
            workspace.clone(),
            launcher,
            move |event| for_agents(ServiceEvent::Agent(event)),
        );
        let version = semver::Version::parse(gittree_services::VERSION);
        let updates = UpdateService::new(
            http.clone(),
            folders.cache.join("updates"),
            version.unwrap_or(semver::Version::new(0, 0, 0)),
            Package::current(),
            !cfg!(debug_assertions),
            move |state| notify(ServiceEvent::Update(state)),
        );
        let clients = gittree_services::hosting::OAuthClients::from_environment();
        Self {
            workspace,
            hosting: Arc::new(HostingService::new(vault, http, clients)),
            ai,
            agents: Arc::new(agents),
            updates: Arc::new(updates),
            folders,
        }
    }
}

/// Opens a terminal of the system in a folder.
pub fn open_terminal(folder: &Path) -> gittree_core::Result<()> {
    use gittree_services::executables::find_program;
    use std::process::Command;
    let mut command = if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.args(["-a", "Terminal"]).arg(folder);
        command
    } else if cfg!(windows) {
        let mut command = Command::new(std::env::var("COMSPEC").unwrap_or("cmd.exe".to_owned()));
        command.args(["/C", "start", "", "cmd.exe"]);
        command
    } else {
        let known = [
            "xdg-terminal-exec",
            "x-terminal-emulator",
            "gnome-terminal",
            "konsole",
            "xfce4-terminal",
            "kitty",
            "alacritty",
            "foot",
            "xterm",
        ];
        let program = known.iter().find_map(|name| find_program(name));
        Command::new(program.ok_or_else(|| {
            gittree_core::Error::rejected("No terminal program was found on this system.")
        })?)
    };
    let mut child = command.current_dir(folder).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}
