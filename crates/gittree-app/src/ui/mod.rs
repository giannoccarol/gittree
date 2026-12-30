//! Building blocks shared by the views.

pub mod attempt;
mod button;
mod check;
mod dialog;
mod fit;
mod form;
mod grip;
mod menu;
pub mod motion;
mod moving;
mod picker;
mod scroll;
mod toast;
mod translated;

pub use button::Button;
pub use check::Check;
pub use dialog::{
    FRAME, Question, buttons, dialog_frame, first_focus, framed, ground, page_head, show_view,
    show_wide, topic, wide_foot, wide_frame, wide_head, window_title,
};
pub use fit::fit;
pub use form::{Form, Values};
pub use grip::{GRIP_CENTER, Grip, grip, stretching};
pub use menu::{
    Align, ContextMenu, Entry, Menu, Panel as MenuPanel, bind_keys, close_menu, danger_item,
    menu_item, menu_open, menu_words, noted_item,
};
use menu::{choice, menu_layer};
pub use moving::{Caret, Counter, Reacting, caret, reacting};
use moving::{Choices, Knob};
pub use picker::{Picker, branch_picker, picker_value};
pub use scroll::SmoothScroll;
pub use toast::toast;
use toast::toast_layer;
pub use translated::Translated;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, App, BoxShadow, Context, Div, ElementId, Entity, FocusHandle,
    Focusable, FontWeight, Global, Hsla, PathBuilder, Pixels, Point, SharedString, Stateful,
    Window, WindowId, canvas, div, point, px, relative,
};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputState, Textarea, TextareaState};
use gpui_component::label::Label;
use gpui_component::select::Select;
use gpui_component::{ElementExt, Sizable, h_flex, v_flex};

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use crate::assets::icon;
use crate::theme::{
    ActivePalette, FONT_BUTTON, FONT_CAPTION, FONT_TITLE, RADIUS, RADIUS_PANEL, RADIUS_SMALL, mono,
};

/// Something that every window has one of.
struct OfWindows<T>(HashMap<WindowId, Entity<T>>);

impl<T: 'static> Global for OfWindows<T> {}

fn of_window<T: 'static>(
    window: &Window,
    cx: &mut App,
    make: impl FnOnce(&mut Context<T>) -> T,
) -> Entity<T> {
    let id = window.window_handle().window_id();
    let known = cx.try_global::<OfWindows<T>>();
    if let Some(it) = known.and_then(|known| known.0.get(&id)) {
        return it.clone();
    }
    let open: Vec<_> = cx.windows().iter().map(|it| it.window_id()).collect();
    let mut all = match cx.has_global::<OfWindows<T>>() {
        true => cx.remove_global::<OfWindows<T>>().0,
        false => HashMap::new(),
    };
    all.retain(|id, _| open.contains(id));
    let new = cx.new(make);
    all.insert(id, new.clone());
    cx.set_global(OfWindows(all));
    new
}

/// What goes over everything else in a window: its menus and its messages.
pub fn top_layers(window: &Window, cx: &mut App) -> impl IntoElement + use<> {
    div()
        .absolute()
        .inset_0()
        .child(menu_layer(window, cx))
        .child(toast_layer(window, cx))
}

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

/// The one of the library, with a pointer that tells what cannot be pressed.
pub trait Disableable: Sized {
    fn disabled(self, disabled: bool) -> Self;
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
    Button::new(id)
        .accessibility_label(label.clone())
        .child(div().text_size(px(text)).font_weight(weight).child(label))
}

/// The usual button.
pub fn pill(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    labeled(id, label, 12., FontWeight::MEDIUM)
        .h(px(34.))
        .px(px(16.))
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
        .h(px(32.))
        .px(px(12.))
}

/// The main action of a view.
pub fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    labeled(id, label, 12., FontWeight::SEMIBOLD)
        .primary()
        .h(px(34.))
        .px(px(16.))
}

pub fn danger(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    labeled(id, label, 12., FontWeight::MEDIUM)
        .danger()
        .h(px(34.))
        .px(px(16.))
}

/// Lower button for rows and panel headers.
pub fn small_pill(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    labeled(id, label, 11., FontWeight::MEDIUM)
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
    Button::new(id)
        .icon(icon(name))
        .round()
        .icon_size(px(17.))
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
        .icon_size(px(14.))
        .size(px(26.))
}

/// A low button with only an icon, next to the ones with words.
pub fn icon_pill(
    id: impl Into<ElementId>,
    name: &'static str,
    label: impl Into<SharedString>,
) -> Button {
    let label = label.into();
    Button::new(id)
        .icon(icon(name))
        .h(px(28.))
        .w(px(34.))
        .accessibility_label(label.clone())
        .tooltip(label)
}

/// A low button that stays lit when it is chosen: a filter, or a file.
pub fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    cx: &App,
) -> Button {
    let p = cx.palette();
    small_pill(id, label)
        .h(px(26.))
        .font_weight(FontWeight::NORMAL)
        .aria_selected(active)
        .map(|this| match active {
            true => this
                .bg(p.primary_soft)
                .border_color(p.border_strong)
                .text_color(p.text_link),
            false => this
                .bg(p.surface_secondary)
                .border_color(p.border_subtle)
                .text_color(p.text_secondary),
        })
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
    let button = Button::new(id)
        .secondary()
        .h(px(34.))
        .px(px(12.))
        .text_size(px(11.));
    choosing(button, options, selected, on_change)
}

/// Like [`dropdown`], lower and squarer: what a list shows.
pub fn filter_dropdown<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: Vec<(T, SharedString)>,
    selected: &T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> impl IntoElement {
    let p = cx.palette();
    let button = Button::new(id)
        .h(px(34.))
        .pl(px(8.))
        .pr(px(4.))
        .rounded(RADIUS_SMALL)
        .bg(p.surface_input)
        .border_color(p.border_default)
        .text_color(p.text_secondary)
        .text_size(px(12.5));
    let options = options
        .into_iter()
        .map(|(value, label)| (value, label, None));
    choosing(button, options.collect(), selected, on_change)
}

/// Like [`dropdown_with_reasons`], among the fields of a form.
pub fn field_dropdown<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    shape: (f32, Pixels, f32),
    options: Vec<(T, SharedString, Option<SharedString>)>,
    selected: &T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> impl IntoElement {
    let p = cx.palette();
    let (height, radius, text) = shape;
    let button = Button::new(id)
        .h(px(height))
        .pl(px(16.))
        .pr(px(2.))
        .rounded(radius)
        .bg(p.surface_input)
        .text_color(p.text_primary)
        .text_size(px(text));
    choosing(button, options, selected, on_change)
}

fn choosing<T: Clone + PartialEq + 'static>(
    button: Button,
    options: Vec<(T, SharedString, Option<SharedString>)>,
    selected: &T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let selected = selected.clone();
    let label = options.iter().find(|(value, ..)| *value == selected);
    let label = label.map(|(_, label, _)| label.clone()).unwrap_or_default();
    let width = Rc::new(Cell::new(px(0.)));
    let seen = width.clone();
    button
        .flat()
        .w_full()
        .accessibility_label(label.clone())
        .child(div().flex_1().min_w_0().truncate().child(label))
        .dropdown_caret(true)
        .opens(Align::Left, move |menu, _, _| {
            let menu = menu.words().min_width(width.get()).max_height(320.);
            options.iter().fold(menu, |menu, (value, label, blocked)| {
                let (on_change, wanted) = (on_change.clone(), value.clone());
                let entry = choice(label.clone(), blocked.clone(), move |window, cx| {
                    on_change(wanted.clone(), window, cx);
                });
                menu.item(entry.chosen(*value == selected))
            })
        })
        .w_full()
        .on_prepaint(move |bounds, _, _| seen.set(bounds.size.width))
}

/// One button of a [`segmented`] row.
pub struct Segment<T> {
    value: T,
    label: SharedString,
    icon: Option<&'static str>,
    count: usize,
    hint: Option<SharedString>,
    disabled: bool,
    gap: f32,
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
            gap: 8.,
        }
    }

    /// Brings the icon nearer to the words.
    pub fn tight(mut self) -> Self {
        self.gap = 6.;
        self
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
    segments(id, height, Parts::Plain, options, active, on_change, cx)
}

/// Like [`segmented`], where all parts are as wide as the others.
pub fn even_segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    height: f32,
    options: impl IntoIterator<Item = Segment<T>>,
    active: T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Stateful<Div> {
    segments(id, height, Parts::Even, options, active, on_change, cx)
}

/// Like [`segmented`], with the smaller text of the panels at the side.
pub fn small_segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: impl IntoIterator<Item = Segment<T>>,
    active: T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Stateful<Div> {
    segments(id, 26., Parts::Small, options, active, on_change, cx)
}

#[derive(Clone, Copy, PartialEq)]
enum Parts {
    Plain,
    /// With the smaller text of the panels at the side.
    Small,
    /// As wide as each other.
    Even,
}

fn segments<T: Copy + PartialEq + 'static>(
    id: &'static str,
    height: f32,
    parts: Parts,
    options: impl IntoIterator<Item = Segment<T>>,
    active: T,
    on_change: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Stateful<Div> {
    let p = cx.palette();
    let small = parts == Parts::Small;
    let mut chosen = None;
    let buttons = options.into_iter().enumerate().map(|(index, option)| {
        let on_change = on_change.clone();
        let value = option.value;
        let selected = value == active;
        if selected {
            chosen = Some(index);
        }
        Button::new((id, index))
            .ghost()
            .w_full()
            .h(px(height))
            .px(px(match parts {
                Parts::Plain => 16.,
                Parts::Small => 12.,
                // They share the whole room: this is only for a narrow one.
                Parts::Even => 8.,
            }))
            .gap(px(option.gap))
            .chosen(selected)
            .when(selected, |this| this.text_color(p.text_primary))
            .disabled(option.disabled)
            .aria_selected(selected)
            .accessibility_label(option.label.clone())
            .when_some(option.hint, |this, hint| this.tooltip(hint))
            .when_some(option.icon, |this, name| this.icon(icon(name)))
            .text_size(px(if small { 11. } else { 12. }))
            .font_weight(FontWeight::MEDIUM)
            .child(option.label)
            .when(option.count > 0, |this| {
                this.child(counter(option.count, cx))
            })
            .on_click(move |_, window, cx| on_change(value, window, cx))
    });
    let buttons = buttons.collect();
    h_flex()
        .id(id)
        .flex_none()
        .p(px(3.))
        .rounded_full()
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .child(Choices {
            chosen,
            even: parts == Parts::Even,
            buttons,
        })
}

pub fn counter(count: usize, _: &App) -> Counter {
    Counter(count)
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
pub fn outline_shadow(color: Hsla, behind: Hsla) -> Vec<BoxShadow> {
    let line = |color, spread| BoxShadow::new(px(0.), px(0.), color).spread_radius(px(spread));
    vec![line(color, 4.), line(behind, 2.)]
}

/// The soft line around a field where one writes.
fn halo(color: Hsla) -> Vec<BoxShadow> {
    let line = BoxShadow::new(px(0.), px(0.), color.opacity(0.18));
    vec![line.spread_radius(px(3.))]
}

/// Goes over a field that has the focus, for its line a little further out. The
/// parent is relative and as large as the field.
pub fn outline(radius: Pixels, cx: &App) -> Div {
    div()
        .absolute()
        .inset(px(-4.))
        .rounded(radius + px(4.))
        .border_2()
        .border_color(cx.palette().border_focus)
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
    corners(RADIUS_PANEL, cx.palette().surface_shell)
}

/// Goes over the content of a box with a border. `behind` is the color around
/// the box.
pub fn corners(radius: Pixels, behind: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let center = bounds.center();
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
                    window.paint_path(path, behind);
                }
            }
        },
    )
    .absolute()
    // The border of the box is outside of its content.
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
    enter_in(motion::NORMAL, id, from, content)
}

/// [`enter`], for what takes another time.
pub fn enter_in(
    time: Duration,
    id: impl Into<ElementId>,
    from: Point<Pixels>,
    content: Div,
) -> impl IntoElement {
    enter_after(Duration::ZERO, time, id, from, content)
}

/// [`enter_in`], for the items that come one after the other.
pub fn enter_after(
    wait: Duration,
    time: Duration,
    id: impl Into<ElementId>,
    from: Point<Pixels>,
    content: Div,
) -> impl IntoElement {
    let whole = wait + time;
    let start = wait.div_duration_f32(whole);
    let motion = Animation::new(whole).with_easing(move |passed| {
        motion::Curve::Settle.at(((passed - start) / (1. - start)).clamp(0., 1.))
    });
    content
        .relative()
        .with_animation(id, motion, move |content, part| {
            let left = from.x * (1. - part);
            let top = from.y * (1. - part);
            content.left(left).top(top).opacity(part)
        })
}

/// New content appears where it is.
pub fn fade_in(time: Duration, id: impl Into<ElementId>, content: Div) -> impl IntoElement {
    let motion = Animation::new(time).with_easing(|passed| motion::Curve::Smooth.at(passed));
    content.with_animation(id, motion, |content, part| content.opacity(part))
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
    /// How often its sign goes pale and comes back. Then it rests, because the
    /// window would be drawn all the time.
    const PULSES: u32 = 3;
    let p = cx.palette();
    let pulses = Animation::new(Duration::from_millis(2400) * PULSES);
    let sign = icon(name).size(px(28.)).text_color(p.border_strong);
    let sign = div()
        .child(sign)
        .with_animation("sign", pulses, |sign, passed| {
            let turn = passed * PULSES as f32 * std::f32::consts::PI;
            sign.opacity(1. - 0.4 * turn.sin().powi(2))
        });
    let content = v_flex()
        .size_full()
        .min_h(px(160.))
        .items_center()
        .justify_center()
        .gap(px(8.))
        .p(px(32.))
        .text_size(px(12.))
        .line_height(relative(1.45))
        .text_color(p.text_tertiary)
        .child(sign)
        .child(div().max_w(px(380.)).text_center().child(text.into()));
    let below = point(px(0.), px(12.));
    div()
        .size_full()
        .child(enter_in(motion::SLOW, name, below, content))
}

pub fn spinner(cx: &App) -> impl IntoElement + use<> {
    gpui_component::spinner::Spinner::new()
        .icon(icon("circle-notch"))
        .color(cx.palette().text_tertiary)
}

/// A turning icon in the place of one of 14 points.
pub fn turning(color: Hsla) -> impl IntoElement {
    turning_of(px(14.), color)
}

/// A whole turn takes 0.8 seconds.
pub fn turning_of(size: Pixels, color: Hsla) -> impl IntoElement {
    icon("circle-notch")
        .size(size)
        .flex_none()
        .text_color(color)
        .with_animation(
            "turning",
            Animation::new(Duration::from_millis(800)).repeat(),
            |icon, passed| icon.rotate(gpui::percentage(passed)),
        )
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

/// A capsule to filter a list of a window. Its edge stays as it is.
pub fn filter_field(state: &Entity<InputState>, height: f32, cx: &App) -> Div {
    let p = cx.palette();
    h_flex()
        .h(px(height))
        .min_w_0()
        .px(px(12.))
        .gap(px(8.))
        .rounded_full()
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .child(icon("magnifying-glass").size(px(13.)).flex_none())
        .child(
            with_height(Input::new(state), height - 2.)
                .appearance(false)
                .px_0()
                .text_size(px(13.))
                .cleanable(true),
        )
}

/// A switch that is on or off.
pub fn switch(id: impl Into<ElementId>, on: bool, label: SharedString, cx: &App) -> Stateful<Div> {
    let toggled = match on {
        true => gpui::Toggled::True,
        false => gpui::Toggled::False,
    };
    reachable(div().id(id), cx)
        .role(gpui::Role::Switch)
        .aria_label(label)
        .aria_toggled(toggled)
        .flex_none()
        .rounded_full()
        .cursor_pointer()
        .child(Knob(on))
}

/// The height of an input: its own `h` is only for the ones with many lines.
pub fn with_height(input: Input, height: f32) -> Input {
    Styled::h(input, px(height)).font_family(FONT_BUTTON)
}

/// A text field of a window. With the keyboard its edge takes the color
/// `focus`; without one, [`ringed`] shows it.
pub fn text_field(
    state: &Entity<InputState>,
    height: f32,
    focus: Option<Hsla>,
    window: &Window,
    cx: &App,
) -> Input {
    let p = cx.palette();
    let focused = state.focus_handle(cx).contains_focused(window, cx);
    with_height(Input::new(state), height)
        .focus_bordered(false)
        .px(px(12.))
        .rounded(RADIUS_SMALL)
        .bg(p.surface_input)
        .text_size(px(12.))
        .border_color(focus.filter(|_| focused).unwrap_or(p.border_default))
}

/// Like [`text_field`], with many lines.
pub fn text_area(
    state: &Entity<TextareaState>,
    height: f32,
    focus: Option<Hsla>,
    window: &Window,
    cx: &App,
) -> Textarea {
    let p = cx.palette();
    let focused = state.focus_handle(cx).contains_focused(window, cx);
    Textarea::new(state)
        .h(px(height))
        // The border of the library changes with the keyboard.
        .bordered(false)
        .border_1()
        // The editor has room of its own, but less than 1.x.
        .px(px(2.))
        .py(px(4.))
        .rounded(RADIUS_SMALL)
        .bg(p.surface_input)
        .font_family(FONT_BUTTON)
        .text_size(px(12.))
        .border_color(focus.filter(|_| focused).unwrap_or(p.border_default))
}

/// Room for a field, with a line around it while it has the keyboard.
pub fn ringed(
    field: impl IntoElement,
    radius: Pixels,
    focus: &FocusHandle,
    window: &Window,
    cx: &App,
) -> Div {
    let focused = focus.contains_focused(window, cx);
    div()
        .relative()
        .w_full()
        .child(field)
        .when(focused, |this| this.child(outline(radius, cx)))
}

/// Choice from a long list, among the fields of a form.
pub fn picker_field(
    picker: &Picker,
    label: impl Into<SharedString>,
    radius: Pixels,
    window: &Window,
    cx: &App,
) -> Div {
    let p = cx.palette();
    let select = Select::new(picker)
        .appearance(false)
        // The library draws it in its own color.
        .icon(gpui_component::Icon::empty())
        .accessibility_label(label)
        .h(px(36.))
        .pl(px(16.))
        .pr(px(6.))
        .font_family(FONT_BUTTON)
        .text_size(px(13.33));
    let field = div()
        .rounded(radius)
        .border_1()
        .border_color(p.border_default)
        .bg(p.surface_input)
        .child(select)
        .child(
            h_flex()
                .absolute()
                .right(px(3.))
                .top_0()
                .bottom_0()
                .child(icon("caret-down").size(px(12.))),
        );
    ringed(field, radius, &picker.focus_handle(cx), window, cx)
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
        .gap(px(8.))
        .child(
            div()
                .text_size(px(12.))
                .text_color(cx.palette().text_secondary)
                .child(label.into()),
        )
        .child(control)
}

pub fn toast_error(error: &gittree_core::Error, window: &mut Window, cx: &mut App) {
    log::warn!("{error}");
    toast(Tone::Error, crate::format::error_text(error), window, cx);
}
