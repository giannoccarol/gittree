//! Branches, stashes and tags of the repository.

use gittree_core::Result;
use gittree_core::git::{Branch, BranchDeletion, BranchKind, RefKind};
use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Context, Entity, FocusHandle, KeyDownEvent, SharedString,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use gpui_component::button::ButtonVariants;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt, DropdownMenu};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};
use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use super::agents::{self, AgentPanel, mode_switch, worktree_rows};
use super::menus;
use crate::assets::icon;
use crate::format::{date_time, split_remote};
use crate::i18n::t;
use crate::preferences::Preferences;
use crate::session::{Session, SessionEvent};
use crate::theme::{ActivePalette, mono};
use crate::tr;
use crate::ui::{
    MENU_REM, Question, Tone, Translated, WithRem, badge, caret, counter, danger_item, empty_state,
    eyebrow, icon_button, list_row, menu_item, menu_open, note_menu, search_field,
    small_icon_button, small_pill, title_block, toast, turning,
};

/// With the gap under it.
const ROW: f32 = 36.;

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

pub struct Sidebar {
    session: Entity<Session>,
    filter: Entity<InputState>,
    items: Vec<Item>,
    /// Full reference names.
    selected: HashSet<String>,
    anchor: Option<String>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    agents: Entity<AgentPanel>,
}

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe(&session, |this, _, cx| this.rebuild(cx))
            .detach();
        cx.subscribe(&session, |this, _, event, cx| {
            if matches!(event, SessionEvent::Opened) {
                this.selected.clear();
                this.anchor = None;
                this.rebuild(cx);
            }
        })
        .detach();
        let filter =
            cx.new(|cx| InputState::new(window, cx).translated("sidebar.filter", window, cx));
        cx.subscribe(&filter, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.rebuild(cx);
            }
        })
        .detach();
        Self {
            session,
            filter,
            items: Vec::new(),
            selected: HashSet::new(),
            anchor: None,
            scroll: UniformListScrollHandle::new(),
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
        cx.notify();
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
                self.selected
                    .extend(visible[a.min(b)..=a.max(b)].iter().cloned());
            }
        } else if modifiers.secondary(cx) {
            if !self.selected.remove(&name) {
                self.selected.insert(name.clone());
            }
            self.anchor = Some(name);
        } else if event.click_count() == 2 {
            self.checkout(&name, window, cx);
        } else {
            self.selected = HashSet::from([name.clone()]);
            self.anchor = Some(name);
        }
        cx.notify();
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
            "escape" if self.selected.len() > 1 => {
                self.selected.clear();
                return cx.notify();
            }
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
            self.selected = HashSet::from([name.clone()]);
            self.anchor = Some(name.clone());
            let row = self.items.iter().position(|item| {
                matches!(item, Item::Branch { index, .. }
                    if self.session.read(cx).branches.branches[*index].full_name == *name)
            });
            if let Some(row) = row {
                self.scroll
                    .scroll_to_item(row, gpui::ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    fn selection(&self, cx: &App) -> Vec<Branch> {
        let branches = &self.session.read(cx).branches.branches;
        branches
            .iter()
            .filter(|branch| self.selected.contains(&branch.full_name))
            .cloned()
            .collect()
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        range
            .filter_map(|index| self.items.get(index).map(|item| self.row(index, item, cx)))
            .collect()
    }

    fn row(&self, place: usize, item: &Item, cx: &Context<Self>) -> gpui::AnyElement {
        let p = *cx.palette();
        match item {
            Item::Group { kind, open } => {
                let (key, text) = match kind {
                    BranchKind::Local => ("branches:local", t("sidebar.local")),
                    BranchKind::Remote => ("branches:remote", t("sidebar.remote")),
                };
                list_row(place, false, cx)
                    .h(px(ROW))
                    .px(px(8.))
                    .gap(px(8.))
                    .child(caret(*open).text_color(p.text_tertiary))
                    .child(eyebrow(text.to_uppercase(), cx).flex_1())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(key.to_owned(), cx)))
                    .into_any_element()
            }
            Item::Folder {
                kind,
                path,
                count,
                open,
            } => {
                let key = folder_key(*kind, path);
                let name = match kind {
                    BranchKind::Remote => path.clone(),
                    BranchKind::Local => format!("{path}/"),
                };
                list_row(place, false, cx)
                    .h(px(ROW))
                    .px(px(8.))
                    .gap(px(8.))
                    .text_color(p.text_secondary)
                    .child(caret(*open).text_color(p.text_tertiary))
                    .child(
                        icon("folder-simple")
                            .size(px(14.))
                            .text_color(p.text_tertiary),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono(cx))
                            .text_size(px(11.5))
                            .child(name),
                    )
                    .child(eyebrow(count.to_string(), cx).text_size(px(9.)))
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
    ) -> gpui::AnyElement {
        let p = *cx.palette();
        let name = branch.full_name.clone();
        let selected = self.selected.contains(&name);
        let current = branch.current;
        let switching = self.session.read(cx).switching.as_ref();
        let switching =
            switching.is_some_and(|(kind, name)| *kind == branch.kind && *name == branch.name);
        let upstream = branch.upstream.clone().unwrap_or_default();
        let tooltip = branch.name.clone();
        let this = cx.weak_entity();
        let menu_branch = branch.clone();
        let remote = branch.kind == BranchKind::Remote;
        let counts = |count: u32, arrow: &str, key: &str| {
            (count > 0).then(|| {
                let text = tr!(key, count = count, upstream = upstream);
                div()
                    .id(SharedString::from(format!("{arrow}{place}")))
                    .flex_none()
                    .text_size(px(10.))
                    .text_color(p.text_secondary)
                    .child(format!("{arrow}{count}"))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
                    })
            })
        };
        let row = div()
            .id(("branch", place))
            .w_full()
            .h(px(ROW))
            .child(
                list_row(("branch-row", place), selected || current, cx)
                    .h(px(ROW - 2.))
                    .px(px(12.))
                    .when(nested, |this| this.pl(px(32.)))
                    .gap(px(8.))
                    .text_color(if current {
                        p.text_primary
                    } else {
                        p.text_secondary
                    })
                    .when(selected && !current, |this| this.bg(p.surface_hover))
                    .when(switching, |this| this.opacity(0.7))
                    .child(if switching {
                        turning(p.primary).into_any_element()
                    } else {
                        icon(if remote { "cloud" } else { "git-branch" })
                            .size(px(14.))
                            .text_color(p.text_tertiary)
                            .into_any_element()
                    })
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
                    .children(counts(branch.ahead, "↑", "sidebar.aheadOfUpstream"))
                    .children(counts(branch.behind, "↓", "sidebar.behindUpstream"))
                    .when(current, |this| {
                        this.child(div().flex_none().size(px(7.)).rounded_full().bg(p.primary))
                    })
                    .when(!menu_open(cx), |this| {
                        this.tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
                        })
                    })
                    .on_click(cx.listener({
                        let name = name.clone();
                        move |this, event, window, cx| this.click(name.clone(), event, window, cx)
                    }))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            if !this.selected.contains(&name) {
                                this.selected = HashSet::from([name.clone()]);
                                this.anchor = Some(name.clone());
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
                    let locals = selection
                        .iter()
                        .filter(|it| it.kind == BranchKind::Local)
                        .count();
                    let reason = (locals == 0).then(|| t("branchMenu.localOnly"));
                    return menu
                        .item(danger_item(
                            "trash",
                            tr!("branchMenu.deleteMultiple", count = locals),
                            reason,
                            cx,
                            move |window, cx| {
                                let _ =
                                    delete.update(cx, |this, cx| this.delete_selected(window, cx));
                            },
                        ))
                        .item(crate::ui::menu_item(
                            "arrows-left-right",
                            tr!("branchMenu.compareMultiple", count = compare.len()),
                            None,
                            move |window, cx| menus::compare_branches(&compare, window, cx),
                        ));
                }
                menus::branch_menu(menu, &menu_branch, window, cx)
            });
        // Its submenus are drawn by the library alone.
        WithRem::new(MENU_REM, row).into_any_element()
    }

    fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<String> = self
            .selection(cx)
            .into_iter()
            .filter(|branch| branch.kind == BranchKind::Local && !branch.current)
            .map(|branch| branch.name)
            .collect();
        if names.is_empty() {
            return;
        }
        Question {
            title: t("branchMenu.deleteTitle"),
            message: tr!("sidebar.batchDeleteConfirm", count = names.len()),
            action: t("branchMenu.deleteAction"),
            danger: true,
        }
        .ask(window, cx, move |window, cx| {
            delete_branches(names, false, window, cx)
        });
    }

    fn pull_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tracked: Vec<(String, String, bool)> = self
            .selection(cx)
            .into_iter()
            .filter(|branch| branch.kind == BranchKind::Local)
            .filter_map(|branch| Some((branch.name, branch.upstream?, branch.current)))
            .collect();
        if tracked.is_empty() {
            return toast(Tone::Warning, t("branchMenu.noUpstream"), window, cx);
        }
        toast(
            Tone::Info,
            tr!("feedback.pullingMultiple", count = tracked.len()),
            window,
            cx,
        );
        self.session.update(cx, |session, cx| {
            let job = move |repository: &gittree_core::git::Repository| {
                let pulled = tracked.iter().map(|(branch, upstream, current)| {
                    let (remote, name) = split_remote(upstream);
                    if *current {
                        repository.pull(remote, Some(name))
                    } else {
                        repository
                            .fast_forward_branch(remote, name, branch)
                            .map(drop)
                    }
                });
                Ok(pulled.collect::<Vec<Result<()>>>())
            };
            session.git(window, cx, job, |session, results, window, cx| {
                let failed: Vec<_> = results.iter().filter_map(|it| it.as_ref().err()).collect();
                let (failure, success) = (failed.len(), results.len() - failed.len());
                match failed.first() {
                    None => {
                        let text = tr!("feedback.pullAllComplete", count = success);
                        toast(Tone::Success, text, window, cx);
                    }
                    Some(error) => {
                        let text = tr!(
                            "feedback.pullPartialComplete",
                            success = success,
                            failure = failure
                        );
                        let text = format!("{text}: {}", crate::format::error_text(error));
                        toast(Tone::Error, text, window, cx);
                    }
                }
                session.refresh(None, window, cx);
            });
        });
    }

    fn batch_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let selection = self.selection(cx);
        if selection.len() < 2 {
            return None;
        }
        let p = *cx.palette();
        let more = selection.len().saturating_sub(5);
        let chips = selection.iter().take(5).enumerate().map(|(index, branch)| {
            let name = branch.full_name.clone();
            h_flex()
                .gap(px(2.))
                .rounded_full()
                .pl(px(8.))
                .pr(px(2.))
                .bg(p.surface_primary)
                .font_family(mono(cx))
                .text_size(px(11.))
                .max_w_full()
                .child(div().min_w_0().truncate().child(branch.name.clone()))
                .child(
                    small_icon_button(
                        ("chip", index),
                        "x",
                        tr!("sidebar.batchRemove", branch = branch.name),
                    )
                    .size(px(20.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected.remove(&name);
                        cx.notify();
                    })),
                )
        });
        let chips = chips.collect::<Vec<_>>();
        Some(
            v_flex()
                .flex_none()
                .gap(px(8.))
                .p(px(10.))
                .border_t_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .child(
                    h_flex()
                        .justify_between()
                        .child(tr!("sidebar.batchSelected", count = selection.len()))
                        .child(
                            small_icon_button("batch-close", "x", t("common.close")).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.selected.clear();
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(5.))
                        .children(chips)
                        .when(more > 0, |this| {
                            this.child(badge(format!("+{more}"), Tone::Neutral, cx))
                        }),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(
                            small_pill("batch-pull", t("sidebar.pullAll"))
                                .icon(icon("download-simple"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pull_selected(window, cx);
                                })),
                        )
                        .child(
                            small_pill("batch-compare", t("sidebar.batchCompare"))
                                .icon(icon("arrows-left-right"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    menus::compare_branches(&this.selection(cx), window, cx);
                                })),
                        )
                        .child(
                            small_pill("batch-delete", t("sidebar.batchDelete"))
                                .danger()
                                .icon(icon("trash"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.delete_selected(window, cx);
                                })),
                        ),
                ),
        )
    }

    fn section(
        &self,
        key: &'static str,
        title: SharedString,
        count: usize,
        rows: Vec<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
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
                    .bg(p.surface_secondary)
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.surface_hover))
                    .child(caret(open).text_color(p.text_tertiary))
                    .child(title)
                    .when(count > 0, |this| this.child(counter(count, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(key.to_owned(), cx))),
            )
            .when(open && !rows.is_empty(), |this| {
                this.child(
                    div().max_h(px(170.)).child(
                        v_flex()
                            .id((key, 1_usize))
                            .p(px(4.))
                            .max_h(px(170.))
                            .children(rows)
                            .overflow_y_scrollbar(),
                    ),
                )
            })
    }

    fn stash_rows(&self, cx: &Context<Self>) -> Vec<gpui::AnyElement> {
        let p = *cx.palette();
        let row = |(place, stash): (usize, &gittree_core::git::StashEntry)| {
            let index = stash.index;
            let tooltip = format!("{} · {}", stash.message, date_time(stash.date));
            list_row(("stash", place), false, cx)
                .flex_none()
                .h(px(34.))
                .pl(px(10.))
                .pr(px(4.))
                .gap(px(8.))
                .child(icon("archive").size(px(13.)).text_color(p.text_tertiary))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(stash.message.clone()),
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
                })
                .child(
                    small_icon_button(
                        ("stash-menu", place),
                        "dots-three",
                        t("sidebar.stashActions"),
                    )
                    .dropdown_menu(move |menu, _, cx| {
                        let act = |action: StashAction| {
                            move |window: &mut Window, cx: &mut App| {
                                stash_action(action, index, window, cx);
                            }
                        };
                        let (pop, apply) = (act(StashAction::Pop), act(StashAction::Apply));
                        let drop = act(StashAction::Drop);
                        menu.item(menu_item("archive", t("sidebar.stashPop"), None, pop))
                            .item(menu_item("tray", t("sidebar.stashApply"), None, apply))
                            .separator()
                            .item(danger_item("trash", t("sidebar.stashDrop"), None, cx, drop))
                    }),
                )
                .into_any_element()
        };
        self.session
            .read(cx)
            .stashes
            .iter()
            .enumerate()
            .map(row)
            .collect()
    }

    fn tag_rows(&self, cx: &Context<Self>) -> Vec<gpui::AnyElement> {
        let p = *cx.palette();
        let row = |(place, tag): (usize, &gittree_core::git::Tag)| {
            let commit = tag.commit.clone();
            let tooltip = format!("{} · {}", tag.name, date_time(tag.date));
            list_row(("tag", place), false, cx)
                .flex_none()
                .h(px(34.))
                .px(px(10.))
                .gap(px(8.))
                .child(icon("tag").size(px(13.)).text_color(p.text_tertiary))
                .child(div().flex_1().min_w_0().truncate().child(tag.name.clone()))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
                })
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

#[derive(Clone, Copy, PartialEq)]
enum StashAction {
    Pop,
    Apply,
    Drop,
}

fn stash_action(action: StashAction, index: usize, window: &mut Window, cx: &mut App) {
    let run = move |window: &mut Window, cx: &mut App| {
        Session::global(cx).update(cx, |session, cx| {
            let done = match action {
                StashAction::Drop => t("branchMenu.operationComplete"),
                _ => t("feedback.stashApplied"),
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
        danger: true,
    }
    .ask(window, cx, run);
}

/// Deletes the merged branches, then asks about the others.
fn delete_branches(names: Vec<String>, force: bool, window: &mut Window, cx: &mut App) {
    Session::global(cx).update(cx, |session, cx| {
        let job = move |repository: &gittree_core::git::Repository| {
            repository.delete_branches(&names, force)
        };
        session.git(
            window,
            cx,
            job,
            move |session, results: Vec<BranchDeletion>, window, cx| {
                let failed: Vec<&BranchDeletion> =
                    results.iter().filter(|it| it.result.is_err()).collect();
                let (failure, success) = (failed.len(), results.len() - failed.len());
                session.refresh(None, window, cx);
                if failed.is_empty() {
                    let text = tr!("sidebar.batchDeleteAllSuccess", count = success);
                    return toast(Tone::Success, text, window, cx);
                }
                if force {
                    let text = tr!(
                        "sidebar.batchDeleteResult",
                        success = success,
                        failed = failure
                    );
                    let reason = failed[0]
                        .result
                        .as_ref()
                        .err()
                        .map(crate::format::error_text);
                    let text = format!("{text}: {}", reason.unwrap_or_default());
                    return toast(Tone::Error, text, window, cx);
                }
                let names = failed
                    .iter()
                    .map(|it| it.branch.clone())
                    .collect::<Vec<_>>();
                Question {
                    title: t("branchMenu.forceDeleteTitle"),
                    message: tr!("sidebar.batchForceDeleteConfirm", count = failure),
                    action: t("branchMenu.forceDeleteAction"),
                    danger: true,
                }
                .ask(window, cx, move |window, cx| {
                    delete_branches(names, true, window, cx)
                });
            },
        );
    });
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
    let searching = !query.is_empty();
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
        let open = searching || !collapsed(key);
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
            let open = searching || !collapsed(&folder_key(kind, path));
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
        let (loaded, worktree_count) = (session.loaded, session.worktrees.len());
        let agents = agents::enabled(cx);
        let showing_agents = agents && session.show_agents;
        let filtering = !self.filter.read(cx).value().is_empty();
        let list = if self.items.is_empty() {
            match (loaded, filtering) {
                (false, _) => crate::ui::loading(t("common.loading"), cx).into_any_element(),
                (true, true) => {
                    empty_state("magnifying-glass", t("sidebar.noMatch"), cx).into_any_element()
                }
                (true, false) => {
                    empty_state("git-branch", t("sidebar.noBranches"), cx).into_any_element()
                }
            }
        } else {
            uniform_list("branches", self.items.len(), cx.processor(Self::rows))
                .track_scroll(&self.scroll)
                .size_full()
                .into_any_element()
        };
        let stashes = self.stash_rows(cx);
        let tags = self.tag_rows(cx);
        let worktrees = worktree_rows(&self.session, cx);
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
                    .when(!showing_agents, |this| {
                        this.child(
                            icon_button("new-branch", "plus", t("sidebar.newBranch"))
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
                        .pt(px(if agents { 8. } else { 12. }))
                        .pb(px(8.))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .child(search_field(&self.filter, "magnifying-glass", window, cx)),
                )
                .child(
                    div()
                        .id("branch-area")
                        .track_focus(&self.focus)
                        .on_key_down(cx.listener(Self::key))
                        .flex_1()
                        .min_h_0()
                        .px(px(8.))
                        .py(px(4.))
                        .child(list)
                        .vertical_scrollbar(&self.scroll),
                )
                .children(self.batch_bar(cx))
                .child(self.section(
                    "worktrees",
                    t("agents.worktrees"),
                    worktree_count,
                    worktrees,
                    cx,
                ))
                .child(self.section("stashes", t("sidebar.stashes"), 0, stashes, cx))
                .child(self.section("tags", t("sidebar.tags"), 0, tags, cx))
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
        // A search shows its results even in closed groups.
        assert_eq!(
            show(&tree(&branches, "deep", |_| true)),
            "# feature/deep(1) b"
        );
    }
}
