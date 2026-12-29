//! Tabs of the open repositories.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, DragMoveEvent, Entity, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, MouseButton, SharedString, Stateful, Transformation, Window, div, px, radians,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::popover::Popover;
use gpui_component::{h_flex, v_flex};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::assets::icon;
use crate::i18n::t;
use crate::preferences::Preferences;
use crate::session::{Session, VISIBLE_TABS};
use crate::theme::{ActivePalette, Height, RADIUS, RADIUS_PANEL, mono};
use crate::tr;
use crate::ui::motion::{Curve, FAST, Touched, follow, mix};
use crate::ui::{
    Button, hint, icon_button, outline_shadow, search_field, strong_bar_pill, sync_badge, turning,
};

/// A tab while it is moved.
#[derive(Clone)]
struct Dragged {
    path: PathBuf,
    name: SharedString,
    pinned: bool,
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

/// What a tab shows of its repository.
struct Tab {
    path: PathBuf,
    name: SharedString,
    pinned: bool,
    active: bool,
}

pub struct Tabs {
    session: Entity<Session>,
    search: Entity<InputState>,
    /// The menu of the tabs that have no room.
    open: bool,
    focus: HashMap<PathBuf, FocusHandle>,
    dragged: Option<PathBuf>,
    /// The tab next to which the dragged one would go, and whether after it.
    mark: Option<(PathBuf, bool)>,
}

impl Tabs {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        let hint = t("tabs.overflowSearch");
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            session,
            search,
            open: false,
            focus: HashMap::new(),
            dragged: None,
            mark: None,
        }
    }

    fn tabs(&self, cx: &App) -> Vec<Tab> {
        let session = self.session.read(cx);
        let preferences = Preferences::get(cx);
        let tab = |entry: &gittree_services::registry::RepositoryEntry| Tab {
            pinned: preferences.is_pinned(&entry.path),
            active: session.path() == Some(entry.path.as_path()),
            name: entry.name.clone().into(),
            path: entry.path.clone(),
        };
        session.entries.iter().map(tab).collect()
    }

    fn select(&self, path: &Path, window: &mut Window, cx: &mut App) {
        self.session
            .update(cx, |session, cx| session.select_tab(path, window, cx));
    }

    fn close(&self, path: &Path, window: &mut Window, cx: &mut App) {
        self.session
            .update(cx, |session, cx| session.close_repository(path, window, cx));
    }

    /// Alt and an arrow move the tab by one place.
    fn key(&mut self, path: &Path, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let after = match event.keystroke.key.as_str() {
            "right" => true,
            "left" => false,
            _ => return cx.propagate(),
        };
        if !event.keystroke.modifiers.alt {
            return cx.propagate();
        }
        self.session.update(cx, |session, cx| {
            let entries = &session.entries;
            let place = entries.iter().position(|entry| entry.path == path);
            let next = place.and_then(|place| match after {
                true => entries.get(place + 1),
                false => entries.get(place.checked_sub(1)?),
            });
            if let Some(next) = next.map(|entry| entry.path.clone()) {
                session.move_tab(path, &next, after, cx);
            }
        });
    }

    fn drag_over(
        &mut self,
        path: &Path,
        pinned: bool,
        event: &DragMoveEvent<Dragged>,
        cx: &mut Context<Self>,
    ) {
        let pointer = event.event.position;
        let dragged = event.drag(cx);
        let here = event.bounds.contains(&pointer)
            && dragged.pinned == pinned
            && dragged.path.as_path() != path;
        let mark = here.then(|| (path.to_path_buf(), pointer.x >= event.bounds.center().x));
        let was_here = self.mark.as_ref().is_some_and(|(marked, _)| marked == path);
        if (here || was_here) && self.mark != mark {
            self.mark = mark;
            cx.notify();
        }
    }

    fn drop(&mut self, dragged: &Dragged, cx: &mut Context<Self>) {
        if let Some((target, after)) = self.mark.take() {
            self.session.update(cx, |session, cx| {
                session.move_tab(&dragged.path, &target, after, cx);
            });
        }
    }

    /// Commits to push and to pull, or that they are on their way.
    fn sync(&self, id: &'static str, place: usize, path: &Path, cx: &App) -> Option<AnyElement> {
        let p = *cx.palette();
        let session = self.session.read(cx);
        let running = session.running.as_ref();
        if running.is_some_and(|(running, _)| running == path) {
            let badge = h_flex()
                .id((id, place))
                .flex_none()
                .h(px(18.))
                .min_w(px(25.))
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .tooltip(hint(t("tabs.syncing")))
                .child(turning(p.signal));
            return Some(badge.into_any_element());
        }
        let sync = session.sync.get(path)?;
        if sync.ahead + sync.behind == 0 {
            return None;
        }
        let label = tr!(
            "tabs.syncState",
            branch = sync.branch,
            ahead = sync.ahead,
            behind = sync.behind
        );
        let badge = sync_badge(sync.ahead, sync.behind, cx).id((id, place));
        Some(badge.tooltip(hint(label)).into_any_element())
    }

    fn tab(
        &mut self,
        place: usize,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let touched = Touched::new(("tab-touch", place), true, window, cx);
        let Tab {
            path,
            name,
            pinned,
            active,
        } = tab;
        let focus = self.focus.entry(path.clone());
        let focus = focus.or_insert_with(|| cx.focus_handle()).clone();
        let dragging = cx.has_active_drag();
        let moving = dragging && self.dragged.as_ref() == Some(&path);
        let mark = self.mark.as_ref().filter(|_| dragging);
        let after = mark
            .filter(|(target, _)| *target == path)
            .map(|(_, after)| *after);
        let controls = active || focus.contains_focused(window, cx);
        let pointed = touched.color;
        let shown = |control: AnyElement, always: bool| {
            div()
                .flex_none()
                .when(!always, |this| this.opacity(pointed))
                .child(control)
        };
        let pin = {
            let path = path.clone();
            let label = t(if pinned { "tabs.unpin" } else { "tabs.pin" });
            let touched = Touched::new(("pin-touch", place), true, window, cx);
            let resting = if pinned { p.primary } else { p.text_tertiary };
            let turned = if pinned { 1. } else { touched.place };
            let size = 1. + 0.1 * touched.place;
            let sign = icon("push-pin").size(px(12.));
            control(("pin", place), label, cx)
                .bg(mix(p.surface_primary, p.primary_soft, touched.color))
                .text_color(mix(resting, p.primary, touched.color))
                .child(
                    sign.transform(
                        Transformation::scale(gpui::size(size, size))
                            .with_rotation(radians(-0.314 * turned)),
                    ),
                )
                .child(touched.sense(px(0.)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.session
                        .update(cx, |session, cx| session.pin_tab(&path, cx));
                }))
        };
        let close = {
            let path = path.clone();
            let touched = Touched::new(("close-touch", place), true, window, cx);
            let size = 1. + 0.15 * touched.place - 0.25 * touched.press;
            control(("close", place), t("common.close"), cx)
                .bg(mix(p.surface_primary, p.error_soft, touched.color))
                .text_color(mix(p.text_tertiary, p.error_text, touched.color))
                .child(
                    icon("x")
                        .size(px(12.))
                        .transform(Transformation::scale(gpui::size(size, size))),
                )
                .child(touched.sense(px(0.)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close(&path, window, cx);
                }))
        };
        let dragged = Dragged {
            path: path.clone(),
            name: name.clone(),
            pinned,
        };
        let this = cx.weak_entity();
        let on = if active { 1. } else { 0. };
        let dot = follow(("dot", place), on, FAST, Curve::Spring, window, cx);
        let dot = 7. + 1.75 * dot;
        h_flex()
            .id(("tab", place))
            .group("tab")
            .track_focus(&focus.tab_index(0).tab_stop(true))
            .role(gpui::Role::Tab)
            .aria_label(name.clone())
            .aria_selected(active)
            // On Windows a press on what the header shows through moves the window.
            .occlude()
            .relative()
            .h(px(34.))
            .min_w(px(112.))
            .max_w(px(220.))
            .px(px(12.))
            .gap(px(8.))
            .text_size(px(12.))
            .rounded_full()
            .border_1()
            // Windows has no open hand, and an arrow would come instead.
            .map(|this| match cfg!(windows) {
                true => this.cursor_pointer(),
                false => this.cursor_grab(),
            })
            .when(moving, |this| this.opacity(0.45))
            .when(active, |this| {
                this.border_color(p.primary_muted)
                    .bg(p.primary_soft)
                    .shadow(p.shadow(Height::Low))
            })
            .when(!active, |this| {
                let back = match pinned {
                    true => p.surface_primary,
                    false => p.surface_secondary,
                };
                this.border_color(mix(p.border_subtle, p.border_default, pointed))
                    .bg(mix(back, p.surface_hover, pointed))
                    .text_color(mix(p.text_secondary, p.text_primary, pointed))
            })
            .focus_visible(move |style| {
                style.shadow(outline_shadow(p.border_focus, p.surface_primary))
            })
            .on_click(cx.listener({
                let path = path.clone();
                move |this, _, window, cx| this.select(&path, window, cx)
            }))
            .on_aux_click(cx.listener({
                let path = path.clone();
                move |this, event: &gpui::ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        this.close(&path, window, cx);
                    }
                }
            }))
            .on_key_down(cx.listener({
                let path = path.clone();
                move |this, event, _, cx| this.key(&path, event, cx)
            }))
            .on_drag(dragged, move |dragged, _, _, cx| {
                let _ = this.update(cx, |this, _| {
                    this.dragged = Some(dragged.path.clone());
                    this.mark = None;
                });
                cx.new(|_| dragged.clone())
            })
            .on_drag_move(cx.listener({
                let path = path.clone();
                move |this, event, _, cx| this.drag_over(&path, pinned, event, cx)
            }))
            .on_drop(cx.listener(|this, dragged, _, cx| this.drop(dragged, cx)))
            .when_some(after, |this, after| {
                let line = div()
                    .absolute()
                    .top(px(5.))
                    .bottom(px(5.))
                    .w(px(2.))
                    .rounded_full()
                    .bg(p.primary);
                this.child(match after {
                    true => line.right(px(-4.)),
                    false => line.left(px(-4.)),
                })
            })
            .child(
                h_flex().flex_none().size(px(7.)).justify_center().child(
                    div()
                        .flex_none()
                        .size(px(dot))
                        .rounded_full()
                        .bg(if active { p.primary } else { p.border_strong }),
                ),
            )
            .child(
                div()
                    .id(("name", place))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(match active {
                        true => FontWeight::SEMIBOLD,
                        false => FontWeight::MEDIUM,
                    })
                    .tooltip(hint(path.display().to_string()))
                    .child(name),
            )
            .child(shown(pin.into_any_element(), controls || pinned))
            .children(self.sync("sync", place, &path, cx))
            .child(shown(close.into_any_element(), controls))
            .child(touched.sense(px(0.)))
    }

    /// The button with the tabs that have no room, and its menu.
    fn more(&self, hidden: Vec<Tab>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let inside = hidden.iter().any(|tab| tab.active);
        let button: Button = strong_bar_pill("more-tabs", hidden.len().to_string())
            .icon(icon("caret-down"))
            .h(px(34.))
            .gap(px(4.))
            .text_size(px(11.))
            .tooltip(t("tabs.more"))
            .when(inside, |this| {
                this.bg(p.primary_soft)
                    .border_color(p.primary_muted)
                    .text_color(p.text_primary)
            });
        let (this, view) = (cx.weak_entity(), cx.entity());
        let search = self.search.clone();
        let menu = Popover::new("tab-menu")
            .anchor(gpui::Anchor::TopRight)
            .open(self.open)
            .on_open_change(move |open, window, cx| {
                if *open {
                    // The menu itself takes the focus first.
                    let search = search.clone();
                    window.defer(cx, move |window, cx| {
                        search.focus_handle(cx).focus(window, cx);
                    });
                }
                let _ = this.update(cx, |this, cx| {
                    this.open = *open;
                    cx.notify();
                });
            })
            .trigger(button)
            .content(move |_, window, cx| {
                view.update(cx, |this, cx| this.menu(window, cx).into_any_element())
            })
            .p(px(8.))
            .border_color(p.border_default)
            .shadow(p.shadow(Height::Middle))
            .rounded(RADIUS_PANEL);
        div().flex_none().occlude().child(menu)
    }

    fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut hidden = self.tabs(cx);
        hidden.drain(..VISIBLE_TABS.min(hidden.len()));
        hidden.retain(|tab| {
            let path = tab.path.display().to_string();
            tab.name.to_lowercase().contains(&query) || path.to_lowercase().contains(&query)
        });
        let window_size = window.viewport_size();
        let rows: Vec<_> = hidden
            .into_iter()
            .enumerate()
            .map(|(row, tab)| self.menu_row(row, tab, cx))
            .collect();
        let empty = rows.is_empty();
        v_flex()
            .w(px(360.).min(window_size.width * 0.7))
            .gap(px(8.))
            .child(search_field(&self.search, "magnifying-glass", window, cx))
            .child(
                v_flex()
                    .id("tab-menu-rows")
                    .max_h(px(320.).min(window_size.height * 0.5))
                    .overflow_y_scroll()
                    .gap(px(4.))
                    .children(rows)
                    .when(empty, |this| {
                        this.child(
                            div()
                                .p(px(12.))
                                .text_center()
                                .text_size(px(12.))
                                .text_color(p.text_tertiary)
                                .child(t("tabs.overflowEmpty")),
                        )
                    }),
            )
    }

    fn menu_row(&self, row: usize, tab: Tab, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let sync = self.sync("menu-sync", row, &tab.path, cx);
        let path = tab.path.display().to_string();
        v_flex()
            .id(("more-tab", row))
            .flex_none()
            .w_full()
            .gap(px(4.))
            .px(px(12.))
            .py(px(8.))
            .rounded(RADIUS)
            .border_1()
            .cursor_pointer()
            .tab_index(0)
            .map(|this| match tab.active {
                true => this.border_color(p.primary_muted).bg(p.primary_soft),
                false => this
                    .border_color(gpui::transparent_black())
                    .bg(p.surface_secondary)
                    .hover(move |style| style.border_color(p.border_default).bg(p.surface_hover)),
            })
            .focus_visible(move |style| style.border_color(p.border_default).bg(p.surface_hover))
            .child(
                h_flex()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .when(tab.pinned, |this| {
                        this.child(div().flex_none().text_color(p.primary).child("•"))
                    })
                    .child(div().flex_1().min_w_0().truncate().child(tab.name))
                    .children(sync),
            )
            .child(
                div()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(px(10.))
                    .text_color(p.text_tertiary)
                    .child(path),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open = false;
                cx.notify();
                this.select(&tab.path, window, cx);
            }))
    }
}

impl Render for Tabs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut visible = self.tabs(cx);
        self.focus
            .retain(|path, _| visible.iter().any(|tab| tab.path == *path));
        let hidden = visible.split_off(visible.len().min(VISIBLE_TABS));
        let tabs: Vec<_> = visible
            .into_iter()
            .enumerate()
            .map(|(place, tab)| self.tab(place, tab, window, cx))
            .collect();
        h_flex()
            .id("tabs")
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            // One point higher than the buttons, like in 1.x.
            .child(h_flex().min_w_0().mb(px(2.)).gap(px(4.)).children(tabs))
            .when(!hidden.is_empty(), |this| this.child(self.more(hidden, cx)))
            .child(
                icon_button("add-tab", "plus", t("tabs.add"))
                    .occlude()
                    .on_click(|_, window, cx| super::menus::add_repository(window, cx)),
            )
    }
}

/// The small round buttons of a tab.
fn control(id: (&'static str, usize), label: SharedString, cx: &App) -> Stateful<Div> {
    let p = *cx.palette();
    h_flex()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .size(px(18.))
        .justify_center()
        .relative()
        .rounded_full()
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(move |style| style.shadow(outline_shadow(p.border_focus, p.surface_primary)))
        .tooltip(hint(label))
        // The tab would be selected, or moved.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}
