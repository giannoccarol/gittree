//! Entries of the menus, with the sizes of GitTree 1.x: rows of 34 points and
//! letters of 12. The library takes its own from the size of the text.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, DismissEvent, ElementId, Global, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, SharedString, Window, div, px,
};
use gpui_component::Icon;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::tooltip::Tooltip;

use crate::assets::icon;
use crate::theme::ActivePalette;

/// Height of a row; the menu leaves almost two points between them.
const ROW: Pixels = px(32.);
const ICON: Pixels = px(12.);
/// The size that gives letters of 12 points to a submenu, which the library
/// draws alone. See [`WithRem`].
pub const MENU_REM: Pixels = px(12. / 0.875);

/// The space around an icon gives its height to the row of a submenu too.
fn placed(icon: Icon) -> Icon {
    icon.size(ICON).my((ROW - ICON) / 2.).ml(px(6.)).mr(px(5.))
}

/// The icon of an entry or of a submenu.
pub fn menu_icon(name: &'static str) -> Icon {
    placed(icon(name))
}

fn entry(label: SharedString, blocked: Option<SharedString>, danger: bool) -> PopupMenuItem {
    let disabled = blocked.is_some();
    noted(label, blocked, danger).disabled(disabled)
}

/// The note is what the row says under the pointer.
fn noted(label: SharedString, note: Option<SharedString>, danger: bool) -> PopupMenuItem {
    let spoken = match &note {
        Some(reason) => format!("{label}: {reason}").into(),
        None => label.clone(),
    };
    PopupMenuItem::element(move |_, cx: &mut App| {
        div()
            .id("entry")
            .flex_1()
            .min_w_0()
            .h(ROW)
            .line_height(ROW)
            .text_size(px(12.))
            .truncate()
            .when(danger, |this| this.text_color(cx.palette().error_text))
            .when_some(note.clone(), |this, reason| {
                this.tooltip(move |window, cx| Tooltip::new(reason.clone()).build(window, cx))
            })
            .child(label.clone())
    })
    .accessibility_label(spoken)
}

/// An entry of a menu. A disabled one explains why under the pointer.
pub fn menu_item(
    name: &'static str,
    label: impl Into<SharedString>,
    blocked: Option<SharedString>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    entry(label.into(), blocked, false)
        .icon(menu_icon(name))
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// An entry that can be chosen, with a note under the pointer.
pub fn noted_item(
    name: &'static str,
    label: impl Into<SharedString>,
    note: Option<SharedString>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    noted(label.into(), note, false)
        .icon(menu_icon(name))
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// An entry without an icon.
pub fn menu_words(
    label: impl Into<SharedString>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    entry(label.into(), None, false).on_click(move |_, window, cx| on_click(window, cx))
}

/// An entry that throws something away.
pub fn danger_item(
    name: &'static str,
    label: impl Into<SharedString>,
    blocked: Option<SharedString>,
    cx: &App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    let danger = blocked.is_none();
    let icon = menu_icon(name).when(danger, |icon| icon.text_color(cx.palette().error_text));
    entry(label.into(), blocked, danger)
        .icon(icon)
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// One of several values, with a mark on the chosen one.
pub fn menu_choice(label: impl Into<SharedString>, chosen: bool) -> PopupMenuItem {
    let mark = if chosen { icon("check") } else { Icon::empty() };
    entry(label.into(), None, false)
        .icon(placed(mark))
        .checked(chosen)
}

/// A value that cannot be chosen. It explains why under the pointer.
pub fn blocked_choice(label: SharedString, reason: SharedString) -> PopupMenuItem {
    entry(label, Some(reason), false).icon(placed(Icon::empty()))
}

/// Whether a menu opened with the right button is on the screen.
struct MenuOpen(bool);

impl Global for MenuOpen {}

/// The description of a row has to stay away from the menu of that row.
pub fn menu_open(cx: &App) -> bool {
    cx.try_global::<MenuOpen>().is_some_and(|open| open.0)
}

/// Notes that this menu is open, until it is dismissed.
pub fn note_menu(window: &mut Window, cx: &mut Context<PopupMenu>) {
    cx.set_global(MenuOpen(true));
    window.refresh();
    let menu = cx.entity();
    cx.subscribe_in(&menu, window, |_, _, _: &DismissEvent, window, cx| {
        cx.set_global(MenuOpen(false));
        window.refresh();
    })
    .detach();
}

/// Draws its content, and the menus it opens, with another base for the sizes
/// that the library measures in `rem`.
pub struct WithRem {
    rem: Pixels,
    content: AnyElement,
}

impl WithRem {
    pub fn new(rem: Pixels, content: impl IntoElement) -> Self {
        Self {
            rem,
            content: content.into_any_element(),
        }
    }
}

impl Element for WithRem {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let content = &mut self.content;
        let id = window.with_rem_size(Some(self.rem), |window| content.request_layout(window, cx));
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let content = &mut self.content;
        window.with_rem_size(Some(self.rem), |window| content.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let content = &mut self.content;
        window.with_rem_size(Some(self.rem), |window| content.paint(window, cx));
    }
}
