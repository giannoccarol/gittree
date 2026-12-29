//! Building blocks shared by the views.

pub mod attempt;
mod form;
mod grip;
mod menu;
mod picker;
mod scroll;
mod translated;

pub use form::{Form, Values};
pub use grip::{GRIP_CENTER, Grip, grip};
pub use menu::{
    MENU_REM, WithRem, blocked_choice, danger_item, menu_choice, menu_icon, menu_item, menu_open,
    menu_words, note_menu, noted_item,
};
pub use picker::{Picker, branch_picker, picker_value};
pub use scroll::SmoothScroll;
pub use translated::Translated;

use gpui::prelude::*;
use gpui::{
    Anchor, Animation, AnimationExt, AnyElement, App, BoxShadow, Context, Div, ElementId, Entity,
    FocusHandle, Focusable, FontWeight, Hsla, PathBuilder, Pixels, Point, SharedString, Stateful,
    Window, canvas, div, point, px, relative,
};
use gpui_component::button::{Button, ButtonRounded, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::dialog::Dialog;
use gpui_component::input::{Input, InputState};
use gpui_component::label::Label;
use gpui_component::menu::{DropdownMenu, PopupMenu};
use gpui_component::notification::Notification;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, Sizable, Size, WindowExt, h_flex, v_flex};

use std::time::Duration;

use attempt::waiting;

use crate::assets::icon;
use crate::i18n::t;
use crate::theme::{
    ActivePalette, FONT_BUTTON, FONT_CAPTION, FONT_TITLE, Height, RADIUS, RADIUS_PANEL, mono,
};

const PILL: ButtonRounded = ButtonRounded::Size(px(999.));

/// A row or a card that Tab reaches and that Enter and Space press, like a
/// button. The mark is only there for who moves with the keyboard.
pub fn reachable(element: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let ring = BoxShadow::new(px(0.), px(0.), cx.palette().border_focus)
        .spread_radius(px(2.))
        .inset();
    element
        .tab_index(0)
        .focus_visible(move |style| style.shadow(vec![ring]))
}

/// Icons take three quarters of the size of their button.
const fn icon_size(size: f32) -> Size {
    Size::Size(px(size / 0.75))
}

/// Every button starts here. The library leaves the arrow of the system on it.
fn button(id: impl Into<ElementId>) -> Button {
    Button::new(id).cursor_pointer()
}

/// The one of the library, with a pointer that tells what cannot be pressed.
pub trait Disableable: Sized {
    fn disabled(self, disabled: bool) -> Self;
}

impl Disableable for Button {
    fn disabled(self, disabled: bool) -> Self {
        let button = gpui_component::Disableable::disabled(self, disabled);
        if disabled {
            button.cursor_not_allowed()
        } else {
            button
        }
    }
}

impl Disableable for Checkbox {
    fn disabled(self, disabled: bool) -> Self {
        let checkbox = gpui_component::Disableable::disabled(self, disabled);
        if disabled {
            checkbox.cursor_not_allowed()
        } else {
            checkbox
        }
    }
}

pub fn checkbox(id: impl Into<ElementId>) -> Checkbox {
    Checkbox::new(id).cursor_pointer()
}

fn labeled(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    text: f32,
    weight: FontWeight,
) -> Button {
    let label = label.into();
    button(id)
        .rounded(PILL)
        .font_family(FONT_BUTTON)
        .accessibility_label(label.clone())
        .child(div().text_size(px(text)).font_weight(weight).child(label))
}

/// The usual button.
pub fn pill(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    labeled(id, label, 12., FontWeight::MEDIUM)
        .with_size(icon_size(16.))
        .h(px(34.))
        .px(px(16.))
        .border_1()
}

/// The buttons of the bars at the top of the window.
pub fn bar_pill(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    bar_button(id, label, FontWeight::MEDIUM)
}

/// The ones of them that talk with a remote.
pub fn strong_bar_pill(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    bar_button(id, label, FontWeight::SEMIBOLD)
}

fn bar_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    weight: FontWeight,
) -> Button {
    labeled(id, label, 12., weight)
        .secondary()
        .with_size(icon_size(16.))
        .h(px(32.))
        .px(px(12.))
        .border_1()
}

/// The main action of a view.
pub fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    labeled(id, label, 12., FontWeight::SEMIBOLD)
        .primary()
        .with_size(icon_size(16.))
        .h(px(34.))
        .px(px(16.))
        .border_1()
}

pub fn danger(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    primary(id, label).danger()
}

/// Lower button for rows and panel headers.
pub fn small_pill(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    labeled(id, label, 11., FontWeight::MEDIUM)
        .with_size(icon_size(14.))
        .h(px(28.))
        .px(px(12.))
}

/// Round button with an icon. The label is its tooltip and its spoken name.
pub fn icon_button(
    id: impl Into<ElementId>,
    name: &'static str,
    label: impl Into<SharedString>,
) -> Button {
    let label = label.into();
    button(id)
        .icon(icon(name))
        .secondary()
        .border_1()
        .rounded(PILL)
        .with_size(icon_size(17.))
        .size(px(34.))
        .accessibility_label(label.clone())
        .tooltip(label)
}

pub fn small_icon_button(
    id: impl Into<ElementId>,
    name: &'static str,
    label: impl Into<SharedString>,
) -> Button {
    icon_button(id, name, label)
        .with_size(icon_size(14.))
        .size(px(26.))
}

/// Button that opens a menu with one choice for each option.
pub fn dropdown<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: Vec<(T, SharedString)>,
    selected: &T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    dropdown_with_reasons(
        id,
        options
            .into_iter()
            .map(|(value, label)| (value, label, None))
            .collect(),
        selected,
        on_change,
    )
}

/// Like [`dropdown`]. An option with a reason cannot be chosen, and shows it
/// under the pointer.
pub fn dropdown_with_reasons<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: Vec<(T, SharedString, Option<SharedString>)>,
    selected: &T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let selected = selected.clone();
    let label = options.iter().find(|(value, ..)| *value == selected);
    let label = label.map(|(_, label, _)| label.clone()).unwrap_or_default();
    button(id)
        .secondary()
        .rounded(PILL)
        .font_family(FONT_BUTTON)
        .h(px(34.))
        .w_full()
        .px(px(12.))
        .border_1()
        .accessibility_label(label.clone())
        .child(
            h_flex()
                .w_full()
                .justify_between()
                .gap(px(6.))
                .text_size(px(11.))
                .child(div().min_w_0().truncate().child(label))
                .child(icon("caret-down").size(px(12.)).flex_none()),
        )
        .dropdown_menu(move |menu, _, _| {
            let menu = menu.scrollable(true).max_h(px(320.));
            options.iter().fold(menu, |menu, (value, label, blocked)| {
                if let Some(reason) = blocked {
                    return menu.item(blocked_choice(label.clone(), reason.clone()));
                }
                let (on_change, chosen) = (on_change.clone(), value.clone());
                let entry = menu_choice(label.clone(), *value == selected);
                menu.item(
                    entry.on_click(move |_, window, cx| on_change(chosen.clone(), window, cx)),
                )
            })
        })
}

/// One button of a [`segmented`] row.
pub struct Segment<T> {
    value: T,
    label: SharedString,
    icon: Option<&'static str>,
    count: usize,
    hint: Option<SharedString>,
    disabled: bool,
}

impl<T> Segment<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
            icon: None,
            count: 0,
            hint: None,
            disabled: false,
        }
    }

    /// Says more under the pointer.
    pub fn hint(mut self, text: impl Into<SharedString>) -> Self {
        self.hint = Some(text.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        self.count = count;
        self
    }
}

/// Row of buttons where one is active. `height` is the one of the buttons.
pub fn segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    height: f32,
    options: impl IntoIterator<Item = Segment<T>>,
    active: T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Stateful<Div> {
    segments(id, height, false, options, active, on_change, cx)
}

/// Like [`segmented`], with the smaller text of the panels at the side.
pub fn small_segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: impl IntoIterator<Item = Segment<T>>,
    active: T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Stateful<Div> {
    segments(id, 26., true, options, active, on_change, cx)
}

fn segments<T: Copy + PartialEq + 'static>(
    id: &'static str,
    height: f32,
    small: bool,
    options: impl IntoIterator<Item = Segment<T>>,
    active: T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Stateful<Div> {
    let p = cx.palette();
    let buttons = options.into_iter().enumerate().map(|(index, option)| {
        let on_change = on_change.clone();
        let value = option.value;
        let selected = value == active;
        button((id, index))
            .ghost()
            // Shares the room when the control is as wide as its parent.
            .flex_grow(1.)
            .rounded(PILL)
            .h(px(height))
            .px(px(if small { 12. } else { 16. }))
            .when(selected, |this| {
                this.bg(p.surface_primary).shadow(p.shadow(Height::Low))
            })
            .disabled(option.disabled)
            .aria_selected(selected)
            .accessibility_label(option.label.clone())
            .disabled(option.disabled)
            .when_some(option.hint, |this, hint| this.tooltip(hint))
            .child(
                h_flex()
                    // The row over the workspace has less room.
                    .gap(px(if small || height > 26. { 8. } else { 6. }))
                    .text_size(px(if small { 11. } else { 12. }))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(match (option.disabled, selected) {
                        (true, _) => p.text_tertiary,
                        (false, true) => p.text_primary,
                        (false, false) => p.text_secondary,
                    })
                    .children(option.icon.map(|name| icon(name).size(px(16.))))
                    .child(option.label)
                    .when(option.count > 0, |this| {
                        this.child(counter(option.count, cx))
                    }),
            )
            .on_click(move |_, window, cx| on_change(value, window, cx))
    });
    h_flex()
        .id(id)
        .flex_none()
        .gap(px(2.))
        .p(px(3.))
        .rounded_full()
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .children(buttons)
}

pub fn counter(count: usize, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    h_flex()
        .flex_none()
        .justify_center()
        .h(px(18.))
        .min_w(px(18.))
        .px(px(5.))
        .rounded_full()
        .bg(p.primary_soft)
        .text_color(p.text_link)
        .text_size(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .child(count.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Success,
    Warning,
    Error,
    Info,
    /// References and the like.
    Branch,
    Signal,
}

impl Tone {
    /// Background and text.
    pub fn colors(self, cx: &App) -> (Hsla, Hsla) {
        let p = cx.palette();
        match self {
            Self::Neutral => (p.surface_tertiary, p.text_secondary),
            Self::Success => (p.success_soft, p.success_text),
            Self::Warning => (p.warning_soft, p.warning_text),
            Self::Error => (p.error_soft, p.error_text),
            Self::Info => (p.info_soft, p.info),
            Self::Branch => (p.primary_soft, p.text_link),
            Self::Signal => (p.signal_soft, p.signal_text),
        }
    }
}

pub fn badge(text: impl Into<SharedString>, tone: Tone, cx: &App) -> Div {
    let (background, color) = tone.colors(cx);
    div()
        .flex_none()
        .max_w(px(180.))
        .px(px(8.))
        .rounded_full()
        .bg(background)
        .text_color(color)
        .text_size(px(10.))
        .line_height(px(20.))
        .font_weight(FontWeight::MEDIUM)
        .truncate()
        .child(text.into())
}

/// A tooltip with a text that may not fit in its place.
pub fn hint(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |window, cx| gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

/// The line of 1.x around what has the focus of the keyboard, two points away
/// from it. `behind` is the color under the element.
pub fn outline(color: Hsla, behind: Hsla) -> Vec<BoxShadow> {
    let line = |color, spread| BoxShadow::new(px(0.), px(0.), color).spread_radius(px(spread));
    vec![line(color, 4.), line(behind, 2.)]
}

/// The soft line around a field where one writes.
fn halo(color: Hsla) -> Vec<BoxShadow> {
    let line = BoxShadow::new(px(0.), px(0.), color.opacity(0.18));
    vec![line.spread_radius(px(3.))]
}

/// A text that can be selected and copied.
pub fn selectable(text: impl Into<SharedString>) -> Label {
    Label::new(text).selectable(true)
}

/// Commits to push and to pull.
pub fn sync_badge(ahead: u32, behind: u32, cx: &App) -> Div {
    let p = *cx.palette();
    let part = |name: &'static str, count: u32| {
        h_flex()
            .h_full()
            .min_w(px(23.))
            .justify_center()
            .gap(px(2.))
            .px(px(4.))
            .child(icon(name).size(px(10.)))
            .child(count.to_string())
    };
    h_flex()
        .flex_none()
        .h(px(18.))
        .rounded_full()
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .text_color(p.signal)
        .font_family(crate::theme::mono(cx))
        .text_size(px(9.))
        .font_weight(FontWeight::SEMIBOLD)
        .when(ahead > 0, |this| this.child(part("arrow-up", ahead)))
        .when(ahead > 0 && behind > 0, |this| {
            this.child(div().w(px(1.)).h_full().bg(p.border_subtle))
        })
        .when(behind > 0, |this| this.child(part("arrow-down", behind)))
}

/// A rounded area of the window.
pub fn panel(cx: &App) -> Div {
    let p = cx.palette();
    v_flex()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .rounded(RADIUS_PANEL)
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_primary)
}

/// Paints what is behind a [`panel`] over its corners: it can cut its content
/// only along straight lines. It must be the last child.
pub fn panel_corners(cx: &App) -> impl IntoElement + use<> {
    let color = cx.palette().surface_shell;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let (radius, center) = (RADIUS_PANEL, bounds.center());
            for corner in [
                bounds.origin,
                bounds.top_right(),
                bounds.bottom_right(),
                bounds.bottom_left(),
            ] {
                let inside = |edge: Pixels, middle: Pixels| {
                    if edge < middle { radius } else { -radius }
                };
                let across = inside(corner.x, center.x);
                let down = inside(corner.y, center.y);
                let mut path = PathBuilder::fill();
                path.move_to(corner);
                path.line_to(point(corner.x + across, corner.y));
                path.arc_to(
                    point(radius, radius),
                    px(0.),
                    false,
                    (across > px(0.)) != (down > px(0.)),
                    point(corner.x, corner.y + down),
                );
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    // The border of the panel is outside of its content.
    .inset(px(-1.))
}

/// A group inside a panel.
pub fn card(cx: &App) -> Div {
    let p = cx.palette();
    v_flex()
        .p(px(16.))
        .gap(px(12.))
        .rounded(RADIUS)
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_primary)
}

/// Small caption over a title.
pub fn eyebrow(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(FONT_CAPTION)
        .text_size(px(10.))
        .line_height(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.palette().text_tertiary)
        .child(text.into())
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(FONT_TITLE)
        .text_size(px(16.))
        .line_height(px(23.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub fn title_block(
    caption: impl Into<SharedString>,
    title: impl Into<SharedString>,
    cx: &App,
) -> Div {
    v_flex()
        .min_w_0()
        .gap(px(1.))
        .child(eyebrow(caption, cx))
        .child(heading(title).truncate())
}

pub fn secondary_text(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_color(cx.palette().text_secondary)
        .line_height(relative(1.45))
        .child(text.into())
}

/// New content comes from a side while it appears; another name starts it again.
pub fn enter(id: impl Into<ElementId>, from: Point<Pixels>, content: Div) -> impl IntoElement {
    let motion = Animation::new(Duration::from_millis(280)).with_easing(gpui::ease_out_quint());
    content
        .relative()
        .with_animation(id, motion, move |content, part| {
            let left = from.x * (1. - part);
            let top = from.y * (1. - part);
            content.left(left).top(top).opacity(part)
        })
}

/// Code, hashes, branches and paths.
pub fn code(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(mono(cx))
        .text_size(px(12.))
        .child(text.into())
}

/// Shown where there is nothing to list.
pub fn empty_state(name: &'static str, text: impl Into<SharedString>, cx: &App) -> Div {
    let p = cx.palette();
    v_flex()
        .size_full()
        .min_h(px(90.))
        .items_center()
        .justify_center()
        .gap(px(10.))
        .p(px(20.))
        .text_color(p.text_tertiary)
        .child(icon(name).size(px(26.)))
        .child(div().max_w(px(380.)).text_center().child(text.into()))
}

pub fn spinner(cx: &App) -> impl IntoElement + use<> {
    gpui_component::spinner::Spinner::new()
        .icon(icon("circle-notch"))
        .color(cx.palette().text_tertiary)
}

/// A turning icon in the place of one of 14 points.
pub fn turning(color: Hsla) -> impl IntoElement {
    gpui_component::spinner::Spinner::new()
        .icon(icon("circle-notch"))
        .with_size(px(14.))
        .color(color)
}

/// Text next to a turning icon, for a running operation.
pub fn loading(text: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .size_full()
        .justify_center()
        .gap(px(8.))
        .p(px(20.))
        .text_color(cx.palette().text_tertiary)
        .child(spinner(cx))
        .child(text.into())
}

/// Round field to filter or search, with an icon in front.
pub fn search_field(
    state: &Entity<InputState>,
    name: &'static str,
    window: &Window,
    cx: &App,
) -> Div {
    let p = cx.palette();
    let focused = state.focus_handle(cx).contains_focused(window, cx);
    h_flex()
        .h(px(34.))
        .min_w_0()
        .pl(px(11.))
        .pr(px(4.))
        .rounded_full()
        .border_1()
        .map(|this| match focused {
            true => this
                .border_color(p.border_focus)
                .bg(p.surface_primary)
                .shadow(halo(p.border_focus)),
            false => this.border_color(p.border_default).bg(p.surface_input),
        })
        .child(
            icon(name)
                .size(px(14.))
                .flex_none()
                .text_color(p.text_tertiary),
        )
        .child(
            Input::new(state)
                .appearance(false)
                .small()
                .font_family(FONT_BUTTON)
                .text_size(px(11.))
                .cleanable(true),
        )
}

/// A switch that is on or off.
pub fn switch(id: impl Into<ElementId>, on: bool, label: SharedString, cx: &App) -> Stateful<Div> {
    let p = *cx.palette();
    reachable(h_flex().id(id), cx)
        .role(gpui::Role::Switch)
        .aria_label(label)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .flex_none()
        .w(px(40.))
        .h(px(24.))
        .px(px(3.))
        .rounded_full()
        .border_1()
        .border_color(p.border_default)
        .bg(if on {
            p.primary_soft
        } else {
            p.surface_tertiary
        })
        .when(on, |this| this.justify_end())
        .cursor_pointer()
        .hover(move |style| style.border_color(p.border_strong))
        .child(
            div()
                .size(px(16.))
                .rounded_full()
                .bg(if on { p.primary } else { p.text_tertiary }),
        )
}

/// The height of an input: its own `h` is only for the ones with many lines.
pub fn with_height(input: Input, height: f32) -> Input {
    Styled::h(input, px(height))
}

/// A message inside a view, with optional buttons.
pub fn notice(
    tone: Tone,
    name: &'static str,
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let (background, color) = tone.colors(cx);
    let text = text.into();
    h_flex()
        .flex_none()
        .items_start()
        .gap(px(10.))
        .px(px(14.))
        .py(px(10.))
        .rounded(RADIUS)
        .bg(background)
        .child(icon(name).size(px(18.)).text_color(color))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(title.into()),
                )
                .when(!text.is_empty(), |this| {
                    this.child(div().line_height(relative(1.45)).child(text))
                }),
        )
}

/// A row of a list that reacts to the pointer.
pub fn list_row(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    let p = *cx.palette();
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .rounded(px(8.))
        .cursor_pointer()
        .when(selected, |this| this.bg(p.primary_soft))
        .when(!selected, |this| {
            this.hover(move |style| style.bg(p.surface_hover))
        })
}

/// Labeled field of a form.
pub fn field(label: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .w_full()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.palette().text_secondary)
                .child(label.into()),
        )
        .child(control)
}

/// The room for the shadow around a message.
pub const TOAST_SPACE: Pixels = px(12.);

/// A short message at the top of the window. The next one takes its place, and
/// [`Tone::Info`] is for something that has just started.
pub fn toast(kind: Tone, text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    struct Toast;
    let text: SharedString = text.into();
    if text.is_empty() {
        return;
    }
    let milliseconds = match kind {
        Tone::Success => 2800,
        Tone::Warning => 4200,
        Tone::Error => 5200,
        _ => 2500,
    };
    let toast = Notification::new()
        .id::<Toast>()
        .placement(Anchor::TopCenter)
        .timeout(Some(std::time::Duration::from_millis(milliseconds)))
        .closable(false)
        .bg(gpui::transparent_black())
        .border_0()
        .shadow_none()
        .p_0()
        .content(move |_, _, cx| message(kind, text.clone(), cx));
    window.push_notification(toast, cx);
}

/// What [`toast`] shows.
fn message(kind: Tone, text: SharedString, cx: &mut Context<Notification>) -> AnyElement {
    let p = *cx.palette();
    let (back, color, sign) = match kind {
        Tone::Success => (
            p.success_soft,
            p.success_text,
            icon("check-circle").into_any_element(),
        ),
        Tone::Warning => (
            p.warning_soft,
            p.warning_text,
            icon("warning").into_any_element(),
        ),
        Tone::Error => (
            p.error_soft,
            p.error_text,
            icon("x-circle").into_any_element(),
        ),
        _ => (
            p.info_soft,
            p.info,
            gpui_component::spinner::Spinner::new()
                .icon(icon("circle-notch"))
                .with_size(px(13.))
                .color(p.info)
                .into_any_element(),
        ),
    };
    let full = text.clone();
    // What Git writes on several lines takes two here.
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let pill = h_flex()
        .max_w(px(360.))
        .min_h(px(34.))
        .py(px(2.))
        .pl(px(12.))
        .pr(px(2.))
        .gap(px(8.))
        .rounded(px(18.))
        .border_1()
        .border_color(p.border_default)
        .bg(p.surface_primary)
        .shadow(p.shadow(Height::Middle))
        .child(
            h_flex()
                .flex_none()
                .size(px(22.))
                .justify_center()
                .rounded_full()
                .bg(back)
                .text_color(color)
                .text_size(px(13.))
                .child(sign),
        )
        .child(
            div()
                .id("message")
                .flex_1()
                .min_w_0()
                .line_clamp(2)
                .text_size(px(12.))
                .line_height(relative(1.35))
                .text_color(p.text_primary)
                .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                .child(text),
        )
        .child(
            icon_button("dismiss", "x", t("common.close"))
                .ghost()
                .border_0()
                .with_size(icon_size(13.))
                .size(px(28.))
                .on_click(cx.listener(|toast, _, window, cx| toast.dismiss(window, cx))),
        );
    // The library cuts what is around it, also the shadow.
    h_flex()
        .p(TOAST_SPACE)
        .w_full()
        .justify_center()
        .child(pill)
        .into_any_element()
}

pub fn toast_error(error: &gittree_core::Error, window: &mut Window, cx: &mut App) {
    log::warn!("{error}");
    toast(Tone::Error, crate::format::error_text(error), window, cx);
}

/// For the button that Enter presses in a dialog about to open.
pub fn first_focus(window: &mut Window, cx: &mut App) -> FocusHandle {
    let focus = cx.focus_handle();
    let wanted = focus.clone();
    window.defer(cx, move |window, cx| wanted.focus(window, cx));
    focus
}

/// Asks before an operation.
pub struct Question {
    pub title: SharedString,
    pub message: SharedString,
    pub action: SharedString,
    pub danger: bool,
}

impl Question {
    pub fn ask(
        self,
        window: &mut Window,
        cx: &mut App,
        on_yes: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        let on_yes = std::rc::Rc::new(std::cell::Cell::new(Some(on_yes)));
        let focus = first_focus(window, cx);
        window.open_dialog(cx, move |dialog, _, cx| {
            let confirm = {
                let on_yes = on_yes.clone();
                std::rc::Rc::new(move |window: &mut Window, cx: &mut App| {
                    if let Some(on_yes) = on_yes.take() {
                        window.defer(cx, on_yes);
                    }
                })
            };
            let button = if self.danger { danger } else { primary };
            let button = button("confirm", self.action.clone())
                .track_focus(&focus)
                .on_click({
                    let confirm = confirm.clone();
                    move |_, window, cx| {
                        window.close_dialog(cx);
                        confirm(window, cx);
                    }
                });
            dialog
                .w(px(480.))
                .centered()
                .p(px(24.))
                .gap(px(8.))
                .rounded(px(20.))
                .close_button(false)
                .title(heading(self.title.clone()))
                .on_ok(move |_, window, cx| {
                    confirm(window, cx);
                    true
                })
                .child(
                    div()
                        .line_height(relative(1.6))
                        .text_color(cx.palette().text_secondary)
                        .child(self.message.clone()),
                )
                .footer(
                    h_flex()
                        .pt(px(12.))
                        .gap(px(8.))
                        .justify_end()
                        .child(
                            pill("cancel", t("common.cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(button),
                )
        });
    }
}

/// Dialog with free content and a close button.
pub fn show_dialog(
    caption: Option<SharedString>,
    title: impl Into<SharedString>,
    width: f32,
    window: &mut Window,
    cx: &mut App,
    content: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
) {
    let title = title.into();
    window.open_dialog(cx, move |dialog, window, cx| {
        framed(dialog, width, caption.clone(), title.clone(), cx).child(content(window, cx))
    });
}

/// The frame of every dialog: caption, title and a button to close it.
pub fn framed(
    dialog: Dialog,
    width: f32,
    caption: Option<SharedString>,
    title: SharedString,
    cx: &App,
) -> Dialog {
    dialog
        .w(px(width))
        .centered()
        .p(px(24.))
        .gap(px(16.))
        .rounded(px(20.))
        .close_button(false)
        // Enter in a text field would close it, with what was written.
        .on_ok(|_, _, _| false)
        .overlay_closable(!waiting(cx))
        .keyboard(!waiting(cx))
        .title(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(12.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .children(caption.map(|text| eyebrow(text.to_uppercase(), cx)))
                        .child(heading(title)),
                )
                .child(
                    icon_button("dialog-close", "x", t("common.close"))
                        .disabled(waiting(cx))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
        )
}

/// Dialog around a view that keeps its own state.
pub fn show_view<V: Render>(
    caption: Option<SharedString>,
    title: impl Into<SharedString>,
    width: f32,
    view: Entity<V>,
    window: &mut Window,
    cx: &mut App,
) {
    show_dialog(caption, title, width, window, cx, move |_, _| {
        view.clone().into_any_element()
    });
}

pub fn caret(open: bool) -> Icon {
    icon(if open { "caret-down" } else { "caret-right" }).size(px(12.))
}

pub type Menu = PopupMenu;
