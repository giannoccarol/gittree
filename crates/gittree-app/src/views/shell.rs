//! Frame of the window: header, toolbar, panels and status bar.

use gittree_services::ai::Language;
use gpui::prelude::*;
use gpui::{
    AnyElement, AnyView, App, Context, DragMoveEvent, ElementId, Empty, Entity, FocusHandle,
    Focusable, FontWeight, KeyBinding, KeyDownEvent, Menu, MenuItem, MouseButton, Pixels,
    SharedString, Window, actions, div, point, px, relative,
};
use gpui_component::{Root, TitleBar, WindowExt, h_flex, v_flex, window_corner_radii};

use super::agents::{self, AgentDrawer};
use super::changes::Changes;
use super::compare::{CompareBranches, CompareCommits, CompareMatrix, Reflog};
use super::conflicts::{Conflicts, discard_question};
use super::history::History;
use super::inspector::Inspector;
use super::merge::Merge;
use super::pull_requests::PullRequests;
use super::sidebar::Sidebar;
use super::tabs::Tabs;
use crate::assets::icon;
use crate::frame;
use crate::i18n::{self, t};
use crate::preferences::{Appearance, InspectorState, LanguageCode, Preferences, WorkspaceMode};
use crate::services::{Services, open_terminal};
use crate::session::{RemoteAction, Screen, Session, SessionEvent};
use crate::theme::{self, ActivePalette, FONT_BUTTON, Height, RADIUS_PANEL, mono};
use crate::tr;
use crate::ui::motion::{self, Curve, Touched, follow, mix};
use crate::ui::{
    Button, Disableable, Question, Segment, SmoothScroll, Tone, bar_pill, enter, enter_in, eyebrow,
    fade_in, icon_button, panel, panel_corners, reacting, segmented, small_icon_button, small_pill,
    strong_bar_pill, title_block, toast, toast_error, top_layers, turning,
};

actions!(
    gittree,
    [
        OpenRepository,
        Search,
        Fetch,
        Pull,
        Push,
        NewBranch,
        RestoreInspector,
        NextRepository,
        PreviousRepository,
        Quit
    ]
);

const CONTEXT: &str = "GitTree";
/// Where these keys may not start an operation: somebody is writing.
const NOT_WRITING: &str = "GitTree && !Input && !Dialog";

/// The keys with the main modifier of the system.
macro_rules! main {
    ($keys:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $keys)
        } else {
            concat!("ctrl-", $keys)
        }
    };
}

pub fn bind_keys(cx: &mut App) {
    let (context, free) = (Some(CONTEXT), Some(NOT_WRITING));
    cx.bind_keys([
        KeyBinding::new(main!("o"), OpenRepository, free),
        KeyBinding::new(main!("p"), Search, context),
        KeyBinding::new(main!("shift-f"), Fetch, free),
        KeyBinding::new(main!("shift-l"), Pull, free),
        KeyBinding::new(main!("shift-p"), Push, free),
        KeyBinding::new(main!("shift-b"), NewBranch, free),
        KeyBinding::new("ctrl-tab", NextRepository, context),
        KeyBinding::new("ctrl-shift-tab", PreviousRepository, context),
        KeyBinding::new("escape", RestoreInspector, context),
    ]);
    cx.on_action(|_: &Quit, cx| quit(cx));
    // The other systems have no menu outside the window.
    if cfg!(target_os = "macos") {
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        let quit = MenuItem::action(t("common.quit"), Quit);
        cx.set_menus([Menu::new("GitTree").items([quit])]);
    }
}

/// Width of the window without the shadow that Linux windows draw themselves.
fn inner_width(window: &Window) -> Pixels {
    window.viewport_size().width - window.client_inset().unwrap_or_default() * 2.
}

/// Next to it, the history would have no room in a narrow window.
fn inspector_fits(window: &Window) -> bool {
    inner_width(window) > px(1120.)
}

/// Closes the program, after a question when something would be lost.
fn quit(cx: &mut App) {
    // The window that sent the action is still busy with it.
    cx.defer(|cx| {
        for window in cx.windows() {
            let free = window.update(cx, |_, window, cx| can_leave(window, cx, |_, cx| cx.quit()));
            if let Ok(false) = free {
                return;
            }
        }
        cx.quit();
    });
}

/// False when a conflict has a result that was not saved, or when agents are
/// working: then it asks, and the answer runs the action.
pub fn can_leave(
    window: &mut Window,
    cx: &mut App,
    action: impl FnOnce(&mut Window, &mut App) + 'static,
) -> bool {
    let shell = window
        .root::<Root>()
        .flatten()
        .and_then(|root| root.read(cx).view().clone().downcast::<Shell>().ok());
    // The other windows can close at any time.
    let Some(shell) = shell else { return true };
    let conflicts = shell.read(cx).conflicts.clone();
    let unsaved = conflicts.is_some_and(|conflicts| conflicts.read(cx).is_dirty(cx));
    let tasks = Services::get(cx).agents.tasks(None);
    let working = tasks.iter().any(|task| task.status.is_active());
    if window.has_active_dialog(cx) {
        return !unsaved && !working;
    }
    let stop_agents = move |window: &mut Window, cx: &mut App| {
        if !working {
            return action(window, cx);
        }
        let question = Question {
            title: t("agents.quitTitle"),
            message: t("agents.quitConfirm"),
            action: t("agents.quit"),
            danger: true,
        };
        question.ask(window, cx, action);
    };
    if unsaved {
        discard_question().ask(window, cx, stop_agents);
    } else if working {
        stop_agents(window, cx);
    }
    !unsaved && !working
}

#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Sidebar,
    Inspector,
    Drawer,
}

/// Dragged while a panel gets another width.
struct Resize(Edge);

impl Render for Resize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The width of what one drags between two panels.
const HANDLE: Pixels = px(10.);

pub struct Shell {
    session: Entity<Session>,
    tabs: Entity<Tabs>,
    sidebar: Entity<Sidebar>,
    history: Entity<History>,
    changes: Entity<Changes>,
    pull_requests: Entity<PullRequests>,
    inspector: Entity<Inspector>,
    drawer: Entity<AgentDrawer>,
    focus: FocusHandle,
    scroll: SmoothScroll,
    /// The edge that is dragged now.
    held: Option<Edge>,
    /// How many times the panels came back from behind the Inspector.
    restored: usize,
    /// What the window opened with. It does not fade in, since the window
    /// already comes in with the movement of the system.
    first: Option<WorkspaceMode>,
    /// Whether something else was shown since then.
    turned: bool,
    maximized: bool,
    banner_hidden: bool,
    /// The view of the open screen, unless it is the workspace.
    page: Option<(Screen, AnyView)>,
    conflicts: Option<Entity<Conflicts>>,
}

/// The other windows end with this one.
pub struct MainWindow(pub gpui::AnyWindowHandle);

impl gpui::Global for MainWindow {}

impl Shell {
    pub fn create(window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.set_global(MainWindow(window.window_handle()));
        let session = Session::create(window, cx);
        let shell = cx.new(|cx| {
            cx.observe_in(&session, window, |this: &mut Self, _, window, cx| {
                if this.session.read(cx).operation.is_none() {
                    this.conflicts = None;
                }
                this.update_page(window, cx);
                cx.notify();
            })
            .detach();
            cx.subscribe_in(
                &session,
                window,
                |this: &mut Self, _, event, _, _| match event {
                    // A closed banner is only out of the way until then.
                    SessionEvent::History { .. } => this.banner_hidden = false,
                    SessionEvent::Opened => {
                        this.banner_hidden = false;
                        this.conflicts = None;
                        this.page = None;
                    }
                    _ => {}
                },
            )
            .detach();
            cx.observe_window_bounds(window, |_, window, cx| {
                let bounds = window.window_bounds();
                let maximized = window.is_maximized();
                let frame = bounds.get_bounds();
                Preferences::update(cx, |preferences| {
                    preferences.maximized = maximized;
                    if !maximized {
                        preferences.window = Some([
                            frame.origin.x.into(),
                            frame.origin.y.into(),
                            frame.size.width.into(),
                            frame.size.height.into(),
                        ]);
                    }
                });
            })
            .detach();
            let history = cx.new(|cx| History::new(window, cx));
            let pull_requests = cx.new(|cx| PullRequests::new(window, cx));
            let inspector = cx.new(|cx| Inspector::new(history.clone(), window, cx));
            Self {
                drawer: cx.new(AgentDrawer::new),
                tabs: cx.new(|cx| Tabs::new(window, cx)),
                sidebar: cx.new(|cx| Sidebar::new(window, cx)),
                changes: cx.new(|cx| Changes::new(window, cx)),
                inspector,
                history,
                pull_requests,
                focus: cx.focus_handle(),
                scroll: SmoothScroll::default(),
                session: session.clone(),
                held: None,
                restored: 0,
                first: None,
                turned: false,
                maximized: false,
                banner_hidden: false,
                page: None,
                conflicts: None,
            }
        });
        window.on_window_should_close(cx, |window, cx| {
            can_leave(window, cx, |window, _| window.remove_window())
        });
        let focus = shell.read(cx).focus.clone();
        focus.focus(window, cx);
        session.update(cx, |session, cx| session.restore(window, cx));
        shell
    }

    fn update_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let screen = self.session.read(cx).screen.clone();
        if self
            .page
            .as_ref()
            .is_some_and(|(shown, _)| *shown == screen)
        {
            return;
        }
        let view: AnyView = match screen.clone() {
            Screen::CompareBranches { source, target } => cx
                .new(|cx| CompareBranches::new(source, target, window, cx))
                .into(),
            Screen::CompareMatrix(names) => {
                cx.new(|cx| CompareMatrix::new(names, window, cx)).into()
            }
            Screen::CompareCommits(from, to) => cx
                .new(|cx| CompareCommits::new(from, to, window, cx))
                .into(),
            Screen::Reflog => cx.new(|cx| Reflog::new(window, cx)).into(),
            Screen::Merge { source, target } => {
                cx.new(|cx| Merge::new(source, target, window, cx)).into()
            }
            // Kept while it is hidden, with what was written there.
            Screen::Conflicts => match &self.conflicts {
                Some(view) => {
                    view.focus_handle(cx).focus(window, cx);
                    view.clone().into()
                }
                None => {
                    let view = cx.new(|cx| Conflicts::new(window, cx));
                    self.conflicts = Some(view.clone());
                    view.into()
                }
            },
            Screen::Workspace => {
                if let Some((left, _)) = self.page.take() {
                    self.focus.focus(window, cx);
                    // The way back to conflicts that were put aside.
                    self.banner_hidden &= left != Screen::Conflicts;
                }
                return;
            }
        };
        self.page = Some((screen, view));
    }

    pub fn set_inspector(state: InspectorState, cx: &mut App) {
        if Preferences::get(cx).inspector() != state {
            Preferences::update(cx, |preferences| {
                preferences.inspector_open = state != InspectorState::Closed;
                preferences.inspector_maximized = state == InspectorState::Maximized;
            });
            cx.refresh_windows();
        }
    }

    /// Where it has no room next to the history, it opens over it.
    fn toggle_inspector(window: &Window, cx: &mut App) {
        let state = Preferences::get(cx).inspector();
        let narrow = !inspector_fits(window);
        let next = match state {
            InspectorState::Closed | InspectorState::Open if narrow => InspectorState::Maximized,
            InspectorState::Closed => InspectorState::Open,
            InspectorState::Open | InspectorState::Maximized => InspectorState::Closed,
        };
        Self::set_inspector(next, cx);
    }

    fn set_sidebar(open: bool, cx: &mut App) {
        Preferences::update(cx, |preferences| preferences.sidebar_open = open);
        cx.refresh_windows();
    }

    fn remote(&mut self, action: RemoteAction, window: &mut Window, cx: &mut Context<Self>) {
        self.session
            .update(cx, |session, cx| session.remote(action, window, cx));
    }

    fn step_repository(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.session.update(cx, |session, cx| {
            let count = session.entries.len();
            let current = session.path().map(ToOwned::to_owned);
            let index = session
                .entries
                .iter()
                .position(|entry| Some(&entry.path) == current.as_ref());
            if let Some(index) = index.filter(|_| count > 1) {
                let next = if forward {
                    index + 1
                } else {
                    index + count - 1
                } % count;
                let path = session.entries[next].path.clone();
                session.open(&path, window, cx);
            }
        });
    }

    fn header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let dark = cx.palette().dark;
        let italian = i18n::language() == Language::Italian;
        let open = self.session.read(cx).repository.is_some();
        TitleBar::new()
            .window_controls(false)
            .when(!open, |this| {
                let shell = cx.palette().surface_shell;
                this.bg(shell).border_color(shell)
            })
            .h(px(54.))
            .pr(px(16.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(8.))
                    .when(!cfg!(target_os = "macos"), |this| this.pl(px(4.)))
                    .children(open.then(|| self.tabs.clone())),
            )
            .child(
                h_flex()
                    .flex_none()
                    .occlude()
                    .gap(px(8.))
                    .pl(px(8.))
                    .child(round("settings", "gear-six", t("settings.title")).on_click(
                        move |_, window, cx| {
                            let page = (!open).then_some("about");
                            super::menus::open_settings(page, window, cx);
                        },
                    ))
                    .child({
                        let key = if dark {
                            "common.nextLightTheme"
                        } else {
                            "common.nextDarkTheme"
                        };
                        let name = if dark { "sun" } else { "moon" };
                        round("theme", name, t(key)).on_click(|_, _, cx| toggle_theme(cx))
                    })
                    .child(
                        bar_pill("language", if italian { "IT" } else { "EN" })
                            // As high as the round ones where there are no tabs.
                            .h(px(if open { 30. } else { 34. }))
                            .icon(icon("translate"))
                            .tooltip(t("common.changeLanguage"))
                            .on_click(|_, _, cx| toggle_language(cx)),
                    )
                    .children(window_buttons(window)),
            )
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let preferences = Preferences::get(cx);
        let (sidebar, inspector) = (preferences.sidebar_open, preferences.inspector_open);
        let shown = preferences.toolbar.clone();
        let session = self.session.read(cx);
        let open = session.repository.is_some();
        let busy = session.running.is_some();
        let (ahead, behind) = session
            .status
            .as_ref()
            .map_or((0, 0), |status| (status.ahead, status.behind));
        let ended = session.ended;
        let remote = |id: &'static str,
                      name: &'static str,
                      key: &str,
                      action,
                      count: u32,
                      keys: &str| {
            let sign = match ended {
                Some((last, true)) if last == action => icon("check").text_color(p.success),
                Some((last, false)) if last == action => icon("warning-circle").text_color(p.error),
                _ => icon(name),
            };
            strong_bar_pill(id, t(key))
                .icon(sign)
                .loading(session.is_running(action))
                .disabled(!open || busy)
                .tooltip(format!("{} ({})", t(key), shortcut(keys)))
                .when(count > 0, |this| this.child(sync_count(count, cx)))
                .on_click(cx.listener(move |this, _, window, cx| this.remote(action, window, cx)))
        };
        h_flex()
            .flex_none()
            .h(px(46.))
            .px(px(16.))
            .gap(px(8.))
            .border_b_1()
            .border_color(p.border_subtle)
            .bg(p.surface_primary)
            .child(
                toggle("sidebar", "git-branch", t("sidebar.branches"), sidebar, cx)
                    .disabled(!open)
                    .on_click(move |_, _, cx| Self::set_sidebar(!sidebar, cx)),
            )
            .child(remote(
                "fetch",
                "cloud-arrow-down",
                "actions.fetch",
                RemoteAction::Fetch,
                0,
                "shift-f",
            ))
            .child(remote(
                "pull",
                "download-simple",
                "actions.pull",
                RemoteAction::Pull,
                behind,
                "shift-l",
            ))
            .child(remote(
                "push",
                "upload-simple",
                "actions.push",
                RemoteAction::Push,
                ahead,
                "shift-p",
            ))
            .child(div().flex_1())
            .children(self.update_button(cx))
            .when(shown.gitflow, |this| {
                this.child(
                    bar_pill("gitflow", t("gitflow.eyebrow"))
                        .icon(icon("git-fork"))
                        .tooltip(t("gitflow.eyebrow"))
                        .disabled(!open)
                        .on_click(|_, window, cx| super::menus::open_gitflow(window, cx)),
                )
            })
            .when(shown.terminal, |this| {
                this.child(
                    bar_pill("terminal", t("actions.terminal"))
                        .icon(icon("terminal-window"))
                        .tooltip(t("actions.terminal"))
                        .disabled(!open)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let Some(path) = this.session.read(cx).path() else {
                                return;
                            };
                            if let Err(error) = open_terminal(path) {
                                toast_error(&error, window, cx);
                            }
                        })),
                )
            })
            .when(shown.explorer, |this| {
                this.child(
                    bar_pill("explorer", t("actions.explorer"))
                        .icon(icon("folder-open"))
                        .tooltip(t("actions.explorer"))
                        .disabled(!open)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let Some(path) = this.session.read(cx).path() else {
                                return;
                            };
                            match path.read_dir() {
                                Ok(_) => cx.open_with_system(path),
                                Err(error) => {
                                    toast(Tone::Error, error.to_string(), window, cx);
                                }
                            }
                        })),
                )
            })
            .child(
                toggle(
                    "inspector",
                    "sidebar-simple",
                    t("details.eyebrow"),
                    inspector,
                    cx,
                )
                .disabled(!open)
                .on_click(|_, window, cx| Self::toggle_inspector(window, cx)),
            )
    }

    fn update_button(&self, cx: &App) -> Option<AnyElement> {
        use gittree_services::updates::UpdateStatus;
        let state = &self.session.read(cx).update;
        let (name, label) = match &state.status {
            UpdateStatus::Available => ("download-simple", new_version(state)),
            UpdateStatus::Downloading(progress) => (
                "circle-notch",
                tr!("updates.downloading", progress = progress),
            ),
            UpdateStatus::Downloaded => super::menus::update_action(state.package),
            UpdateStatus::Installing => ("circle-notch", t("updates.installing")),
            _ => return None,
        };
        let busy = matches!(
            state.status,
            UpdateStatus::Downloading(_) | UpdateStatus::Installing
        );
        let button = strong_bar_pill("update", label)
            .primary()
            .icon(icon(name))
            .loading(busy);
        Some(
            button
                .on_click(|_, window, cx| super::menus::continue_update(window, cx))
                .into_any_element(),
        )
    }

    fn center(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let p = *cx.palette();
        let mode = session.mode;
        let changes = session.worktree.as_ref().map(|tree| tree.files.len());
        let owner = self.session.clone();
        let modes = segmented(
            "workspace-mode",
            26.,
            [
                Segment::new(WorkspaceMode::History, t("workspace.history"))
                    .icon("git-commit")
                    .tight(),
                Segment::new(WorkspaceMode::Changes, t("workspace.changes"))
                    .icon("files")
                    .count(changes.unwrap_or(0))
                    .tight(),
                Segment::new(WorkspaceMode::PullRequests, t("workspace.pullRequests"))
                    .icon("git-pull-request")
                    .tight(),
            ],
            mode,
            move |mode, window, cx| {
                owner.update(cx, |session, cx| session.set_mode(mode, window, cx));
            },
            cx,
        );
        let (shown, content) = match mode {
            WorkspaceMode::History => ("show-history", self.history.clone().into_any_element()),
            WorkspaceMode::Changes => ("show-changes", self.changes.clone().into_any_element()),
            WorkspaceMode::PullRequests => {
                ("show-pulls", self.pull_requests.clone().into_any_element())
            }
        };
        let drawer = agents::enabled(cx) && session.drawer.is_some();
        let height = drawer_height(window, cx);
        let width = inner_width(window);
        let wide = width > px(1180.);
        // In between, the inspector takes the room of the title.
        let titled = width > px(1500.) || (width > px(960.) && !inspector_fits(window));
        let (caption, title) = match mode {
            WorkspaceMode::History => ("history.eyebrow", "history.title"),
            WorkspaceMode::Changes => ("changes.eyebrow", "changes.title"),
            WorkspaceMode::PullRequests => ("pullRequests.eyebrow", "pullRequests.title"),
        };
        let waiting = !session.loaded;
        panel(cx)
            .flex_1()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(72.))
                    .px(px(16.))
                    .gap(px(16.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .when(titled, |this| {
                        let text = title_block(t(caption).to_uppercase(), t(title), cx);
                        this.child(
                            h_flex()
                                .flex_none()
                                .min_w(px(132.))
                                .gap(px(12.))
                                .child(text)
                                .when(waiting, |this| {
                                    this.child(
                                        h_flex()
                                            .gap(px(6.))
                                            .text_size(px(11.))
                                            .text_color(p.text_tertiary)
                                            .child(turning(p.primary))
                                            .child(t("common.loading")),
                                    )
                                }),
                        )
                    })
                    .child(modes)
                    .when(mode == WorkspaceMode::History, |this| {
                        let search = h_flex()
                            .id("search")
                            .flex_1()
                            .min_w(px(40.))
                            .h(px(38.))
                            .px(px(12.))
                            .gap(px(8.))
                            .rounded_full()
                            .border_1()
                            .border_color(match p.dark {
                                true => p.border_strong,
                                false => p.border_default,
                            })
                            .font_family(FONT_BUTTON)
                            .text_color(p.text_tertiary)
                            .cursor_text()
                            .child(icon("magnifying-glass").size(px(13.)).flex_none())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(t("search.trigger")),
                            )
                            .when(wide, |this| this.child(key_hint(shortcut("p"), cx)))
                            .on_click(|_, window, cx| super::menus::open_search(window, cx));
                        this.child(reacting("search-touch", search, move |search, touched| {
                            search.bg(mix(p.surface_input, p.surface_hover, touched.color))
                        }))
                    }),
            )
            .child(div().flex_1().min_h_0().w_full().child(match self.turned {
                true => {
                    let content = div().size_full().child(content);
                    enter(shown, point(px(0.), px(6.)), content).into_any_element()
                }
                false => content,
            }))
            .when(drawer, |this| {
                this.child(self.handle(Edge::Drawer, window, cx)).child(
                    div()
                        .flex_none()
                        .h(px(height))
                        .w_full()
                        .border_t_1()
                        .border_color(p.border_strong)
                        .child(self.drawer.clone()),
                )
            })
            .child(panel_corners(cx))
            .into_any_element()
    }

    fn handle(
        &self,
        edge: Edge,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let id = match edge {
            Edge::Sidebar => "resize-sidebar",
            Edge::Inspector => "resize-inspector",
            Edge::Drawer => "resize-drawer",
        };
        if edge == Edge::Drawer {
            return div()
                .id(id)
                .flex_none()
                .w_full()
                .h(px(6.))
                .cursor_row_resize()
                .tab_index(0)
                .hover(move |style| style.bg(p.surface_active))
                .focus_visible(move |style| style.bg(p.border_focus))
                .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                    let step = match event.keystroke.key.as_str() {
                        "up" => 16.,
                        "down" => -16.,
                        _ => return cx.propagate(),
                    };
                    let height = (drawer_height(window, cx) + step).max(180.);
                    Preferences::update(cx, |it| it.drawer_height = height);
                    cx.notify();
                }))
                .on_drag(Resize(edge), |drag, _, _, cx| cx.new(|_| Resize(drag.0)));
        }
        let held = self.held == Some(edge) && cx.has_active_drag();
        let held = if held { 1. } else { 0. };
        let touched = Touched::new((ElementId::from(id), "touch"), true, window, cx);
        let held = follow(
            (ElementId::from(id), "held"),
            held,
            motion::FAST,
            Curve::Smooth,
            window,
            cx,
        );
        let lit = touched.color.max(held);
        div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .flex_none()
            .w(HANDLE)
            .h_full()
            .justify_center()
            .cursor_col_resize()
            .child(
                div()
                    .flex_none()
                    .rounded_full()
                    .w(px(3. + held))
                    .h(px(34.5 + 13.5 * lit + 22. * held))
                    .bg(mix(p.border_default, p.primary, lit)),
            )
            .child(touched.sense(px(0.)))
            .on_drag(Resize(edge), |drag, _, _, cx| cx.new(|_| Resize(drag.0)))
            .on_click(cx.listener(move |_, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    let defaults = Preferences::default();
                    Preferences::update(cx, |preferences| match edge {
                        Edge::Sidebar => preferences.sidebar_width = defaults.sidebar_width,
                        Edge::Inspector => preferences.inspector_width = defaults.inspector_width,
                        Edge::Drawer => preferences.drawer_height = defaults.drawer_height,
                    });
                    cx.notify();
                }
            }))
    }

    fn resize(
        &mut self,
        event: &DragMoveEvent<Resize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edge = event.drag(cx).0;
        self.held = Some(edge);
        let x: f32 = event.event.position.x.into();
        let left: f32 = event.bounds.left().into();
        let right: f32 = event.bounds.right().into();
        let space = f32::from(inner_width(window));
        // Written to disk with the next saved change; a file for every
        // movement would be too much.
        let preferences = cx.global_mut::<Preferences>();
        match edge {
            Edge::Sidebar => preferences.sidebar_width = (x - left - 5.).clamp(220., 380.),
            Edge::Inspector => {
                let limit = (space * 0.6).clamp(300., 620.);
                preferences.inspector_width = (right - x - 5.).clamp(300., limit);
            }
            Edge::Drawer => {
                let y = f32::from(event.event.position.y);
                let height = f32::from(event.bounds.bottom()) - 15. - y;
                preferences.drawer_height = height.max(180.);
            }
        }
        cx.notify();
    }

    fn workspace(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let preferences = Preferences::get(cx);
        let (sidebar, sidebar_width) = (preferences.sidebar_open, px(preferences.sidebar_width));
        let inspector_width = px(preferences.inspector_width);
        let state = preferences.inspector();
        let inspector = state == InspectorState::Open && inspector_fits(window);
        let panels = h_flex()
            .id("panels")
            .flex_1()
            .min_h_0()
            .items_stretch()
            .p(px(12.))
            .on_drag_move(cx.listener(Self::resize))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|_, _, _, cx| Preferences::update(cx, |_| ())),
            );
        if state == InspectorState::Maximized {
            let inspector = panel(cx)
                .size_full()
                .child(self.inspector.clone())
                .child(panel_corners(cx));
            let inspector = enter("maximized", point(px(48.), px(0.)), inspector);
            return panels
                .child(div().flex_1().min_w_0().child(inspector))
                .into_any_element();
        }
        let mut part = |name: &'static str, open: bool| {
            let open = if open { 1. } else { 0. };
            let (time, curve) = (motion::NORMAL, Curve::Settle);
            follow(name, open, time, curve, window, cx)
        };
        let (left, right) = (
            part("sidebar-part", sidebar),
            part("inspector-part", inspector),
        );
        // The room of a panel opens while the panel comes in, so that what is
        // next to it moves together with it.
        let room = |width: Pixels, part: f32| {
            div()
                .relative()
                .flex_none()
                .h_full()
                .w((width + HANDLE) * part)
        };
        let beside = |width: Pixels, part: f32| {
            h_flex()
                .absolute()
                .top_0()
                .bottom_0()
                .w(width + HANDLE)
                .items_stretch()
                .opacity(part)
        };
        // They come back from behind the Inspector.
        let back = |content: gpui::Div| {
            let below = if self.restored == 0 { 0. } else { 12. };
            enter(("back", self.restored), point(px(0.), px(below)), content)
        };
        let whole = || h_flex().size_full().items_stretch();
        panels
            .when(left > 0., |this| {
                let panel = panel(cx)
                    .flex_none()
                    .w(sidebar_width)
                    .child(self.sidebar.clone())
                    .child(panel_corners(cx));
                let panel = beside(sidebar_width, left)
                    .left(px(-52. * (1. - left)))
                    .child(panel)
                    .child(self.handle(Edge::Sidebar, window, cx));
                this.child(room(sidebar_width, left).child(back(whole().child(panel))))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(back(whole().child(self.center(window, cx)))),
            )
            .when(right > 0., |this| {
                let panel = panel(cx)
                    .flex_none()
                    .w(inspector_width)
                    .child(self.inspector.clone())
                    .child(panel_corners(cx));
                let panel = beside(inspector_width, right)
                    .right(px(-52. * (1. - right)))
                    .child(self.handle(Edge::Inspector, window, cx))
                    .child(panel);
                this.child(room(inspector_width, right).child(panel))
            })
            .into_any_element()
    }

    fn banner(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let session = self.session.read(cx);
        let operation = session.operation.as_ref()?;
        if self.banner_hidden || session.screen == Screen::Conflicts {
            return None;
        }
        let p = *cx.palette();
        let name = crate::session::operation_name(operation);
        let count = operation.conflicts.len();
        let detail = match count {
            0 => tr!("operationBanner.readyToContinue", operation = name),
            _ => tr!("operationBanner.conflictsRemaining", count = count),
        };
        let mut files = operation
            .conflicts
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if count > 3 {
            let more = tr!("operationBanner.andMore", count = count - 3);
            files = format!("{files} {more}");
        }
        let title = h_flex()
            .gap(px(8.))
            .line_height(px(16.))
            .child(
                eyebrow(
                    tr!("conflicts.operation", operation = name).to_uppercase(),
                    cx,
                )
                .line_height(px(16.))
                .text_color(p.warning_text)
                .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .child(detail),
            );
        let small = |id: &'static str, key: &str| {
            small_pill(id, t(key))
                .border_1()
                .border_color(p.border_default)
        };
        // Under the words, where there is no room for both.
        let narrow = window.viewport_size().width <= px(900.);
        let actions = h_flex()
            .flex_none()
            .gap(px(4.))
            .when(narrow, |this| this.w_full().justify_end())
            .child(
                small_pill("banner-resolve", t("operationBanner.resolve"))
                    .primary()
                    .icon(icon("wrench"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session.update(cx, |session, cx| {
                            session.show_screen(Screen::Conflicts, cx);
                        });
                    })),
            )
            .child(
                small("banner-refresh", "operationBanner.refresh")
                    .icon(icon("arrows-clockwise"))
                    .loading(session.looking)
                    .tooltip(t("operationBanner.refreshTitle"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.session
                            .update(cx, |session, cx| session.refresh_operation(window, cx));
                    })),
            )
            .child(
                small("banner-abort", "operationBanner.abort")
                    .icon(icon("x-circle"))
                    .on_click(|_, window, cx| super::menus::abort_operation(window, cx)),
            )
            .child(
                small_icon_button("banner-close", "x", t("common.close"))
                    .size(px(28.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.banner_hidden = true;
                        cx.notify();
                    })),
            );
        let card =
            h_flex()
                .relative()
                .when(narrow, |this| this.flex_wrap())
                .min_h(px(52.))
                .py(px(8.))
                .pl(px(14.))
                .pr(px(12.))
                .gap(px(12.))
                .rounded(RADIUS_PANEL)
                .border_1()
                .border_color(p.border_subtle.blend(p.warning.opacity(0.22)))
                .bg(p.surface_primary)
                .shadow(p.shadow(Height::Low))
                // The left side is thicker and has its own color.
                .child(
                    div()
                        .absolute()
                        .left(px(-1.))
                        .top(px(-1.))
                        .bottom(px(-1.))
                        .w(RADIUS_PANEL)
                        .overflow_hidden()
                        .child(
                            div()
                                .w(RADIUS_PANEL * 2.)
                                .h_full()
                                .rounded_l(RADIUS_PANEL)
                                .border_l_3()
                                .border_color(p.warning),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .size(px(30.))
                        .justify_center()
                        .rounded_full()
                        .bg(p.warning_soft)
                        .text_color(p.warning_text)
                        .child(icon("warning-circle").size(px(16.))),
                )
                .child(v_flex().flex_1().min_w_0().gap(px(2.)).child(title).when(
                    count > 0,
                    |this| {
                        this.child(
                            div()
                                .truncate()
                                .font_family(mono(cx))
                                .text_size(px(11.))
                                .line_height(relative(1.4))
                                .text_color(p.text_tertiary)
                                .child(files),
                        )
                    },
                ))
                .child(actions);
        Some(enter(
            "operation-banner",
            point(px(0.), px(-8.)),
            div().flex_none().px(px(12.)).pt(px(8.)).child(card),
        ))
    }

    fn status_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let corners = window_corner_radii(window, cx);
        let session = self.session.read(cx);
        let name = session.path().map(crate::format::folder_name);
        let branch = session.current_branch().to_owned();
        let state = session.status.as_ref().map(|status| {
            let key = match status.is_clean() {
                true => "statusBar.clean",
                false => "statusBar.modified",
            };
            match (status.ahead, status.behind) {
                (0, 0) => t(key).to_string(),
                (ahead, 0) => format!("↑{ahead}"),
                (0, behind) => format!("↓{behind}"),
                (ahead, behind) => format!("↑{ahead} ↓{behind}"),
            }
        });
        h_flex()
            .flex_none()
            .h(px(28.))
            .px(px(16.))
            .gap(px(12.))
            .rounded_bl(corners.bottom_left)
            .rounded_br(corners.bottom_right)
            .border_t_1()
            .border_color(p.border_subtle)
            .bg(p.surface_primary)
            .text_size(px(10.5))
            .text_color(p.text_tertiary)
            .when_some(name, |this, name| {
                this.child(div().size(px(7.)).rounded_full().bg(p.success))
                    .child(name)
            })
            .when(!branch.is_empty(), |this| {
                this.child(tr!("statusBar.onBranch", branch = branch))
            })
            .child(div().flex_1())
            .children(state)
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let corners = window_corner_radii(window, cx);
        let maximized = Preferences::get(cx).inspector() == InspectorState::Maximized;
        if std::mem::replace(&mut self.maximized, maximized) && !maximized {
            self.restored += 1;
        }
        let mode = self.session.read(cx).mode;
        let open = self.session.read(cx).repository.is_some();
        self.turned |= !open || *self.first.get_or_insert(mode) != mode;
        let screen = if !open {
            super::menus::welcome(window, cx)
        } else {
            self.workspace(window, cx)
        };
        v_flex()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .rounded_tl(corners.top_left)
            .rounded_tr(corners.top_right)
            .rounded_bl(corners.bottom_left)
            .rounded_br(corners.bottom_right)
            .bg(p.surface_shell)
            .text_color(p.text_primary)
            .on_action(|_: &OpenRepository, window, cx| super::menus::open_folder(window, cx))
            .on_action(|_: &Search, window, cx| super::menus::open_search(window, cx))
            .on_action(|_: &NewBranch, window, cx| super::menus::new_branch(window, cx))
            .on_action(cx.listener(|this, _: &Fetch, window, cx| {
                this.remote(RemoteAction::Fetch, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Pull, window, cx| {
                this.remote(RemoteAction::Pull, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Push, window, cx| {
                this.remote(RemoteAction::Push, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextRepository, window, cx| {
                this.step_repository(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousRepository, window, cx| {
                this.step_repository(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RestoreInspector, window, cx| {
                let maximized = Preferences::get(cx).inspector() == InspectorState::Maximized;
                let free = !window.has_active_dialog(cx);
                if maximized && free {
                    Self::set_inspector(InspectorState::Open, cx);
                } else if !free || !this.sidebar.update(cx, Sidebar::clear_selection) {
                    cx.propagate();
                }
            }))
            .child(self.scroll.layer())
            .child(self.header(window, cx))
            .when(open, |this| this.child(self.toolbar(cx)))
            .children(self.banner(window, cx))
            .child(screen)
            .when(open, |this| this.child(self.status_bar(window, cx)))
            .children(window_over(self.page.as_ref(), cx))
            .children(frame::resize_edges(window))
            .child(top_layers(window, cx))
    }
}

fn drawer_height(window: &Window, cx: &App) -> f32 {
    agents::drawer_height(f32::from(window.viewport_size().height) - 250., cx)
}

/// The screens that open over the workspace.
fn window_over(page: Option<&(Screen, AnyView)>, cx: &App) -> Option<impl IntoElement + use<>> {
    let (screen, view) = page?;
    let id = view.entity_id();
    let fade = |over: gpui::Div| fade_in(motion::FAST, ("over", id), over);
    let page = || {
        let (time, from) = (motion::SLOW, point(px(0.), px(12.)));
        let page = div().size_full().child(view.clone());
        enter_in(time, ("page", id), from, page)
    };
    let over = div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(cx.palette().modal_backdrop);
    match screen {
        Screen::Merge { .. } => {
            let merge = view.clone().downcast::<Merge>();
            let over = over.on_mouse_down(MouseButton::Left, move |_, _, cx| {
                if let Ok(merge) = &merge {
                    merge.update(cx, |merge, cx| merge.close(cx));
                }
            });
            Some(fade(over.child(view.clone())))
        }
        // The others leave the window behind them as it is.
        _ => Some(fade(
            over.bg(gpui::transparent_black()).p(px(12.)).child(page()),
        )),
    }
}

/// Round button with a border, for the header.
fn round(id: &'static str, name: &'static str, label: SharedString) -> Button {
    icon_button(id, name, label)
}

/// The window buttons, where the system does not draw its own.
pub fn window_buttons(window: &Window) -> Vec<Button> {
    use gpui::WindowControlArea;
    if !frame::draws_buttons(window) {
        return Vec::new();
    }
    let supported = window.window_controls();
    let maximized = window.is_maximized();
    let (resize, resize_label) = match maximized {
        true if cfg!(windows) => ("copy-simple", "common.restore"),
        true => ("corners-in", "common.restore"),
        false => ("square", "common.maximize"),
    };
    let entries = [
        (
            "minimize",
            "minus",
            "common.minimize",
            WindowControlArea::Min,
            supported.minimize,
        ),
        (
            "zoom",
            resize,
            resize_label,
            WindowControlArea::Max,
            supported.maximize,
        ),
        ("close", "x", "common.close", WindowControlArea::Close, true),
    ];
    let button = |(id, name, key, area, _): (&'static str, _, &str, _, bool)| {
        let button = round(id, name, t(key));
        if cfg!(windows) {
            // Windows runs the action itself for these areas.
            return button.window_control_area(area);
        }
        button.on_click(move |_, window, cx| match area {
            WindowControlArea::Min => window.minimize_window(),
            WindowControlArea::Max => window.zoom_window(),
            _ => {
                if can_leave(window, cx, |window, _| window.remove_window()) {
                    window.remove_window();
                }
            }
        })
    };
    entries
        .into_iter()
        .filter(|entry| entry.4)
        .map(button)
        .collect()
}

/// What the button and the message say of a newer version.
pub fn new_version(state: &gittree_services::updates::UpdateState) -> SharedString {
    match &state.available {
        Some(version) => tr!("updates.availableVersion", version = version),
        None => t("updates.available"),
    }
}

/// Commits to pull or to push, on the button that does it.
fn sync_count(count: u32, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    h_flex()
        .flex_none()
        .justify_center()
        .h(px(18.))
        .min_w(px(18.))
        .ml(px(2.))
        .px(px(5.))
        .rounded_full()
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_primary)
        .text_size(px(9.))
        .child(count.to_string())
}

/// Pill that stays pressed while its panel is open.
fn toggle(id: &'static str, name: &'static str, label: SharedString, on: bool, cx: &App) -> Button {
    let p = cx.palette();
    bar_pill(id, label)
        .icon(icon(name))
        .aria_selected(on)
        .when(on, |this| {
            this.bg(p.primary_soft)
                .border_color(p.border_strong)
                .text_color(p.text_primary)
        })
}

/// `Ctrl+Shift+F`, or `⌘⇧F` on macOS.
pub fn shortcut(keys: &str) -> String {
    let (shift, key) = match keys.strip_prefix("shift-") {
        Some(key) => (true, key),
        None => (false, keys),
    };
    let key = key.to_uppercase();
    if cfg!(target_os = "macos") {
        format!("⌘{}{key}", if shift { "⇧" } else { "" })
    } else {
        format!("Ctrl+{}{key}", if shift { "Shift+" } else { "" })
    }
}

pub fn key_hint(text: String, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    div()
        .flex_none()
        // The letters of 1.x are a little closer.
        .px(px(6.2))
        .rounded(px(7.))
        .border_1()
        .border_color(p.border_default)
        .bg(p.surface_primary)
        .font_family(mono(cx))
        .text_size(px(9.))
        .line_height(px(20.))
        .text_color(p.text_tertiary)
        .child(text)
}

pub fn toggle_theme(cx: &mut App) {
    Preferences::update(cx, |preferences| {
        preferences.appearance = match preferences.appearance {
            Appearance::Light => Appearance::Dark,
            Appearance::Dark => Appearance::Light,
        };
    });
    theme::apply(cx);
}

pub fn toggle_language(cx: &mut App) {
    let (language, code) = match i18n::language() {
        Language::Italian => (Language::English, LanguageCode::English),
        Language::English => (Language::Italian, LanguageCode::Italian),
    };
    Preferences::update(cx, |preferences| preferences.language = Some(code));
    i18n::set_language(language, cx);
}
