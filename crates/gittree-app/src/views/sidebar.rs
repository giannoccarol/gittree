//! Branches, stashes and tags of the repository.

use gittree_core::git::{Branch, BranchDeletion, BranchKind, RefKind, Repository};
use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, AnyElement, App, ClickEvent, Context, ElementId, Entity, FocusHandle,
    KeyDownEvent, Pixels, ScrollStrategy, SharedString, Size, Stateful, Window, div, px, size,
};
use gpui_component::animation::cubic_bezier;
use gpui_component::button::ButtonVariants;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::ContextMenuExt;
use gpui_component::scroll::ScrollableElement;
use gpui_component::{Sizable, VirtualListScrollHandle, h_flex, v_flex, v_virtual_list};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use super::agents::{self, AgentPanel, mode_switch, worktree_rows};
use super::menus;
use super::shell::shortcut;
use crate::assets::icon;
use crate::format::{date_time, error_text, file_name};
use crate::i18n::t;
use crate::preferences::Preferences;
use crate::session::{RemoteAction, Screen, Session, SessionEvent};
use crate::theme::{
    ActivePalette, FONT_BUTTON, FONT_CAPTION, Height, RADIUS_PANEL, RADIUS_SMALL, mono,
};
use crate::tr;
use crate::ui::{
    Disableable, MENU_REM, Question, Tone, Translated, WithRem, badge, caret, counter, danger_item,
    hint, icon_button, menu_item, menu_open, note_menu, search_field, small_icon_button,
    small_pill, title_block, toast, turning,
};
use crate::work::Work;

/// The space under each row.
const GAP: f32 = 2.;
/// The row of a branch, without that space.
const ROW: f32 = 34.;
/// The space around the list.
const INSET: f32 = 8.;
/// The most branches the matrix has room for.
const COMPARED: usize = 8;

enum Item {
    Group {
        kind: BranchKind,
        open: bool,
    },
    Folder {
        kind: BranchKind,
        path: String,
        count: usize,
        open: bool,
    },
    Branch {
        index: usize,
        label: SharedString,
        nested: bool,
    },
}

impl Item {
    fn height(&self, first: bool) -> f32 {
        let row = match self {
            Self::Group { .. } if first => 28.,
            Self::Group { .. } => 36.,
            Self::Folder { .. } => 30.,
            Self::Branch { .. } => ROW,
        };
        row + GAP
    }
}

/// The highlight on its way from a branch to the one just checked out.
struct Slide {
    from: f32,
    to: f32,
    time: Duration,
    round: usize,
}

/// A pull of the chosen branches, one after the other.
struct Pull {
    repository: Arc<Repository>,
    left: VecDeque<Step>,
    succeeded: usize,
    failed: usize,
}

struct Step {
    branch: Branch,
    /// Remote and branch to pull from.
    source: Option<(String, String)>,
}

pub struct Sidebar {
    session: Entity<Session>,
    filter: Entity<InputState>,
    stash_filter: Entity<InputState>,
    items: Vec<Item>,
    sizes: Rc<Vec<Size<Pixels>>>,
    /// Full reference names, in the order in which they were chosen.
    selected: Vec<String>,
    anchor: Option<String>,
    pulling: bool,
    /// How the pull of each chosen branch ended.
    pulled: HashMap<String, bool>,
    /// The branch in use and its distance from the top of the list.
    current: Option<(String, f32)>,
    slide: Option<Slide>,
    slides: usize,
    scroll: VirtualListScrollHandle,
    focus: FocusHandle,
    agents: Entity<AgentPanel>,
}

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe(&session, |this, _, cx| this.rebuild(cx))
            .detach();
        cx.subscribe_in(&session, window, |this, _, event, window, cx| {
            if matches!(event, SessionEvent::Opened) {
                this.selected.clear();
                this.pulled.clear();
                (this.anchor, this.current, this.slide) = (None, None, None);
                for filter in [&this.filter, &this.stash_filter] {
                    filter.update(cx, |filter, cx| filter.set_value("", window, cx));
                }
                this.rebuild(cx);
            }
        })
        .detach();
        let mut field = |hint: &'static str| {
            let filter = cx.new(|cx| InputState::new(window, cx).translated(hint, window, cx));
            cx.subscribe(&filter, |this: &mut Self, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.rebuild(cx);
                }
            })
            .detach();
            filter
        };
        let (filter, stash_filter) = (field("sidebar.filter"), field("sidebar.filterStashes"));
        Self {
            session,
            filter,
            stash_filter,
            items: Vec::new(),
            sizes: Rc::default(),
            selected: Vec::new(),
            anchor: None,
            pulling: false,
            pulled: HashMap::new(),
            current: None,
            slide: None,
            slides: 0,
            scroll: VirtualListScrollHandle::new(),
            focus: cx.focus_handle(),
            agents: cx.new(AgentPanel::new),
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let collapsed = &Preferences::get(cx).collapsed;
        let session = self.session.read(cx);
        let branches = &session.branches.branches;
        let existing: HashSet<&str> = branches
            .iter()
            .map(|branch| branch.full_name.as_str())
            .collect();
        self.selected
            .retain(|name| existing.contains(name.as_str()));
        self.items = tree(branches, &query, |key| collapsed.contains(key));
        let heights = self.items.iter().enumerate();
        let heights = heights.map(|(place, item)| item.height(place == 0));
        let sizes: Vec<_> = heights.map(|height| size(px(0.), px(height))).collect();
        let current = self.items.iter().position(
            |item| matches!(item, Item::Branch { index, .. } if branches[*index].current),
        );
        let current = current.and_then(|place| {
            let Item::Branch { index, .. } = &self.items[place] else {
                return None;
            };
            let top: Pixels = sizes[..place].iter().map(|size| size.height).sum();
            Some((branches[*index].full_name.clone(), f32::from(top)))
        });
        self.sizes = Rc::new(sizes);
        let was = std::mem::replace(&mut self.current, current);
        if let (Some((old, from)), Some((new, to))) = (was, &self.current)
            && old != *new
            && !cx.reduce_motion()
        {
            let to = *to;
            self.slide(from, to, cx);
        }
        cx.notify();
    }

    fn slide(&mut self, from: f32, to: f32, cx: &mut Context<Self>) {
        self.slides += 1;
        let round = self.slides;
        let time = (0.34 + (to - from).abs() * 0.000_45).clamp(0.4, 0.56);
        let time = Duration::from_secs_f32(time);
        self.slide = Some(Slide {
            from,
            to,
            time,
            round,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |this, cx| {
                if this.slides == round {
                    this.slide = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle(&mut self, key: String, cx: &mut Context<Self>) {
        Preferences::update(cx, |preferences| {
            if !preferences.collapsed.remove(&key) {
                preferences.collapsed.insert(key);
            }
        });
        self.rebuild(cx);
    }

    /// Branches on screen, from the top.
    fn visible(&self, cx: &App) -> Vec<String> {
        let branches = &self.session.read(cx).branches.branches;
        let name = |item: &Item| match item {
            Item::Branch { index, .. } => Some(branches[*index].full_name.clone()),
            _ => None,
        };
        self.items.iter().filter_map(name).collect()
    }

    fn click(
        &mut self,
        name: String,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.modifiers();
        self.focus.focus(window, cx);
        if modifiers.shift && self.anchor.is_some() {
            let visible = self.visible(cx);
            let place = |name: &str| visible.iter().position(|other| other == name);
            if let (Some(a), Some(b)) = (self.anchor.as_deref().and_then(place), place(&name)) {
                if !modifiers.secondary(cx) {
                    self.selected.clear();
                }
                for name in &visible[a.min(b)..=a.max(b)] {
                    if !self.selected.contains(name) {
                        self.selected.push(name.clone());
                    }
                }
            }
        } else if modifiers.secondary(cx) {
            if self.selected.contains(&name) {
                self.selected.retain(|other| *other != name);
            } else {
                self.selected.push(name.clone());
            }
            self.anchor = Some(name);
        } else if event.click_count() == 2 {
            self.checkout(&name, window, cx);
        } else {
            self.select(name);
        }
        cx.notify();
    }

    fn select(&mut self, name: String) {
        self.selected = vec![name.clone()];
        self.anchor = Some(name);
    }

    /// False when nothing was selected.
    pub fn clear_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let any = !self.selected.is_empty();
        self.selected.clear();
        self.anchor = None;
        cx.notify();
        any
    }

    fn checkout(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.session.update(cx, |session, cx| {
            let branch = session
                .branches
                .branches
                .iter()
                .find(|branch| branch.full_name == name);
            if let Some(branch) = branch.filter(|branch| !branch.current) {
                session.checkout(branch.kind, branch.name.clone(), window, cx);
            }
        });
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let step = match event.keystroke.key.as_str() {
            "enter" => {
                if let (1, Some(name)) = (self.selected.len(), self.anchor.clone()) {
                    self.checkout(&name, window, cx);
                }
                return;
            }
            "down" => 1,
            "up" => -1,
            _ => return cx.propagate(),
        };
        let visible = self.visible(cx);
        let place = self
            .anchor
            .as_ref()
            .and_then(|name| visible.iter().position(|it| it == name));
        let next = place.map_or(0, |place| place.saturating_add_signed(step));
        if let Some(name) = visible.get(next) {
            self.select(name.clone());
            let row = self.items.iter().position(|item| {
                matches!(item, Item::Branch { index, .. }
                    if self.session.read(cx).branches.branches[*index].full_name == *name)
            });
            if let Some(row) = row {
                self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    /// The chosen branches, the first one first.
    fn selection(&self, cx: &App) -> Vec<Branch> {
        let branches = &self.session.read(cx).branches.branches;
        let find = |name: &String| branches.iter().find(|branch| branch.full_name == *name);
        self.selected.iter().filter_map(find).cloned().collect()
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        range
            .filter_map(|index| self.items.get(index).map(|item| self.row(index, item, cx)))
            .collect()
    }

    fn row(&self, place: usize, item: &Item, cx: &Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let arrow = |open: bool| side_arrow(open);
        match item {
            Item::Group { kind, open } => {
                let (key, text) = match kind {
                    BranchKind::Local => ("branches:local", t("sidebar.local")),
                    BranchKind::Remote => ("branches:remote", t("sidebar.remote")),
                };
                let header = h_flex()
                    .id(place)
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(8.))
                    .rounded(RADIUS_SMALL)
                    .font_family(FONT_CAPTION)
                    .text_size(px(10.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(p.text_tertiary)
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.surface_secondary).text_color(p.text_secondary))
                    .child(arrow(*open))
                    .child(text.to_uppercase())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(key.to_owned(), cx)));
                v_flex()
                    .w_full()
                    .h(px(item.height(place == 0)))
                    .pb(px(GAP))
                    .justify_end()
                    .child(header)
                    .into_any_element()
            }
            Item::Folder {
                kind,
                path,
                count,
                open,
            } => {
                let key = folder_key(*kind, path);
                row(place)
                    .h(px(30.))
                    .px(px(8.))
                    .gap(px(8.))
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .hover(move |style| style.bg(p.surface_hover).text_color(p.text_primary))
                    .child(arrow(*open))
                    .child(icon("folder-simple").flex_none().size(px(11.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono(cx))
                            .child(format!("{path}/")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(9.))
                            .text_color(p.text_tertiary)
                            .child(count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(key.clone(), cx)))
                    .into_any_element()
            }
            Item::Branch {
                index,
                label,
                nested,
            } => {
                let branch = &self.session.read(cx).branches.branches[*index];
                self.branch_row(place, branch, label.clone(), *nested, cx)
            }
        }
    }

    fn branch_row(
        &self,
        place: usize,
        branch: &Branch,
        label: SharedString,
        nested: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = *cx.palette();
        let name = branch.full_name.clone();
        let selected = self.selected.contains(&name);
        let current = branch.current;
        // The highlight itself is still on its way.
        let marked = current && self.slide.is_none();
        let several = marked && selected && self.selected.len() > 1;
        let switching = self.session.read(cx).switching.as_ref();
        let switching =
            switching.is_some_and(|(kind, name)| *kind == branch.kind && *name == branch.name);
        let remote = branch.kind == BranchKind::Remote;
        let this = cx.weak_entity();
        let menu_branch = branch.clone();
        let row =
            div()
                .id(("branch", place))
                .w_full()
                .h(px(ROW + GAP))
                .child(
                    row(("branch-row", place))
                        .relative()
                        .h(px(ROW))
                        .px(px(8.))
                        .when(nested, |this| this.pl(px(32.)))
                        .gap(px(8.))
                        .text_color(if current || selected {
                            p.text_primary
                        } else {
                            p.text_secondary
                        })
                        // Always there: without it the row would not see the
                        // pointer leave while it is selected.
                        .hover(move |style| match selected || marked {
                            true => style,
                            false => style.bg(p.surface_hover).text_color(p.text_primary),
                        })
                        .when(marked, |this| this.bg(p.primary_soft))
                        .when(selected && !current, |this| this.bg(p.surface_active))
                        .when(several, |this| {
                            this.bg(p.surface_active.blend(p.primary.opacity(0.08)))
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .bottom_0()
                                        .w(px(2.))
                                        .rounded_l(RADIUS_SMALL)
                                        .bg(p.primary),
                                )
                        })
                        .when(switching, |this| this.opacity(0.7))
                        .child(h_flex().flex_none().w(px(20.)).justify_center().child(
                            if switching {
                                turning(p.primary).into_any_element()
                            } else {
                                icon(if remote { "cloud" } else { "git-branch" })
                                    .size(px(14.))
                                    .text_color(if current || selected {
                                        p.text_link
                                    } else {
                                        p.text_tertiary
                                    })
                                    .into_any_element()
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(mono(cx))
                                .text_size(px(11.5))
                                .when(current, |this| this.font_weight(gpui::FontWeight::SEMIBOLD))
                                .child(label),
                        )
                        .children(sync_summary(place, branch, cx))
                        .when(remote, |this| {
                            this.child(badge(t("sidebar.remote"), Tone::Info, cx))
                        })
                        .when(marked, |this| {
                            this.child(div().flex_none().size(px(7.)).rounded_full().bg(p.primary))
                        })
                        .when(!menu_open(cx), |this| {
                            this.tooltip(hint(shown_name(branch)))
                        })
                        .on_click(cx.listener({
                            let name = name.clone();
                            move |this, event, window, cx| {
                                this.click(name.clone(), event, window, cx)
                            }
                        }))
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(move |this, _, _, cx| {
                                if !this.selected.contains(&name) {
                                    this.select(name.clone());
                                    cx.notify();
                                }
                            }),
                        ),
                )
                .context_menu(move |menu, window, cx| {
                    note_menu(window, cx);
                    let selection = this
                        .read_with(cx, |this, cx| this.selection(cx))
                        .unwrap_or_default();
                    if selection.len() > 1 {
                        let (delete, compare) = (this.clone(), selection.clone());
                        let pending = Session::global(cx).read(cx).pending_operation();
                        return menu
                            .item(danger_item(
                                "trash",
                                tr!(
                                    "branchMenu.deleteMultiple",
                                    count = deletable(&selection).count()
                                ),
                                undeletable(&selection).or(pending),
                                cx,
                                move |window, cx| {
                                    let _ = delete
                                        .update(cx, |this, cx| this.delete_selected(window, cx));
                                },
                            ))
                            .item(menu_item(
                                "arrows-left-right",
                                tr!("branchMenu.compareMultiple", count = compare.len()),
                                None,
                                move |_, cx| compare_branches(&compare, cx),
                            ));
                    }
                    menus::branch_menu(menu, &menu_branch, window, cx)
                });
        // Its submenus are drawn by the library alone.
        WithRem::new(MENU_REM, row).into_any_element()
    }

    /// The highlight between two branches, under the names.
    fn ghost(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let slide = self.slide.as_ref()?;
        let (from, to) = (slide.from, slide.to);
        let above = INSET + f32::from(self.scroll.offset().y);
        let ghost = div()
            .absolute()
            .left(px(INSET))
            .right(px(INSET))
            .rounded(RADIUS_SMALL)
            .bg(cx.palette().primary_soft);
        Some(ghost.with_animation(
            ("slide", slide.round),
            Animation::new(slide.time),
            move |ghost, passed| {
                let (top, height) = stretch(from, to, passed);
                ghost.top(px(above + top)).h(px(height))
            },
        ))
    }

    fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.selection(cx);
        let names: Vec<String> = deletable(&selection).map(|it| it.name.clone()).collect();
        if names.is_empty() {
            return;
        }
        let this = cx.weak_entity();
        Question {
            title: t("sidebar.batchDelete"),
            message: tr!("sidebar.batchDeleteConfirm", count = names.len()),
            action: t("branchMenu.deleteAction"),
            danger: false,
        }
        .ask(window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.delete(names, None, window, cx));
        });
    }

    /// Deletes the merged branches, then asks about the others. The second
    /// time it is told how many are already gone.
    fn delete(
        &mut self,
        names: Vec<String>,
        gone: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        self.session.update(cx, |session, cx| {
            let job =
                move |repository: &Repository| repository.delete_branches(&names, gone.is_some());
            session.git(
                window,
                cx,
                job,
                move |session, results: Vec<BranchDeletion>, window, cx| {
                    let refused: Vec<_> = results.iter().filter(|it| it.result.is_err()).collect();
                    let deleted = gone.unwrap_or(0) + results.len() - refused.len();
                    let _ = this.update(cx, |this, cx| this.clear_selection(cx));
                    session.refresh(None, window, cx);
                    let reason = refused.first().and_then(|it| it.result.as_ref().err());
                    if let (Some(_), Some(error)) = (gone, reason) {
                        let text = tr!(
                            "sidebar.batchDeleteResult",
                            success = deleted,
                            failed = refused.len()
                        );
                        let text = format!("{text}: {}", error_text(error));
                        return toast(Tone::Error, text, window, cx);
                    }
                    if deleted > 0 {
                        let text = tr!("sidebar.batchDeleteAllSuccess", count = deleted);
                        toast(Tone::Success, text, window, cx);
                    }
                    if refused.is_empty() {
                        return;
                    }
                    let names: Vec<_> = refused.iter().map(|it| it.branch.clone()).collect();
                    Question {
                        title: t("branchMenu.forceDeleteTitle"),
                        message: tr!("sidebar.batchForceDeleteConfirm", count = names.len()),
                        action: t("branchMenu.forceDeleteAction"),
                        danger: true,
                    }
                    .ask(window, cx, move |window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.delete(names, Some(deleted), window, cx);
                        });
                    });
                },
            );
        });
    }

    fn pull_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let free = session.running.is_none();
        let Some(repository) = session.repository.clone().filter(|_| free) else {
            return;
        };
        let remotes: Vec<_> = session.branches.remotes.iter().map(|it| &it.name).collect();
        let chosen = self.selection(cx).into_iter();
        let chosen = chosen.filter(|branch| branch.kind == BranchKind::Local);
        let step = |branch: Branch| Step {
            source: upstream(branch.upstream.as_deref().unwrap_or_default(), &remotes),
            branch,
        };
        let mut left: Vec<Step> = chosen.map(step).collect();
        if left.is_empty() {
            return toast(Tone::Warning, t("branchMenu.localOnly"), window, cx);
        }
        left.sort_by_key(|step| step.source.is_none());
        let text = tr!("feedback.pullingMultiple", count = left.len());
        toast(Tone::Info, text, window, cx);
        self.pulling = true;
        self.pulled.clear();
        self.session.update(cx, |session, cx| {
            session.running = Some((repository.path().to_path_buf(), RemoteAction::Pull));
            cx.notify();
        });
        let pull = Pull {
            repository,
            left: left.into(),
            succeeded: 0,
            failed: 0,
        };
        self.pull_next(pull, window, cx);
    }

    fn pull_next(&mut self, mut pull: Pull, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(Step { branch, source }) = pull.left.pop_front() else {
            return self.pull_ended(&pull, window, cx);
        };
        let Some((remote, name)) = source else {
            let text = format!("{}: {}", branch.name, t("branchMenu.noUpstream"));
            toast(Tone::Error, text, window, cx);
            self.pulled.insert(branch.full_name, false);
            pull.failed += 1;
            return self.pull_next(pull, window, cx);
        };
        let (repository, local) = (pull.repository.clone(), branch.name.clone());
        let job = move || {
            if branch.current {
                repository.pull(&remote, Some(&name))
            } else {
                repository
                    .fast_forward_branch(&remote, &name, &branch.name)
                    .map(drop)
            }
        };
        cx.work(window, job, move |this, pulled, window, cx| {
            this.pulled.insert(branch.full_name, pulled.is_ok());
            match pulled {
                Ok(()) => pull.succeeded += 1,
                Err(error) => {
                    pull.failed += 1;
                    log::warn!("{error}");
                    let text = tr!(
                        "feedback.pullFailed",
                        branch = local,
                        error = error_text(&error)
                    );
                    toast(Tone::Error, text, window, cx);
                }
            }
            this.pull_next(pull, window, cx);
        });
    }

    fn pull_ended(&mut self, pull: &Pull, window: &mut Window, cx: &mut Context<Self>) {
        let (success, failure) = (pull.succeeded, pull.failed);
        if failure == 0 {
            let text = tr!("feedback.pullAllComplete", count = success);
            toast(Tone::Success, text, window, cx);
        } else if success > 0 {
            let text = tr!(
                "feedback.pullPartialComplete",
                success = success,
                failure = failure
            );
            toast(Tone::Warning, text, window, cx);
        }
        self.pulling = false;
        let path = pull.repository.path().to_path_buf();
        self.session.update(cx, |session, cx| {
            session.running = None;
            cx.notify();
            if session.path() == Some(path.as_path()) {
                session.refresh(None, window, cx);
            } else {
                session.refresh_sync(window, cx);
            }
        });
        // Long enough to see how it went.
        cx.spawn(async move |this, cx| {
            let wait = Duration::from_millis(500);
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                if this.session.read(cx).path() == Some(path.as_path()) && !this.pulling {
                    this.clear_selection(cx);
                }
                this.pulled.clear();
            });
        })
        .detach();
    }

    /// What can be done with several branches, over the end of the list.
    fn batch_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let selection = self.selection(cx);
        if selection.len() < 2 {
            return None;
        }
        let p = *cx.palette();
        let more = selection.len().saturating_sub(5);
        let chips = selection.iter().take(5).enumerate();
        let chips: Vec<_> = chips
            .map(|(place, branch)| self.chip(place, branch, cx))
            .collect();
        let session = self.session.read(cx);
        let (pulling, running) = (self.pulling, session.running.is_some());
        let kept = undeletable(&selection).is_some() || session.pending_operation().is_some();
        let button = |id: &'static str, name: &'static str, label: &str| {
            small_pill(id, t(label))
                .icon(icon(name))
                .w_full()
                .h(px(30.))
                .border_1()
        };
        let sign = if pulling {
            turning(p.primary).into_any_element()
        } else {
            let sign = icon("git-branch").size(px(14.)).text_color(p.primary);
            sign.into_any_element()
        };
        let bar = v_flex()
            .id("batch")
            .occlude()
            .absolute()
            .left(px(12.))
            .right(px(12.))
            .bottom(px(8.))
            .gap(px(4.))
            .p(px(8.))
            .rounded(RADIUS_PANEL)
            .border_1()
            .border_color(p.border_default)
            .bg(p.surface_primary)
            .shadow(p.shadow(Height::Middle))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(sign)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(tr!("sidebar.batchSelected", count = selection.len())),
                    )
                    .child(icon_button("batch-close", "x", t("common.close")).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.clear_selection(cx);
                        }),
                    )),
            )
            .child(
                h_flex()
                    .id("batch-names")
                    .max_h(px(78.))
                    .overflow_y_scroll()
                    .flex_wrap()
                    .gap(px(4.))
                    .py(px(4.))
                    .children(chips)
                    .when(more > 0, |this| {
                        this.child(
                            div()
                                .id("batch-more")
                                .px(px(8.))
                                .rounded_full()
                                .border_1()
                                .border_dashed()
                                .border_color(p.border_subtle)
                                .bg(p.surface_secondary)
                                .font_family(mono(cx))
                                .text_size(px(11.))
                                .line_height(px(22.))
                                .text_color(p.text_tertiary)
                                .tooltip(hint(tr!("sidebar.batchMore", count = more)))
                                .child(format!("+{more}")),
                        )
                    }),
            )
            .child(
                button("batch-pull", "download-simple", "sidebar.pullAll")
                    .primary()
                    .disabled(running)
                    .on_click(cx.listener(|this, _, window, cx| this.pull_selected(window, cx))),
            )
            .child(
                button("batch-compare", "arrows-left-right", "sidebar.batchCompare")
                    .disabled(pulling)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let selection = this.selection(cx);
                        compare_branches(&selection, cx);
                    })),
            )
            .child(
                button("batch-delete", "trash", "sidebar.batchDelete")
                    .disabled(pulling || kept)
                    .when(!pulling && !kept, |this| this.text_color(p.error_text))
                    .on_click(cx.listener(|this, _, window, cx| this.delete_selected(window, cx))),
            );
        Some(bar)
    }

    fn chip(&self, place: usize, branch: &Branch, cx: &Context<Self>) -> Stateful<gpui::Div> {
        let p = *cx.palette();
        let name = branch.full_name.clone();
        let (border, color, sign) = match self.pulled.get(&name) {
            None => (p.border_subtle, p.text_secondary, None),
            Some(true) => (
                p.success_soft,
                p.success_text,
                Some(icon("check").text_color(p.success)),
            ),
            Some(false) => (
                p.error_soft,
                p.error_text,
                Some(icon("x-circle").text_color(p.error)),
            ),
        };
        h_flex()
            .id(("chip", place))
            .max_w_full()
            .gap(px(4.))
            .py(px(2.))
            .pl(px(8.))
            // The letters are a little wider than in 1.x, where two names of a
            // usual length are next to each other.
            .pr(px(5.))
            .rounded_full()
            .border_1()
            .border_color(border)
            .bg(p.surface_secondary)
            .font_family(mono(cx))
            .text_size(px(11.))
            .text_color(color)
            .tooltip(hint(shown_name(branch)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(file_name(&branch.name).to_owned()),
            )
            .child(
                small_icon_button(
                    ("chip-remove", place),
                    "x",
                    tr!("sidebar.batchRemove", branch = branch.name),
                )
                .with_size(px(11.4))
                .size(px(18.))
                .border_0()
                .bg(p.surface_primary)
                .text_color(p.text_tertiary)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected.retain(|other| *other != name);
                    cx.notify();
                })),
            )
            .children(sign.map(|sign| sign.size(px(11.))))
    }

    /// One of the parts under the branches.
    fn section(
        &self,
        key: &'static str,
        title: SharedString,
        count: Option<usize>,
        body: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let p = *cx.palette();
        let open = !Preferences::get(cx).collapsed.contains(key);
        v_flex()
            .flex_none()
            .border_t_1()
            .border_color(p.border_subtle)
            .child(
                h_flex()
                    .id(key)
                    .h(px(34.))
                    .px(px(12.))
                    .gap(px(8.))
                    .font_family(FONT_BUTTON)
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.surface_hover).text_color(p.text_primary))
                    .child(side_arrow(open))
                    .child(title)
                    .children(count.map(|count| counter(count, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(key.to_owned(), cx))),
            )
            .when(open, |this| this.children(body))
    }

    fn stash_rows(&self, cx: &App) -> Vec<AnyElement> {
        let p = *cx.palette();
        let query = self.stash_filter.read(cx).value().trim().to_lowercase();
        let row = |(place, stash): (usize, &gittree_core::git::StashEntry)| {
            let index = stash.index;
            let action = |name: &'static str, label: &str, action: StashAction| {
                let danger = action == StashAction::Drop;
                h_flex()
                    .id((name, place))
                    .role(gpui::Role::Button)
                    .aria_label(t(label))
                    .size(px(24.))
                    .justify_center()
                    .rounded(RADIUS_SMALL)
                    .bg(p.surface_primary)
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(move |style| match danger {
                        true => style.bg(p.error_soft).text_color(p.error_text),
                        false => style.bg(p.surface_active).text_color(p.text_primary),
                    })
                    .tooltip(hint(t(label)))
                    .child(icon(name).size(px(14.)))
                    .on_click(move |_, window, cx| stash_action(action, index, window, cx))
            };
            row(("stash", place))
                .group("stash")
                .relative()
                .flex_none()
                .cursor_default()
                .bg(p.surface_primary)
                .hover(move |style| style.bg(p.surface_hover).text_color(p.text_primary))
                .h(px(34.))
                .px(px(8.))
                .gap(px(8.))
                .text_color(p.text_secondary)
                .child(
                    h_flex()
                        .flex_none()
                        .w(px(20.))
                        .justify_center()
                        .child(icon("archive").size(px(14.)).text_color(p.text_tertiary)),
                )
                .child(
                    div()
                        .id(("stash-name", place))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(px(11.5))
                        .tooltip(hint(format!(
                            "{} · {}",
                            stash.message,
                            date_time(stash.date)
                        )))
                        .child(stash.message.clone()),
                )
                .child(
                    h_flex()
                        .absolute()
                        .right(px(4.))
                        .gap(px(2.))
                        .bg(p.surface_hover)
                        .invisible()
                        .group_hover("stash", |style| style.visible())
                        .child(action("play", "sidebar.stashPop", StashAction::Pop))
                        .child(action("copy", "sidebar.stashApply", StashAction::Apply))
                        .child(action("trash", "sidebar.stashDrop", StashAction::Drop)),
                )
                .into_any_element()
        };
        let stashes = self.session.read(cx).stashes.iter();
        stashes
            .filter(|stash| stash.message.to_lowercase().contains(&query))
            .enumerate()
            .map(row)
            .collect()
    }

    fn tag_rows(&self, cx: &App) -> Vec<AnyElement> {
        let p = *cx.palette();
        let row = |(place, tag): (usize, &gittree_core::git::Tag)| {
            let commit = tag.commit.clone();
            row(("tag", place))
                .flex_none()
                .h(px(34.))
                .px(px(8.))
                .gap(px(8.))
                .bg(p.surface_primary)
                .text_color(p.text_secondary)
                .hover(move |style| style.bg(p.surface_hover).text_color(p.text_primary))
                .child(
                    h_flex()
                        .flex_none()
                        .w(px(20.))
                        .justify_center()
                        .child(icon("tag").size(px(14.)).text_color(p.text_tertiary)),
                )
                .child(div().flex_1().min_w_0().truncate().child(tag.name.clone()))
                .tooltip(hint(format!("{} · {}", tag.name, date_time(tag.date))))
                .on_click(move |_, window, cx| menus::show_commit(commit.clone(), window, cx))
                .into_any_element()
        };
        self.session
            .read(cx)
            .tags
            .iter()
            .take(200)
            .enumerate()
            .map(row)
            .collect()
    }
}

/// The colors under the pointer are up to each kind of row.
fn row(id: impl Into<ElementId>) -> Stateful<gpui::Div> {
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .rounded(RADIUS_SMALL)
        .cursor_pointer()
}

/// The arrow of a group of rows. The closed one was turned in 1.x, around a
/// point that was not its center.
fn side_arrow(open: bool) -> gpui::Div {
    h_flex()
        .flex_none()
        .w(px(14.))
        .when(!open, |this| this.pt(px(1.)).pl(px(1.)))
        .child(caret(open))
}

/// The rows of a section, which scroll when there are many. The worktrees are
/// the only ones with a space around them.
fn section_rows(key: &'static str, rows: Vec<AnyElement>) -> Option<AnyElement> {
    if rows.is_empty() {
        return None;
    }
    let rows = v_flex()
        .id((key, 1_usize))
        .when(key == "worktrees", |this| {
            this.px(px(8.)).pt(px(4.)).pb(px(8.))
        })
        .gap(px(GAP))
        .max_h(px(170.))
        .children(rows)
        .overflow_y_scrollbar();
    Some(div().max_h(px(170.)).child(rows).into_any_element())
}

fn small_loading(cx: &App) -> gpui::Div {
    let p = cx.palette();
    h_flex()
        .flex_none()
        .gap(px(8.))
        .text_size(px(11.))
        .text_color(p.text_tertiary)
        .child(turning(p.primary))
        .child(t("common.loading"))
}

fn section_loading(cx: &App) -> AnyElement {
    let loading = small_loading(cx).justify_center();
    loading.min_h(px(56.)).p(px(12.)).into_any_element()
}

/// A text in the place of what is missing.
fn nothing(text: SharedString, cx: &App) -> gpui::Div {
    div()
        .w_full()
        .px(px(12.))
        .py(px(20.))
        .text_center()
        .text_size(px(11.))
        .text_color(cx.palette().text_tertiary)
        .child(text)
}

/// As Git writes it: a branch of a remote is not one to work on.
fn shown_name(branch: &Branch) -> String {
    match branch.kind {
        BranchKind::Local => branch.name.clone(),
        BranchKind::Remote => format!("remotes/{}", branch.name),
    }
}

/// Commits to push and to pull, each with its own description.
fn sync_summary(place: usize, branch: &Branch, cx: &App) -> Option<impl IntoElement + use<>> {
    let (ahead, behind) = (branch.ahead, branch.behind);
    if branch.kind == BranchKind::Remote || ahead + behind == 0 {
        return None;
    }
    let p = *cx.palette();
    let upstream = branch.upstream.clone().unwrap_or_default();
    let part = |name: &'static str, count: u32, key: &str| {
        h_flex()
            .id((name, place))
            .h_full()
            .min_w(px(23.))
            .justify_center()
            .gap(px(2.))
            .px(px(4.))
            .tooltip(hint(tr!(key, count = count, upstream = upstream)))
            .child(icon(name).size(px(10.)))
            .child(count.to_string())
    };
    let line = div().w(px(1.)).h_full().bg(p.border_subtle);
    let summary = h_flex()
        .flex_none()
        .h(px(20.))
        .rounded_full()
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .text_color(p.signal)
        .font_family(mono(cx))
        .text_size(px(9.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .when(ahead > 0, |this| {
            this.child(part("arrow-up", ahead, "sidebar.aheadOfUpstream"))
        })
        .when(ahead > 0 && behind > 0, |this| this.child(line))
        .when(behind > 0, |this| {
            this.child(part("arrow-down", behind, "sidebar.behindUpstream"))
        });
    Some(summary)
}

/// Top and height of the highlight after a part of its time: first it reaches
/// the new branch, then it leaves the old one.
fn stretch(from: f32, to: f32, passed: f32) -> (f32, f32) {
    const REACHED: f32 = 0.4;
    let mix = |a: f32, b: f32, part: f32| a + (b - a) * part;
    let (top, height) = (from.min(to), (to - from).abs() + ROW);
    if passed < REACHED {
        let part = cubic_bezier(0.2, 0., 0., 1.)(passed / REACHED);
        (mix(from, top, part), mix(ROW, height, part))
    } else {
        let part = cubic_bezier(0.16, 1., 0.3, 1.)((passed - REACHED) / (1. - REACHED));
        (mix(top, to, part), mix(height, ROW, part))
    }
}

/// Remote and branch of an upstream. A remote can have a slash in its name.
fn upstream(upstream: &str, remotes: &[&String]) -> Option<(String, String)> {
    let parts = |remote: &str| {
        let branch = upstream.strip_prefix(remote)?.strip_prefix('/')?;
        Some((remote.to_owned(), branch.to_owned()))
    };
    let known = remotes.iter().filter_map(|remote| parts(remote));
    let known = known.max_by_key(|(remote, _)| remote.len());
    let (remote, branch) = known.or_else(|| parts(upstream.split_once('/')?.0))?;
    (!remote.is_empty() && !branch.is_empty()).then_some((remote, branch))
}

/// The chosen branches that can go: the local ones that are not in use.
fn deletable(selection: &[Branch]) -> impl Iterator<Item = &Branch> {
    let local = selection.iter().filter(|it| it.kind == BranchKind::Local);
    local.filter(|branch| !branch.current)
}

/// Why none of the chosen branches can be deleted.
fn undeletable(selection: &[Branch]) -> Option<SharedString> {
    if deletable(selection).next().is_some() {
        return None;
    }
    let current = selection.iter().any(|branch| branch.current);
    Some(t(if current {
        "branchMenu.alreadyCurrent"
    } else {
        "branchMenu.localOnly"
    }))
}

/// Two branches next to each other, or more in a table.
fn compare_branches(selection: &[Branch], cx: &mut App) {
    let mut names = selection.iter().map(|branch| branch.name.clone());
    let screen = match selection.len() {
        0 | 1 => return,
        2 => Screen::CompareBranches {
            source: names.next().unwrap_or_default(),
            target: names.next().unwrap_or_default(),
        },
        _ => Screen::CompareMatrix(names.take(COMPARED).collect()),
    };
    menus::show_screen(screen, cx);
}

#[derive(Clone, Copy, PartialEq)]
enum StashAction {
    Pop,
    Apply,
    Drop,
}

fn stash_action(action: StashAction, index: usize, window: &mut Window, cx: &mut App) {
    let run = move |window: &mut Window, cx: &mut App| {
        Session::global(cx).update(cx, |session, cx| {
            // After the others the stash is gone from the list.
            let done = match action {
                StashAction::Apply => t("feedback.stashApplied"),
                StashAction::Pop | StashAction::Drop => SharedString::default(),
            };
            session.git_done(done, window, cx, move |repository| match action {
                StashAction::Pop => repository.stash_pop(index),
                StashAction::Apply => repository.stash_apply(index),
                StashAction::Drop => repository.stash_drop(index),
            });
        });
    };
    if action != StashAction::Drop {
        return run(window, cx);
    }
    Question {
        title: t("sidebar.stashDropTitle"),
        message: t("sidebar.stashDropConfirm"),
        action: t("sidebar.stashDrop"),
        danger: false,
    }
    .ask(window, cx, run);
}

fn folder_key(kind: BranchKind, path: &str) -> String {
    let kind = if kind == BranchKind::Local {
        "local"
    } else {
        "remote"
    };
    format!("folder:{kind}:{path}")
}

/// Groups branches by the part of their name before the last slash.
fn tree(branches: &[Branch], query: &str, collapsed: impl Fn(&str) -> bool) -> Vec<Item> {
    let mut items = Vec::new();
    for kind in [BranchKind::Local, BranchKind::Remote] {
        let matching: Vec<usize> = (0..branches.len())
            .filter(|&index| branches[index].kind == kind)
            .filter(|&index| branches[index].name.to_lowercase().contains(query))
            .collect();
        if matching.is_empty() {
            continue;
        }
        let key = if kind == BranchKind::Local {
            "branches:local"
        } else {
            "branches:remote"
        };
        let open = !collapsed(key);
        items.push(Item::Group { kind, open });
        if !open {
            continue;
        }
        let mut folders: BTreeMap<&str, Vec<(usize, &str)>> = BTreeMap::new();
        for index in matching {
            match branches[index].name.rsplit_once('/') {
                Some((folder, name)) => folders.entry(folder).or_default().push((index, name)),
                None => items.push(Item::Branch {
                    index,
                    label: branches[index].name.clone().into(),
                    nested: false,
                }),
            }
        }
        for (path, children) in folders {
            let open = !collapsed(&folder_key(kind, path));
            items.push(Item::Folder {
                kind,
                path: path.to_owned(),
                count: children.len(),
                open,
            });
            if open {
                items.extend(children.into_iter().map(|(index, name)| Item::Branch {
                    index,
                    label: name.to_owned().into(),
                    nested: true,
                }));
            }
        }
    }
    items
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let session = self.session.read(cx);
        let open = session.repository.is_some();
        let (loading, worktree_count) = (open && !session.loaded, session.worktrees.len());
        let no_worktrees = session.worktrees_read && worktree_count == 0;
        let agents = agents::enabled(cx);
        let showing_agents = agents && session.show_agents;
        let filtering = !self.filter.read(cx).value().is_empty();
        let list = if !self.items.is_empty() {
            let list = v_virtual_list(cx.entity(), "branches", self.sizes.clone(), Self::rows);
            list.track_scroll(&self.scroll)
                .p(px(INSET))
                .size_full()
                .into_any_element()
        } else if loading {
            div()
                .p(px(INSET))
                .child(section_loading(cx))
                .into_any_element()
        } else {
            let text = if filtering {
                "sidebar.noMatch"
            } else {
                "sidebar.noBranches"
            };
            div()
                .p(px(INSET))
                .child(nothing(t(text), cx))
                .into_any_element()
        };
        let rows = |key, rows| match loading {
            true => Some(section_loading(cx)),
            false => section_rows(key, rows),
        };
        let stashes = v_flex()
            .child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(search_field(
                        &self.stash_filter,
                        "magnifying-glass",
                        window,
                        cx,
                    )),
            )
            .children(rows("stashes", self.stash_rows(cx)))
            .into_any_element();
        let tags = rows("tags", self.tag_rows(cx));
        let worktrees = if no_worktrees {
            let text = nothing(t("agents.noWorktrees"), cx).text_size(px(12.));
            Some(text.into_any_element())
        } else {
            section_rows("worktrees", worktree_rows(&self.session, cx))
        };
        let sections = v_flex()
            .flex_none()
            .bg(p.surface_secondary)
            .child(self.section(
                "worktrees",
                t("agents.worktrees"),
                Some(worktree_count),
                worktrees,
                cx,
            ))
            .child(self.section("stashes", t("sidebar.stashes"), None, Some(stashes), cx))
            .child(self.section("tags", t("sidebar.tags"), None, tags, cx));
        let title = if showing_agents {
            "agents.agents"
        } else {
            "sidebar.branches"
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(72.))
                    .px(px(16.))
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(
                        title_block(t("sidebar.workspace").to_uppercase(), t(title), cx).flex_1(),
                    )
                    .when(loading, |this| this.child(small_loading(cx)))
                    .when(!showing_agents, |this| {
                        let label = t("sidebar.newBranch");
                        let keys = format!("{label} ({})", shortcut("shift-b"));
                        this.child(
                            icon_button("new-branch", "plus", label)
                                .tooltip(keys)
                                .on_click(|_, window, cx| menus::new_branch(window, cx)),
                        )
                    })
                    .child(
                        icon_button("collapse", "caret-left", t("sidebar.collapse")).on_click(
                            |_, _, cx| {
                                Preferences::update(cx, |it| it.sidebar_open = false);
                                cx.refresh_windows();
                            },
                        ),
                    ),
            )
            .when(agents, |this| this.child(mode_switch(&self.session, cx)))
            .when(showing_agents, |this| {
                this.child(div().flex_1().min_h_0().child(self.agents.clone()))
            })
            .when(!showing_agents, |this| {
                this.child(
                    div()
                        .flex_none()
                        .px(px(12.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .child(search_field(&self.filter, "magnifying-glass", window, cx)),
                )
                .child(
                    // The other way round, so that the shadow of the bar falls
                    // on the sections too.
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .flex_col_reverse()
                        .child(sections)
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .child(
                                    div()
                                        .relative()
                                        .size_full()
                                        .overflow_hidden()
                                        .children(self.ghost(cx))
                                        .child(
                                            div()
                                                .id("branch-area")
                                                .track_focus(&self.focus)
                                                .on_key_down(cx.listener(Self::key))
                                                .size_full()
                                                .child(list)
                                                .vertical_scrollbar(&self.scroll),
                                        ),
                                )
                                .children(self.batch_bar(cx)),
                        ),
                )
            })
    }
}

/// Colors of the reference labels.
pub fn ref_badge(name: &str, kind: RefKind, cx: &App) -> gpui::Div {
    let p = cx.palette();
    let (background, color) = match kind {
        RefKind::Head => (p.success_soft, p.success_text),
        RefKind::Branch => (p.primary_soft, p.text_link),
        RefKind::Remote => (p.info_soft, p.info),
        RefKind::Tag => (p.warning_soft, p.warning_text),
    };
    badge(name.to_owned(), Tone::Neutral, cx)
        .bg(background)
        .text_color(color)
        .text_size(px(10.))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(name: &str, kind: BranchKind) -> Branch {
        Branch {
            full_name: name.to_owned(),
            name: name.to_owned(),
            kind,
            commit: String::new(),
            current: false,
            upstream: None,
            remote: None,
            ahead: 0,
            behind: 0,
            upstream_gone: false,
        }
    }

    #[test]
    fn branches_without_a_folder_come_first() {
        let branches = [
            branch("feature/a", BranchKind::Local),
            branch("main", BranchKind::Local),
            branch("feature/deep/b", BranchKind::Local),
            branch("origin/main", BranchKind::Remote),
        ];
        let show = |items: &[Item]| {
            let text = |item: &Item| match item {
                Item::Group { .. } => "#".to_owned(),
                Item::Folder { path, count, .. } => format!("{path}({count})"),
                Item::Branch { label, .. } => label.to_string(),
            };
            items.iter().map(text).collect::<Vec<_>>().join(" ")
        };
        let all = tree(&branches, "", |_| false);
        assert_eq!(
            show(&all),
            "# main feature(1) a feature/deep(1) b # origin(1) main"
        );
        let closed = tree(&branches, "", |key| key != "branches:remote");
        assert_eq!(show(&closed), "# # origin(1)");
        // What the user closed stays closed during a search too.
        assert_eq!(show(&tree(&branches, "deep", |_| true)), "#");
        assert_eq!(
            show(&tree(&branches, "deep", |_| false)),
            "# feature/deep(1) b"
        );
    }

    #[test]
    fn upstreams_of_remotes_with_a_slash() {
        let remotes = ["origin", "team", "team/fork"].map(str::to_owned);
        let remotes: Vec<_> = remotes.iter().collect();
        let parts = |name| {
            let parts = upstream(name, &remotes);
            parts.map(|(remote, branch)| format!("{remote} {branch}"))
        };
        assert_eq!(parts("origin/feature/a").unwrap(), "origin feature/a");
        assert_eq!(parts("team/fork/main").unwrap(), "team/fork main");
        assert_eq!(parts("team/main").unwrap(), "team main");
        assert_eq!(parts("gone/main").unwrap(), "gone main");
        assert_eq!(parts("main"), None);
        assert_eq!(parts(""), None);
    }

    #[test]
    fn only_other_local_branches_can_go() {
        let current = Branch {
            current: true,
            ..branch("main", BranchKind::Local)
        };
        let remote = branch("origin/main", BranchKind::Remote);
        let other = branch("old", BranchKind::Local);
        assert!(undeletable(&[current.clone(), remote.clone()]).is_some());
        let chosen = [current, remote, other];
        assert_eq!(undeletable(&chosen), None);
        assert_eq!(deletable(&chosen).count(), 1);
    }

    #[test]
    fn the_highlight_covers_both_branches_on_its_way() {
        assert_eq!(stretch(72., 180., 0.), (72., ROW));
        assert_eq!(stretch(72., 180., 0.4), (72., 108. + ROW));
        assert_eq!(stretch(72., 180., 1.), (180., ROW));
        assert_eq!(stretch(180., 72., 0.4), (72., 108. + ROW));
    }
}
