//! Tabs of the open repositories.

use gpui::prelude::*;
use gpui::{App, Context, Entity, FontWeight, SharedString, Window, div, px};
use gpui_component::h_flex;
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use gpui_component::tooltip::Tooltip;
use std::path::PathBuf;

use crate::assets::icon;
use crate::i18n::t;
use crate::preferences::Preferences;
use crate::session::{RemoteAction, Session};
use crate::theme::ActivePalette;
use crate::tr;
use crate::ui::{icon_button, pill, small_icon_button};
use gpui_component::Sizable;
use gpui_component::button::Button;

/// Tabs next to each other; the others are in a menu.
const VISIBLE: usize = 4;

/// A tab while it is moved.
#[derive(Clone)]
struct Dragged {
    index: usize,
    name: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        div()
            .px(px(14.))
            .py(px(7.))
            .rounded_full()
            .border_1()
            .border_color(p.border_strong)
            .bg(p.surface_primary)
            .child(self.name.clone())
    }
}

pub fn render(session: &Entity<Session>, cx: &App) -> impl IntoElement + use<> {
    let state = session.read(cx);
    let preferences = Preferences::get(cx);
    let pinned = |path: &PathBuf| {
        preferences
            .repositories
            .get(path)
            .is_some_and(|it| it.pinned)
    };
    let active = state.path().map(ToOwned::to_owned);
    // Pinned ones first; the active one is always visible.
    let mut order: Vec<usize> = (0..state.entries.len()).collect();
    order.sort_by_key(|&index| !pinned(&state.entries[index].path));
    if let Some(place) = order
        .iter()
        .position(|&i| Some(&state.entries[i].path) == active.as_ref())
        && place >= VISIBLE
    {
        let index = order.remove(place);
        order.insert(VISIBLE - 1, index);
    }
    let hidden = order.split_off(order.len().min(VISIBLE));
    let hidden: Vec<(SharedString, PathBuf)> = hidden
        .into_iter()
        .map(|index| {
            (
                state.entries[index].name.clone().into(),
                state.entries[index].path.clone(),
            )
        })
        .collect();
    let tabs: Vec<_> = order
        .into_iter()
        .map(|index| tab(session, index, pinned(&state.entries[index].path), cx))
        .collect();
    let owner = session.clone();
    h_flex()
        .id("tabs")
        .flex_1()
        .min_w_0()
        .gap(px(8.))
        .children(tabs)
        .when(!hidden.is_empty(), |this| {
            let count = hidden.len().to_string();
            this.child(
                pill("more-tabs", count)
                    .occlude()
                    .dropdown_caret(true)
                    .tooltip(t("tabs.more"))
                    .dropdown_menu(move |menu, _, _| {
                        let menu = menu.scrollable(true).max_h(px(420.));
                        hidden.iter().fold(menu, |menu, (name, path)| {
                            let (owner, path) = (owner.clone(), path.clone());
                            menu.item(PopupMenuItem::new(name.clone()).on_click(
                                move |_, window, cx| {
                                    owner.update(cx, |session, cx| session.open(&path, window, cx));
                                },
                            ))
                        })
                    }),
            )
        })
        .child(
            icon_button("add-tab", "plus", t("tabs.add"))
                .occlude()
                .on_click(|_, window, cx| super::menus::add_repository(window, cx)),
        )
}

fn tab(
    session: &Entity<Session>,
    index: usize,
    pinned: bool,
    cx: &App,
) -> impl IntoElement + use<> {
    let p = *cx.palette();
    let state = session.read(cx);
    let entry = &state.entries[index];
    let (name, path): (SharedString, _) = (entry.name.clone().into(), entry.path.clone());
    let active = state.path() == Some(path.as_path());
    let sync = state
        .sync
        .get(&path)
        .filter(|sync| sync.ahead + sync.behind > 0)
        .cloned();
    let syncing = state
        .running
        .as_ref()
        .is_some_and(|(running, _)| *running == path);
    let (open, close, drop) = (session.clone(), session.clone(), session.clone());
    let (open_path, close_path, pin_path) = (path.clone(), path.clone(), path.clone());
    let tooltip: SharedString = path.display().to_string().into();
    h_flex()
        .id(("tab", index))
        .group("tab")
        // On Windows a press on what the header shows through moves the window.
        .occlude()
        .h(px(34.))
        .max_w(px(260.))
        .px(px(12.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .gap(px(8.))
        .rounded_full()
        .border_1()
        .cursor_pointer()
        .when(active, |this| {
            this.border_color(p.primary_muted).bg(p.primary_soft)
        })
        .when(!active, |this| {
            this.border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .text_color(p.text_secondary)
                .hover(move |style| style.bg(p.surface_hover))
        })
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .on_click(move |_, window, cx| {
            open.update(cx, |session, cx| session.open(&open_path, window, cx));
        })
        .on_aux_click({
            let (close, path) = (close.clone(), close_path.clone());
            move |event, window, cx| {
                if event.is_middle_click() {
                    close.update(cx, |session, cx| {
                        session.close_repository(&path, window, cx)
                    });
                }
            }
        })
        .on_drag(
            Dragged {
                index,
                name: name.clone(),
            },
            |dragged, _, _, cx| cx.new(|_| dragged.clone()),
        )
        .drag_over::<Dragged>(move |style, _, _, _| style.border_color(p.border_focus))
        .on_drop(move |dragged: &Dragged, _, cx| {
            drop.update(cx, |session, cx| session.reorder(dragged.index, index, cx));
        })
        .child(if pinned {
            icon("push-pin").size(px(12.)).into_any_element()
        } else {
            let color = if active { p.primary } else { p.border_strong };
            div()
                .flex_none()
                .size(px(8.))
                .rounded_full()
                .bg(color)
                .into_any_element()
        })
        .child(div().flex_1().min_w_0().truncate().child(name))
        .when(syncing, |this| this.child(crate::ui::spinner(cx)))
        .when_some(sync.filter(|_| !syncing), |this, sync| {
            let label = tr!(
                "tabs.syncState",
                branch = sync.branch,
                ahead = sync.ahead,
                behind = sync.behind
            );
            let mut text = Vec::new();
            if sync.ahead > 0 {
                text.push(format!("↑{}", sync.ahead));
            }
            if sync.behind > 0 {
                text.push(format!("↓{}", sync.behind));
            }
            let action = if sync.behind > 0 {
                RemoteAction::Pull
            } else {
                RemoteAction::Push
            };
            let session = session.clone();
            this.child(
                crate::ui::small_pill(("sync", index), text.join(" "))
                    .h(px(20.))
                    .px(px(7.))
                    .text_size(px(10.))
                    .tooltip(label)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        session.update(cx, |session, cx| {
                            session.open(&path, window, cx);
                            session.remote(action, window, cx);
                        });
                    }),
            )
        })
        .child(
            h_flex()
                .flex_none()
                .gap(px(8.))
                .child({
                    let label = t(if pinned { "tabs.unpin" } else { "tabs.pin" });
                    let name = if pinned { "push-pin-slash" } else { "push-pin" };
                    tab_button(("pin", index), name, label, cx).on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        Preferences::update_repository(&pin_path, cx, |it| {
                            it.pinned = !it.pinned;
                        });
                        cx.refresh_windows();
                    })
                })
                .child(
                    tab_button(("close", index), "x", t("common.close"), cx).on_click(
                        move |_, window, cx| {
                            cx.stop_propagation();
                            close.update(cx, |session, cx| {
                                session.close_repository(&close_path, window, cx);
                            });
                        },
                    ),
                ),
        )
}

fn tab_button(
    id: (&'static str, usize),
    name: &'static str,
    label: SharedString,
    cx: &App,
) -> Button {
    let p = cx.palette();
    small_icon_button(id, name, label)
        .with_size(px(14.7))
        .size(px(18.))
        .border_0()
        .bg(p.surface_primary)
        .text_color(p.text_tertiary)
}
