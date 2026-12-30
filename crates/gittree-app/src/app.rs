//! Start of the program.

use gittree_services::http::SystemHttpClient;
use gittree_services::keyring::SystemKeyring;
use gittree_services::logging::FileLogger;
use gittree_services::single_instance::{Message, claim};
use gittree_services::updates::{InstallWatch, UpdateStatus};
use gpui::prelude::*;
use gpui::{
    App, AsyncApp, Bounds, Font, FontWeight, SharedString, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowHandle, WindowOptions, point, px, size,
};
use gpui_component::{Root, TitleBar};
use std::sync::Arc;
use std::time::Duration;

use crate::ahead::Ahead;
use crate::assets::{Assets, load_fonts};
use crate::preferences::Preferences;
use crate::services::{Folders, ServiceEvent, Services};
use crate::session::{Session, SessionEvent};
use crate::ui::{Tone, toast};
use crate::views::menus::update_ready;
use crate::views::shell::{self, Shell};
use crate::work::Work;
use crate::{frame, i18n, theme};

/// Linux desktops look for `gittree.desktop`, where the icon is.
pub const APP_ID: &str = if cfg!(target_os = "linux") {
    "gittree"
} else {
    "com.lorenzogit.gittree"
};

/// What reaches the interface from other threads.
enum External {
    Service(ServiceEvent),
    Instance(Message),
    Link(String),
    /// macOS only: the program is chosen again, maybe without a window.
    Reopen,
}

pub fn run() {
    let folders = Folders::system();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let level = arguments
        .iter()
        .find_map(|argument| argument.strip_prefix("--log-level="));
    let level = level
        .and_then(|level| level.parse().ok())
        .unwrap_or(log::LevelFilter::Info);
    match FileLogger::new(&folders.logs()) {
        Ok(logger) => logger.install(level),
        Err(error) => eprintln!("Could not open the log: {error}"),
    }
    let link = arguments
        .into_iter()
        .find(|argument| argument.starts_with("gittree://"));
    let (sender, receiver) = async_channel::unbounded();
    let from_instance = sender.clone();
    let version = gittree_services::VERSION;
    let instance = claim(&folders.data, version, link.clone(), move |message| {
        let _ = from_instance.send_blocking(External::Instance(message));
    });
    let _instance = match instance {
        Ok(Some(instance)) => Some(instance),
        Ok(None) => return,
        Err(error) => {
            log::warn!("Could not look for a running GitTree: {error}");
            None
        }
    };

    let from_services = sender.clone();
    let services = Services::new(
        folders.clone(),
        SystemKeyring,
        Arc::new(SystemHttpClient::default()),
        |kind| kind.program(),
        move |event| drop(from_services.send_blocking(External::Service(event))),
    );
    let ahead = Ahead::start(&services);
    let app = gpui_platform::application().with_assets(Assets);
    let from_system = sender.clone();
    app.on_open_urls(move |links| {
        for link in links {
            let _ = from_system.send_blocking(External::Link(link));
        }
    });
    let from_dock = sender.clone();
    app.on_reopen(move |_| drop(from_dock.send_blocking(External::Reopen)));
    app.run(move |cx: &mut App| {
        cx.set_global(services);
        if let Some(ahead) = ahead {
            cx.set_global(ahead);
        }
        cx.set_global(Preferences::load(folders.data.join("preferences.json")));
        prepare(cx);
        warm_fonts(cx);
        cx.on_window_closed(|cx, closed| {
            let main = cx.try_global::<shell::MainWindow>();
            if !main.is_none_or(|main| main.0.window_id() == closed) {
                return;
            }
            // On macOS a program stays in the Dock without a window.
            if !cfg!(target_os = "macos") {
                return cx.quit();
            }
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
        })
        .detach();
        cx.on_app_quit(|cx| {
            // Not in the future below: there is no time for it.
            match Services::get(cx).updates.install_on_quit() {
                Ok(true) => log::info!("The downloaded update was installed"),
                Ok(false) => {}
                Err(error) => log::warn!("Could not install the update: {error}"),
            }
            let agents = Services::get(cx).agents.clone();
            blocking::unblock(move || agents.shutdown(Duration::from_secs(3)))
        })
        .detach();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let opened = cx.update(open_window).await;
            match opened {
                Ok(mut window) => {
                    if let Some(link) = link {
                        deliver(External::Link(link), &window, cx);
                    }
                    start_updates(cx);
                    if !cfg!(debug_assertions) {
                        watch_installation(&window, cx);
                    }
                    while let Ok(external) = receiver.recv().await {
                        let closed = window.update(cx, |_, _, _| ()).is_err();
                        if closed && !matches!(external, External::Service(_)) {
                            match cx.update(open_window).await {
                                Ok(opened) => window = opened,
                                Err(error) => log::error!("Could not open the window: {error}"),
                            }
                        }
                        deliver(external, &window, cx);
                    }
                }
                Err(error) => {
                    log::error!("Could not open the window: {error}");
                    cx.update(|cx| cx.quit());
                }
            }
        })
        .detach();
        cx.activate(true);
    });
}

/// On Linux GPUI compares each weight with every font of the system the first
/// time it draws it. Another thread can do it while the window is created.
fn warm_fonts(cx: &App) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let mono = theme::mono(cx);
    // Those of the first image, in the order in which it draws them.
    let fonts: [(SharedString, _); 11] = [
        (theme::FONT.into(), FontWeight::NORMAL),
        (theme::FONT.into(), FontWeight::MEDIUM),
        (theme::FONT.into(), FontWeight::SEMIBOLD),
        (theme::FONT_BUTTON.into(), FontWeight::MEDIUM),
        (theme::FONT_CAPTION.into(), FontWeight::SEMIBOLD),
        (theme::FONT_TITLE.into(), FontWeight::SEMIBOLD),
        (theme::FONT_BUTTON.into(), FontWeight::SEMIBOLD),
        (mono.clone(), FontWeight::NORMAL),
        (theme::FONT_BUTTON.into(), FontWeight::NORMAL),
        (theme::FONT.into(), FontWeight::BOLD),
        (mono, FontWeight::BOLD),
    ];
    let fonts = fonts.map(|(family, weight)| Font {
        weight,
        ..gpui::font(family)
    });
    let system = cx.text_system().clone();
    let _ = std::thread::Builder::new()
        .name("gittree-fonts".to_owned())
        .spawn(move || {
            // One at a time: the window may need one in the meantime.
            for font in &fonts {
                system.prewarm_fonts(std::slice::from_ref(font));
            }
        });
}

/// Everything the views need from the application.
pub fn prepare(cx: &mut App) {
    gpui_component::init(cx);
    load_fonts(cx);
    theme::apply(cx);
    let language = Preferences::get(cx).language();
    i18n::set_language(language, cx);
    shell::bind_keys(cx);
    crate::ui::bind_keys(cx);
}

fn open_window(cx: &mut App) -> gpui::Task<gpui::Result<WindowHandle<Root>>> {
    let preferences = Preferences::get(cx);
    let bounds = match preferences.window {
        Some([x, y, width, height]) => Bounds {
            origin: point(px(x), px(y)),
            size: size(px(width), px(height)),
        },
        None => {
            // On Linux the window includes its own shadow.
            let shadow = if cfg!(target_os = "linux") {
                px(40.)
            } else {
                px(0.)
            };
            Bounds::centered(None, size(px(1280.) + shadow, px(820.) + shadow), cx)
        }
    };
    let bounds = match preferences.maximized {
        true => WindowBounds::Maximized(bounds),
        false => WindowBounds::Windowed(bounds),
    };
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(900.), px(600.))),
        app_id: Some(APP_ID.to_owned()),
        // The header carries the window buttons, on every desktop.
        window_decorations: Some(WindowDecorations::Client),
        titlebar: Some(TitlebarOptions {
            // In the middle of a header of 54 points.
            traffic_light_position: Some(point(px(12.), px(20.))),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    };
    cx.open_window(options, |window, cx| {
        window.set_window_title("GitTree");
        frame::hide_title_bar(window);
        let shell = Shell::create(window, cx);
        cx.new(|cx| Root::new(shell, window, cx))
    })
}

fn deliver(external: External, window: &WindowHandle<Root>, cx: &mut AsyncApp) {
    let delivered = window.update(cx, |_, window, cx| {
        let session = Session::global(cx);
        match external {
            External::Service(event) => service_event(event, window, cx),
            External::Reopen => window.activate_window(),
            External::Link(link) => {
                window.activate_window();
                session.update(cx, |session, cx| session.open_link(&link, window, cx));
            }
            External::Instance(Message::Open(link)) => {
                window.activate_window();
                if let Some(link) = link {
                    session.update(cx, |session, cx| session.open_link(&link, window, cx));
                }
            }
            // Another version takes over.
            External::Instance(Message::Leave) => cx.quit(),
        }
    });
    if delivered.is_err() {
        log::debug!("The window is closed");
    }
}

/// Brings what a service reports to the views.
pub fn service_event(event: ServiceEvent, window: &mut gpui::Window, cx: &mut App) {
    Session::global(cx).update(cx, |session, cx| match event {
        ServiceEvent::Update(state) => {
            let news = state.status == UpdateStatus::Available
                && session.update.status != UpdateStatus::Available;
            if news {
                let text = shell::new_version(&state);
                crate::ui::toast(crate::ui::Tone::Success, text, window, cx);
            }
            let known = matches!(
                session.update.status,
                UpdateStatus::Downloaded | UpdateStatus::Installing
            );
            if state.status == UpdateStatus::Downloaded && !known {
                toast(Tone::Success, update_ready(state.package), window, cx);
            }
            session.update = state;
            cx.notify();
        }
        ServiceEvent::Agent(event) => session.agent_event(event, window, cx),
    });
}

/// Looks for updates shortly after the start and then every six hours.
fn start_updates(cx: &mut AsyncApp) {
    let updates = cx.update(|cx| Services::get(cx).updates.clone());
    let timer = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            let earlier = updates.clone();
            blocking::unblock(move || earlier.restore()).await;
            timer.timer(Duration::from_secs(15)).await;
            loop {
                let updates = updates.clone();
                if let Err(error) = blocking::unblock(move || updates.check()).await {
                    log::warn!("Could not look for updates: {error}");
                }
                timer.timer(Duration::from_secs(6 * 60 * 60)).await;
            }
        })
        .detach();
}

/// Warns once when another version was installed over the running one, for
/// example by the package manager.
struct Installation {
    watch: Arc<InstallWatch>,
    warned: bool,
}

impl gpui::Global for Installation {}

fn watch_installation(window: &WindowHandle<Root>, cx: &mut AsyncApp) {
    cx.update(|cx| {
        cx.set_global(Installation {
            watch: Arc::new(InstallWatch::start()),
            warned: false,
        });
    });
    let window = *window;
    let _ = window.update(cx, |_, window, cx| {
        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                look_at_installation(window, cx);
            }
        })
        .detach();
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor()
                .timer(Duration::from_secs(45))
                .await;
            let looked = window.update(cx, |_, window, cx| look_at_installation(window, cx));
            if looked.is_err() {
                break;
            }
        }
    })
    .detach();
}

fn look_at_installation(window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    let installing = Session::global(cx).read(cx).update.status == UpdateStatus::Installing;
    let installation = cx.global::<Installation>();
    if installing || installation.warned {
        return;
    }
    let watch = installation.watch.clone();
    cx.work(
        window,
        move || watch.replaced().is_some(),
        |_, replaced, window, cx| {
            if replaced && !cx.global::<Installation>().warned {
                cx.global_mut::<Installation>().warned = true;
                toast(
                    Tone::Warning,
                    crate::tr!("updates.staleInstall", running = gittree_services::VERSION),
                    window,
                    cx,
                );
            }
        },
    );
}

impl Session {
    fn agent_event(
        &mut self,
        event: gittree_services::agents::AgentEvent,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use gittree_services::agents::AgentEvent;
        match event {
            AgentEvent::Output(id) => cx.emit(SessionEvent::AgentOutput(id)),
            AgentEvent::Attention(id) => {
                let task = Services::get(cx).agents.task(&id);
                let title = task.map(|task| task.title).unwrap_or_default();
                if !window.is_window_active() {
                    window.request_attention();
                }
                crate::ui::toast(
                    crate::ui::Tone::Warning,
                    format!("{}: {}", title, i18n::t("agents.attention")),
                    window,
                    cx,
                );
                cx.emit(SessionEvent::Agents);
            }
            AgentEvent::Task(_) => {
                self.refresh_worktrees(window, cx);
                cx.emit(SessionEvent::Agents);
            }
        }
        cx.notify();
    }
}
