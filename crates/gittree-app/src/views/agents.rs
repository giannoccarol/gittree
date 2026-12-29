//! Worktrees and the agents that work in them.

use gittree_core::git::{Repository, Worktree};
use gittree_services::agents::{
    AgentKind, AgentTask, NewTask, NewWorktree, SetupRecipe, TaskEventKind, TaskStatus,
};
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, FontWeight, SharedString, Window, div, px};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};
use std::path::{Path, PathBuf};

use super::menus::choose_folder;
use super::terminal::TerminalView;
use crate::assets::icon;
use crate::format::{folder_name, iso_date_time};
use crate::i18n::t;
use crate::preferences::Preferences;
use crate::services::{Services, open_terminal};
use crate::session::{Session, SessionEvent};
use crate::theme::{ActivePalette, RADIUS};
use crate::tr;
use crate::ui::{
    Align, Disableable, Form, Menu, Question, Segment, Tone, badge, danger_item, dropdown,
    empty_state, hint, icon_button, list_row, menu_item, primary, ring, segmented, small_pill,
    toast_error,
};
use crate::work::Work;

const TITLE_LIMIT: usize = 120;
const PROMPT_LIMIT: usize = 32_768;

pub fn enabled(cx: &App) -> bool {
    Services::get(cx).agents.settings().agents_enabled
}

/// Name and color of the state of a session.
fn state_of(task: &AgentTask) -> (SharedString, Tone) {
    if task.needs_attention {
        return (t("agents.status.attention"), Tone::Warning);
    }
    let (key, tone) = match task.status {
        TaskStatus::Queued => ("agents.status.queued", Tone::Warning),
        TaskStatus::Preparing => ("agents.status.preparing", Tone::Warning),
        TaskStatus::Running => ("agents.status.running", Tone::Success),
        TaskStatus::Stopping => ("agents.status.stopping", Tone::Neutral),
        TaskStatus::Completed => ("agents.status.completed", Tone::Neutral),
        TaskStatus::Failed => ("agents.status.failed", Tone::Error),
        TaskStatus::Stopped => ("agents.status.stopped", Tone::Neutral),
        TaskStatus::Interrupted => ("agents.status.interrupted", Tone::Error),
        TaskStatus::Archived => ("agents.status.archived", Tone::Neutral),
    };
    (t(key), tone)
}

fn event_of(kind: TaskEventKind) -> (&'static str, SharedString) {
    let (name, key) = match kind {
        TaskEventKind::Queued => ("queue", "agents.event.queued"),
        TaskEventKind::Preparing => ("package", "agents.event.preparing"),
        TaskEventKind::Running => ("play", "agents.event.running"),
        TaskEventKind::Attention => ("bell", "agents.event.attention"),
        TaskEventKind::GitChanged => ("git-diff", "agents.event.gitChanged"),
        TaskEventKind::Stopping => ("stop", "agents.event.stopping"),
        TaskEventKind::Stopped => ("stop-circle", "agents.event.stopped"),
        TaskEventKind::Completed => ("check-circle", "agents.event.completed"),
        TaskEventKind::Failed => ("warning-circle", "agents.event.failed"),
        TaskEventKind::Interrupted => ("plugs", "agents.event.interrupted"),
        TaskEventKind::Archived => ("archive", "agents.event.archived"),
    };
    (name, t(key))
}

/// A worktree of the open repository with the session that works in it, or
/// the last one that did.
struct Place {
    worktree: Worktree,
    /// It is the open repository.
    main: bool,
    /// Git lists the main worktree first, and never removes it.
    first: bool,
    task: Option<AgentTask>,
}

impl Place {
    fn folder(&self) -> SharedString {
        if self.main {
            t("agents.main")
        } else {
            folder_name(&self.worktree.path).into()
        }
    }
}

fn places(session: &Session, cx: &App) -> Vec<Place> {
    let tasks = match session.path() {
        Some(path) => Services::get(cx).agents.tasks(Some(path)),
        None => Vec::new(),
    };
    let place = |(index, worktree): (usize, &Worktree)| {
        let here = |task: &&AgentTask| {
            task.status != TaskStatus::Archived && task.worktree_path == worktree.path
        };
        let active = tasks.iter().filter(here).find(|it| it.status.is_active());
        Place {
            worktree: worktree.clone(),
            main: session.path() == Some(worktree.path.as_path()),
            first: index == 0,
            task: active.or_else(|| tasks.iter().find(here)).cloned(),
        }
    };
    session.worktrees.iter().enumerate().map(place).collect()
}

fn branch_name(worktree: &Worktree) -> SharedString {
    worktree
        .branch
        .clone()
        .map_or_else(|| t("agents.detached"), Into::into)
}

/// Rows for the sidebar.
pub fn worktree_rows(session: &Entity<Session>, cx: &App) -> Vec<AnyElement> {
    let p = *cx.palette();
    let enabled = enabled(cx);
    let row = |(index, place): (usize, Place)| {
        let folder = place.folder();
        let Place { worktree, task, .. } = &place;
        let dirty = worktree.status.is_some_and(|status| status.changes > 0)
            || task.as_ref().is_some_and(|task| task.changes > 0);
        // Without a branch, the commit says where it is.
        let name: SharedString = match &worktree.branch {
            Some(branch) => branch.clone().into(),
            None if worktree.head.is_empty() => t("agents.detached"),
            None => worktree.head.clone().into(),
        };
        let agent = task.as_ref().map(|task| task.agent.id());
        list_row(("worktree", index), false, cx)
            .cursor_default()
            .h(px(43.))
            .flex_none()
            .pl(px(8.))
            .pr(px(4.))
            .gap(px(8.))
            .child(div().flex_none().size(px(7.)).rounded_full().bg(if dirty {
                p.warning
            } else {
                p.success
            }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id(("worktree-name", index))
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(px(18.))
                            .tooltip(hint(name.clone()))
                            .child(name),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(p.text_tertiary)
                            .child(folder),
                    ),
            )
            .when(worktree.locked.is_some(), |this| {
                this.child(icon("lock-key").size(px(14.)).text_color(p.text_tertiary))
            })
            .when_some(agent, |this, agent| {
                this.child(
                    div()
                        .id(("worktree-agent", index))
                        .flex_none()
                        .tooltip(hint(agent))
                        .child(icon("robot").size(px(14.)).text_color(p.signal_text)),
                )
            })
            .child(
                icon_button(("worktree-menu", index), "dots-three", t("agents.actions"))
                    .opens(Align::Right, move |menu, _, _| {
                        worktree_menu(menu, &place, enabled)
                    }),
            )
            .into_any_element()
    };
    places(session.read(cx), cx)
        .into_iter()
        .enumerate()
        .map(row)
        .collect()
}

fn open_worktree(path: PathBuf, window: &mut Window, cx: &mut App) {
    Session::global(cx).update(cx, |session, cx| session.add(vec![path], window, cx));
}

fn worktree_menu(menu: Menu, place: &Place, enabled: bool) -> Menu {
    let worktree = &place.worktree;
    let path = || worktree.path.clone();
    let (opened, terminal, locked, removed) = (path(), path(), path(), path());
    let (started, shared) = (worktree.clone(), place.main || place.first);
    let lock = worktree.locked.is_none();
    let (lock_icon, lock_text) = if lock {
        ("lock-key", "agents.lock")
    } else {
        ("lock-key-open", "agents.unlock")
    };
    menu.small()
        .item(menu_item(
            "arrow-square-out",
            t("agents.open"),
            None,
            move |window, cx| {
                open_worktree(opened.clone(), window, cx);
            },
        ))
        .when(enabled, |menu| {
            menu.item(menu_item(
                "robot",
                t("agents.startAgent"),
                None,
                move |window, cx| {
                    new_session(Some((started.clone(), shared)), String::new(), window, cx);
                },
            ))
        })
        .item(menu_item(
            "terminal",
            t("agents.externalTerminal"),
            None,
            move |window, cx| {
                if let Err(error) = open_terminal(&terminal) {
                    toast_error(&error, window, cx);
                }
            },
        ))
        .item(menu_item(
            lock_icon,
            t(lock_text),
            None,
            move |window, cx| {
                let directory = locked.clone();
                change_worktrees(window, cx, move |repository| match lock {
                    true => repository.lock_worktree(&directory, "Locked in GitTree"),
                    false => repository.unlock_worktree(&directory),
                });
            },
        ))
        .when(!shared, |menu| {
            menu.item(danger_item(
                "trash",
                t("agents.remove"),
                None,
                move |window, cx| {
                    remove_worktree(removed.clone(), window, cx);
                },
            ))
        })
}

fn change_worktrees(
    window: &mut Window,
    cx: &mut App,
    job: impl FnOnce(&Repository) -> gittree_core::Result<()> + Send + 'static,
) {
    Session::global(cx).update(cx, |session, cx| {
        session.git(window, cx, job, |session, (), window, cx| {
            session.refresh_worktrees(window, cx);
        });
    });
}

fn remove_worktree(directory: PathBuf, window: &mut Window, cx: &mut App) {
    let agents = Services::get(cx).agents.clone();
    if let Err(error) = agents.assert_removable(&directory) {
        return toast_error(&error, window, cx);
    }
    Question {
        title: t("agents.removeTitle"),
        message: tr!("agents.removeConfirm", path = directory.display()),
        action: t("agents.remove"),
        danger: true,
    }
    .ask(window, cx, move |window, cx| {
        let removed = directory.clone();
        let job = move |repository: &Repository| {
            agents.assert_removable(&directory)?;
            repository.remove_worktree(&directory)
        };
        Session::global(cx).update(cx, |session, cx| {
            session.git(window, cx, job, move |session, (), window, cx| {
                if session.entries.iter().any(|entry| entry.path == removed) {
                    session.close_repository(&removed, window, cx);
                }
                session.refresh(None, window, cx);
            });
        });
    });
}

/// Asks what an agent has to do, in a new worktree or in the given one.
/// The flag tells one where the user works too.
pub fn new_session(
    worktree: Option<(Worktree, bool)>,
    prompt: String,
    window: &mut Window,
    cx: &mut App,
) {
    let agents = Services::get(cx).agents.clone();
    if !agents.settings().agents_enabled {
        return crate::ui::toast(Tone::Error, t("agents.featureDisabled"), window, cx);
    }
    match worktree {
        None if agents.settings().worktree_root.as_os_str().is_empty() => {
            choose_folder(window, cx, move |root, window, cx| {
                match agents.set_worktree_root(&root) {
                    Ok(()) => session_form(None, false, prompt, window, cx),
                    Err(error) => toast_error(&error, window, cx),
                }
            });
        }
        Some((worktree, true)) => Question {
            title: t("agents.mainWarningTitle"),
            message: t("agents.mainWarning"),
            action: t("common.continue"),
            danger: false,
        }
        .ask(window, cx, move |window, cx| {
            session_form(Some(worktree), true, prompt, window, cx);
        }),
        other => session_form(
            other.map(|(worktree, _)| worktree),
            false,
            prompt,
            window,
            cx,
        ),
    }
}

fn session_form(
    worktree: Option<Worktree>,
    main: bool,
    prompt: String,
    window: &mut Window,
    cx: &mut App,
) {
    let session = Session::global(cx);
    let Some(repository) = session.read(cx).path().map(Path::to_path_buf) else {
        return;
    };
    let choices = AgentKind::ALL.map(|kind| (kind.id(), agent_label(kind)));
    let recipes = [
        SetupRecipe::Npm,
        SetupRecipe::Pnpm,
        SetupRecipe::Yarn,
        SetupRecipe::Bun,
    ];
    let mut setups = vec![("none", t("agents.noSetup"))];
    setups.extend(recipes.map(|recipe| {
        let (program, arguments) = recipe.command();
        (program, format!("{program} {}", arguments.join(" ")).into())
    }));
    let mut form = Form::new(t("agents.newSession"))
        .eyebrow(t("agents.agents").to_uppercase())
        .action(t("agents.start"))
        .text("title", t("agents.title"), "")
        .limit(TITLE_LIMIT)
        .area("prompt", t("agents.prompt"), prompt)
        .required();
    if worktree.is_none() {
        let base = session.read(cx).branches.current.clone();
        form = form
            .text(
                "base",
                t("agents.baseRef"),
                base.unwrap_or_else(|| "HEAD".to_owned()),
            )
            .code()
            .text("branch", t("agents.branch"), "")
            .optional()
            .code()
            .placeholder("agent/task-shortId");
    }
    form = form
        .choice(
            "agent",
            t("agents.adapter"),
            choices.to_vec(),
            AgentKind::Codex.id(),
        )
        .choice(
            "setup",
            t("agents.setup"),
            setups,
            // The recipe has to be chosen: it runs code of the project.
            "none",
        );
    if worktree.is_none() {
        form = form.flag("custom", t("agents.customPath"), false);
    }
    form.open(window, cx, move |values, window, cx| {
        let agent = values.text("agent");
        let setup = values.text("setup");
        let task = NewTask {
            title: values.text("title"),
            prompt: values.text("prompt").chars().take(PROMPT_LIMIT).collect(),
            agent: AgentKind::ALL
                .into_iter()
                .find(|it| it.id() == agent)
                .unwrap_or(AgentKind::Codex),
            setup: recipes
                .into_iter()
                .find(|recipe| recipe.command().0 == setup),
        };
        if let Some(worktree) = worktree {
            return start(window, cx, move |agents| {
                agents.start_in_worktree(&repository, &worktree.path, task, main)
            });
        }
        let text = |name: &str| Some(values.text(name)).filter(|text| !text.is_empty());
        let request = NewWorktree {
            branch: text("branch"),
            existing_branch: false,
            base: text("base"),
            directory: None,
        };
        if !values.flag("custom") {
            return start(window, cx, move |agents| {
                agents.start_in_new_worktree(&repository, task, request)
            });
        }
        choose_folder(window, cx, move |directory, window, cx| {
            let request = NewWorktree {
                directory: Some(directory),
                ..request
            };
            start(window, cx, move |agents| {
                agents.start_in_new_worktree(&repository, task, request)
            });
        });
    });
}

fn agent_label(kind: AgentKind) -> SharedString {
    match kind {
        AgentKind::OpenCode => "OpenCode / DeepSeek".into(),
        kind => kind.label().into(),
    }
}

/// Runs a request to the agents and goes where the new session works.
fn start(
    window: &mut Window,
    cx: &mut App,
    job: impl FnOnce(&gittree_services::agents::AgentSessions) -> gittree_core::Result<String>
    + Send
    + 'static,
) {
    let agents = Services::get(cx).agents.clone();
    Session::global(cx).update(cx, |_, cx| {
        cx.work(
            window,
            move || job(&agents),
            |session, started, window, cx| match started {
                Ok(id) => {
                    let task = Services::get(cx).agents.task(&id);
                    if let Some(task) = task {
                        activate(session, id, task.worktree_path, window, cx);
                    }
                }
                Err(error) => toast_error(&error, window, cx),
            },
        );
    });
}

/// Opens the worktree of a session, with the drawer under it.
fn activate(
    session: &mut Session,
    id: String,
    worktree: PathBuf,
    window: &mut Window,
    cx: &mut Context<Session>,
) {
    session.show_agent(Some(id), cx);
    if session.path() == Some(worktree.as_path()) {
        session.refresh(None, window, cx);
    } else {
        session.add(vec![worktree], window, cx);
    }
}

fn resume(id: String, window: &mut Window, cx: &mut App) {
    let agents = Services::get(cx).agents.clone();
    Session::global(cx).update(cx, |_, cx| {
        let job = move || agents.resume(&id);
        cx.work(window, job, |_, resumed, window, cx| {
            if let Err(error) = resumed {
                toast_error(&error, window, cx);
            }
        });
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateFilter {
    All,
    Active,
    Attention,
    Finished,
}

impl StateFilter {
    fn matches(self, task: Option<&AgentTask>) -> bool {
        match self {
            Self::All => true,
            Self::Active => task.is_some_and(|task| task.status.is_active()),
            Self::Attention => task.is_some_and(|task| task.needs_attention),
            Self::Finished => task.is_some_and(|task| !task.status.is_active()),
        }
    }
}

/// The sidebar while it shows the agents.
pub struct AgentPanel {
    session: Entity<Session>,
    state: StateFilter,
    agent: Option<AgentKind>,
}

impl AgentPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        Self {
            session,
            state: StateFilter::All,
            agent: None,
        }
    }

    fn card(&self, index: usize, place: Place, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let (folder, shared) = (place.folder(), place.main || place.first);
        let Place { worktree, task, .. } = place;
        let attention = task.as_ref().is_some_and(|task| task.needs_attention);
        let (state, tone) = match &task {
            Some(task) => state_of(task),
            None => (t("agents.status.available"), Tone::Neutral),
        };
        let (title, subtitle) = match (&task, &worktree.branch) {
            (Some(task), _) => (task.title.clone().into(), task.agent.id().into()),
            (None, Some(branch)) => (branch.clone().into(), folder),
            (None, None) => (t("agents.availableWorktree"), folder),
        };
        let (changes, ahead, behind) = task
            .as_ref()
            .map_or((0, 0, 0), |task| (task.changes, task.ahead, task.behind));
        let button = match &task {
            None => {
                let worktree = worktree.clone();
                small_pill(("agent-start", index), t("agents.startAgent"))
                    .w_full()
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        new_session(Some((worktree.clone(), shared)), String::new(), window, cx);
                    })
            }
            Some(task) if task.status.is_active() => {
                let id = task.id.clone();
                small_pill(("agent-stop", index), t("agents.stop"))
                    .disabled(task.status == TaskStatus::Stopping)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        stop(&id, window, cx);
                    })
            }
            Some(task) => {
                let id = task.id.clone();
                small_pill(("agent-resume", index), t("agents.resume")).on_click(
                    move |_, window, cx| {
                        cx.stop_propagation();
                        resume(id.clone(), window, cx);
                    },
                )
            }
        };
        let button = button.secondary().border_1();
        let (path, id) = (worktree.path.clone(), task.map(|task| task.id));
        let mark = if id.is_some() { "robot" } else { "git-branch" };
        let shown = worktree.clone();
        v_flex()
            .id(("agent-card", index))
            .flex_none()
            .p(px(12.))
            .gap(px(8.))
            .rounded(RADIUS)
            .border_1()
            .border_color(if attention {
                p.warning
            } else {
                p.border_default
            })
            .bg(if attention {
                p.warning_soft
            } else {
                p.surface_secondary
            })
            .cursor_pointer()
            .hover(move |style| style.border_color(p.border_strong).bg(p.surface_hover))
            .tab_index(0)
            .focus_visible(move |style| style.border_color(p.focus_ring).shadow(ring(p.focus_ring)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(mark_icon(mark, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(p.text_tertiary)
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        badge(state, tone, cx)
                            .px(px(7.))
                            .py(px(3.))
                            .text_size(px(11.))
                            .line_height(px(14.))
                            .font_weight(FontWeight::NORMAL),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .child(icon("git-branch").size(px(13.)))
                    .child(div().min_w_0().truncate().child(branch_name(&worktree))),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .child(format!("WIP {changes}"))
                    .child(format!("↑{ahead}"))
                    .child(format!("↓{behind}")),
            )
            .child(h_flex().justify_end().child(button))
            .on_click(move |_, window, cx| match &id {
                None => new_session(Some((shown.clone(), shared)), String::new(), window, cx),
                Some(id) => {
                    let agents = &Services::get(cx).agents;
                    if let Err(error) = agents.acknowledge(id) {
                        log::warn!("Could not mark the session as seen: {error}");
                    }
                    let (id, path) = (id.clone(), path.clone());
                    Session::global(cx).update(cx, |session, cx| {
                        activate(session, id, path, window, cx);
                    });
                }
            })
            .into_any_element()
    }
}

fn mark_icon(name: &'static str, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    h_flex()
        .flex_none()
        .size(px(32.))
        .justify_center()
        .rounded(px(8.))
        .bg(p.signal_soft)
        .text_color(p.signal_text)
        .child(icon(name).size(px(16.)))
}

fn stop(id: &str, window: &mut Window, cx: &mut App) {
    if let Err(error) = Services::get(cx).agents.stop(id) {
        toast_error(&error, window, cx);
    }
}

impl Render for AgentPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let mut places = places(self.session.read(cx), cx);
        places.retain(|place| {
            let task = place.task.as_ref();
            self.state.matches(task)
                && self
                    .agent
                    .is_none_or(|agent| task.is_some_and(|task| task.agent == agent))
        });
        // The last session that changed comes first.
        let updated = |place: &Place| place.task.as_ref().map(|task| task.updated_at.clone());
        places.sort_by_key(|place| std::cmp::Reverse(updated(place)));
        let cards: Vec<_> = places
            .into_iter()
            .enumerate()
            .map(|(index, place)| self.card(index, place, cx))
            .collect();
        let states = vec![
            (StateFilter::All, t("agents.allStatuses")),
            (StateFilter::Active, t("agents.active")),
            (StateFilter::Attention, t("agents.attention")),
            (StateFilter::Finished, t("agents.finished")),
        ];
        let mut agents = vec![(None, t("agents.allProviders"))];
        agents.extend(AgentKind::ALL.map(|kind| (Some(kind), kind.label().into())));
        let (by_state, by_agent) = (cx.weak_entity(), cx.weak_entity());
        let state = dropdown("agent-state", states, &self.state, move |state, _, cx| {
            let _ = by_state.update(cx, |this, cx| {
                this.state = state;
                cx.notify();
            });
        });
        let agent = dropdown("agent-kind", agents, &self.agent, move |agent, _, cx| {
            let _ = by_agent.update(cx, |this, cx| {
                this.agent = agent;
                cx.notify();
            });
        });
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .flex_none()
                    .p(px(12.))
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(
                        primary("new-session", t("agents.newSession"))
                            .icon(icon("plus"))
                            .w_full()
                            .on_click(|_, window, cx| new_session(None, String::new(), window, cx)),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().child(state))
                            .child(div().flex_1().min_w_0().child(agent)),
                    ),
            )
            .child(if cards.is_empty() {
                empty_state("robot", t("agents.noSessions"), cx).into_any_element()
            } else {
                v_flex()
                    .id("agent-cards")
                    .flex_1()
                    .min_h_0()
                    .p(px(12.))
                    .gap(px(8.))
                    .children(cards)
                    .overflow_y_scrollbar()
                    .into_any_element()
            })
    }
}

/// Activity and terminal of a session, under the main view.
pub struct AgentDrawer {
    session: Entity<Session>,
    screen: Entity<TerminalView>,
    terminal: bool,
    shown: Option<String>,
}

impl AgentDrawer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe(&session, |this, _, cx| this.follow(cx)).detach();
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::AgentOutput(id) if this.shown.as_ref() == Some(id) && this.terminal => {
                this.screen.update(cx, |_, cx| cx.notify());
            }
            SessionEvent::Agents => this.follow(cx),
            _ => {}
        })
        .detach();
        Self {
            session,
            screen: cx.new(TerminalView::new),
            terminal: false,
            shown: None,
        }
    }

    /// A session gets its terminal only when it starts.
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.shown.clone_from(&self.session.read(cx).drawer);
        let agents = &Services::get(cx).agents;
        let terminal = self.shown.as_ref().and_then(|id| agents.terminal(id));
        self.screen
            .update(cx, |screen, cx| screen.show(terminal, cx));
        cx.notify();
    }

    fn activity(&self, task: &AgentTask, cx: &App) -> AnyElement {
        let p = *cx.palette();
        if task.events.is_empty() {
            return empty_state("clock", t("agents.noActivity"), cx).into_any_element();
        }
        let last = task.events.len() - 1;
        let events = task.events.iter().rev().enumerate().map(|(index, event)| {
            let (name, text) = event_of(event.kind);
            h_flex()
                .relative()
                .items_start()
                .gap(px(8.))
                .min_h(px(48.))
                .when(index < last, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top(px(28.))
                            .bottom_0()
                            .left(px(14.))
                            .w(px(1.))
                            .bg(p.border_default),
                    )
                })
                .child(
                    h_flex()
                        .flex_none()
                        .size(px(28.))
                        .justify_center()
                        .rounded_full()
                        .bg(p.signal_soft)
                        .text_color(p.signal_text)
                        .child(icon(name).size(px(14.))),
                )
                .child(
                    v_flex()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(text))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.text_tertiary)
                                .child(iso_date_time(&event.timestamp)),
                        ),
                )
        });
        v_flex()
            .id("agent-activity")
            .size_full()
            .px(px(16.))
            .py(px(12.))
            .when_some(task.error.clone(), |this, error| {
                this.child(div().pb(px(12.)).text_color(p.error_text).child(error))
            })
            .children(events)
            .overflow_y_scrollbar()
            .into_any_element()
    }
}

impl Render for AgentDrawer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let task = self
            .shown
            .as_ref()
            .and_then(|id| Services::get(cx).agents.task(id));
        let Some(task) = task else { return div() };
        let place = match task.branch.as_str() {
            "" => folder_name(&task.worktree_path),
            branch => branch.to_owned(),
        };
        let this = cx.weak_entity();
        let tabs = segmented(
            "agent-tabs",
            24.,
            [
                Segment::new(false, t("agents.activity")),
                Segment::new(true, t("agents.terminal")),
            ],
            self.terminal,
            move |terminal, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.terminal = terminal;
                    if terminal {
                        this.screen.read(cx).focus.clone().focus(window, cx);
                    }
                    cx.notify();
                });
            },
            cx,
        );
        let id = task.id.clone();
        let stopping = !task.status.is_active() || task.status == TaskStatus::Stopping;
        let started = Services::get(cx).agents.terminal(&task.id).is_some();
        let body = if !self.terminal {
            self.activity(&task, cx)
        } else if started {
            div()
                .size_full()
                .p(px(8.))
                .child(self.screen.clone())
                .into_any_element()
        } else {
            empty_state("terminal-window", state_of(&task).0, cx).into_any_element()
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(52.))
                    .px(px(12.))
                    .gap(px(12.))
                    .justify_between()
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(8.))
                            .child(mark_icon("robot", cx))
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(task.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.))
                                            .text_color(p.text_tertiary)
                                            .child(format!("{} · {place}", task.agent.id())),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(8.))
                            .child(tabs)
                            .child(
                                small_pill("drawer-stop", t("agents.stop"))
                                    .icon(icon("stop"))
                                    .disabled(stopping)
                                    .on_click(move |_, window, cx| stop(&id, window, cx)),
                            )
                            .child(
                                icon_button("drawer-close", "x", t("common.close")).on_click(
                                    |_, _, cx| {
                                        Session::global(cx)
                                            .update(cx, |session, cx| session.show_agent(None, cx));
                                    },
                                ),
                            ),
                    ),
            )
            .child(div().flex_1().min_h_0().child(body))
    }
}

/// The switch between branches and agents.
pub fn mode_switch(session: &Entity<Session>, cx: &App) -> impl IntoElement + use<> {
    let p = *cx.palette();
    let active = session.read(cx).show_agents;
    let button = |id: &'static str, name: &'static str, key: &str, agents: bool| {
        let session = session.clone();
        let on = active == agents;
        h_flex()
            .id(id)
            .flex_1()
            .h(px(34.))
            .justify_center()
            .gap(px(6.))
            .rounded_full()
            .cursor_pointer()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if on { p.text_primary } else { p.text_secondary })
            .when(on, |this| this.bg(p.surface_primary).shadow_xs())
            .when(!on, |this| {
                this.hover(move |style| style.bg(p.surface_hover))
            })
            .child(icon(name).size(px(16.)))
            .child(t(key))
            .on_click(move |_, _, cx| {
                session.update(cx, |session, cx| {
                    session.show_agents = agents;
                    cx.notify();
                });
            })
    };
    h_flex()
        .flex_none()
        .mx(px(12.))
        .mt(px(12.))
        .p(px(3.))
        .gap(px(2.))
        .rounded_full()
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .child(button(
            "mode-repository",
            "tree-structure",
            "agents.repository",
            false,
        ))
        .child(button("mode-agents", "robot", "agents.agents", true))
}

/// Height of the drawer that leaves room for the main view.
pub fn drawer_height(space: f32, cx: &App) -> f32 {
    let height = Preferences::get(cx).drawer_height;
    height.min(space - 220.).max(180.)
}
