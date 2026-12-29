//! The menus, with the sizes and the movements of GitTree 1.x. The ones of the
//! library take their sizes from the text and cannot move.
//!
//! A window has at most one open menu. It is drawn by the [`Layer`] of the
//! window, over everything else, so it stays also when the row that opened it
//! is drawn again.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Anchor, App, Bounds, Context, Div, Entity, FocusHandle, Focusable, Global, KeyBinding,
    MouseButton, Pixels, Point, Role, ScrollHandle, SharedString, Subscription, Task, WeakEntity,
    Window, WindowId, actions, anchored, deferred, div, point, px,
};
use gpui_base::TOP_PRIORITY;
use gpui_component::menu::ShowContextMenu;
use gpui_component::{ElementExt, h_flex, v_flex};

use super::motion::{self, Curve, Glide};
use super::{Button, hint};
use crate::assets::icon;
use crate::theme::{ActivePalette, FONT, FONT_BUTTON, Height, RADIUS, RADIUS_SMALL};

actions!(
    menu,
    [Next, Previous, First, Last, Enter, Leave, Choose, Close]
);

const CONTEXT: &str = "GitTreeMenu";
/// What the menu leaves free at the edges of the window.
const MARGIN: f32 = 8.;
const ROW: Pixels = px(34.);
/// How long the pointer may cross another row on its way to a submenu.
const CROSSING: Duration = Duration::from_millis(140);

pub fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", Next, context),
        KeyBinding::new("up", Previous, context),
        KeyBinding::new("home", First, context),
        KeyBinding::new("end", Last, context),
        KeyBinding::new("right", Enter, context),
        KeyBinding::new("left", Leave, context),
        KeyBinding::new("enter", Choose, context),
        KeyBinding::new("space", Choose, context),
        KeyBinding::new("escape", Close, context),
        KeyBinding::new("tab", Close, context),
    ]);
}

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

enum Does {
    Nothing,
    Act(Action),
    Open(Rc<Menu>),
}

/// A row of a menu.
pub struct Entry {
    icon: Option<&'static str>,
    label: SharedString,
    /// What the row says under the pointer.
    note: Option<SharedString>,
    disabled: bool,
    danger: bool,
    chosen: bool,
    does: Does,
}

impl Entry {
    fn new(label: impl Into<SharedString>) -> Self {
        Self {
            icon: None,
            label: label.into(),
            note: None,
            disabled: false,
            danger: false,
            chosen: false,
            does: Does::Nothing,
        }
    }

    fn acts(mut self, act: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.does = Does::Act(Rc::new(act));
        self
    }

    /// Cannot be chosen when there is a reason, which it shows.
    fn blocked(mut self, reason: Option<SharedString>) -> Self {
        self.disabled = reason.is_some();
        self.note = reason;
        self
    }

    fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
        self
    }

    /// The values of a choice have a mark on the current one.
    pub(super) fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }
}

/// An entry of a menu. A disabled one explains why under the pointer.
pub fn menu_item(
    name: &'static str,
    label: impl Into<SharedString>,
    blocked: Option<SharedString>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Entry {
    Entry::new(label).icon(name).blocked(blocked).acts(on_click)
}

/// An entry that can be chosen, with a note under the pointer.
pub fn noted_item(
    name: &'static str,
    label: impl Into<SharedString>,
    note: Option<SharedString>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Entry {
    let mut entry = menu_item(name, label, None, on_click);
    entry.note = note;
    entry
}

/// An entry without an icon.
pub fn menu_words(
    label: impl Into<SharedString>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Entry {
    Entry::new(label).acts(on_click)
}

/// An entry that throws something away.
pub fn danger_item(
    name: &'static str,
    label: impl Into<SharedString>,
    blocked: Option<SharedString>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Entry {
    let mut entry = menu_item(name, label, blocked, on_click);
    entry.danger = true;
    entry
}

/// A value of a choice.
pub(super) fn choice(
    label: impl Into<SharedString>,
    blocked: Option<SharedString>,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Entry {
    Entry::new(label).blocked(blocked).acts(on_click)
}

enum Line {
    Entry(Entry),
    Separator,
}

/// The measures of 1.x differ from menu to menu.
#[derive(Clone, Copy, PartialEq)]
enum Style {
    /// Of a branch and of a commit.
    Context,
    /// Under a small button.
    Small,
    /// Words to choose from.
    Words,
}

/// What a menu holds.
pub struct Menu {
    lines: Vec<Line>,
    style: Style,
    width: Option<Pixels>,
    min_width: Pixels,
    max_height: Pixels,
    /// Whether the keys are on the first entry from the start.
    picks: bool,
}

impl Default for Menu {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            style: Style::Context,
            width: None,
            min_width: px(180.),
            max_height: Pixels::MAX,
            picks: false,
        }
    }
}

impl FluentBuilder for Menu {}

impl Menu {
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(px(width));
        self
    }

    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_width = width;
        self
    }

    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = px(height);
        self
    }

    /// Starts from the first entry, for who uses the keys.
    pub fn picked(mut self) -> Self {
        self.picks = true;
        self
    }

    pub fn small(mut self) -> Self {
        self.style = Style::Small;
        self
    }

    pub fn words(mut self) -> Self {
        self.style = Style::Words;
        self
    }

    pub fn item(mut self, entry: Entry) -> Self {
        self.lines.push(Line::Entry(entry));
        self
    }

    pub fn separator(mut self) -> Self {
        self.lines.push(Line::Separator);
        self
    }

    /// An entry that opens another menu at its side.
    pub fn submenu(self, name: &'static str, label: impl Into<SharedString>, menu: Self) -> Self {
        let mut entry = Entry::new(label).icon(name);
        entry.does = Does::Open(Rc::new(menu));
        self.item(entry)
    }

    fn entry(&self, index: usize) -> Option<&Entry> {
        match self.lines.get(index)? {
            Line::Entry(entry) => Some(entry),
            Line::Separator => None,
        }
    }

    fn can_choose(&self, index: usize) -> bool {
        self.entry(index).is_some_and(|entry| !entry.disabled)
    }

    /// The next entry that can be chosen, around the end.
    fn step(&self, from: Option<usize>, down: bool) -> Option<usize> {
        let count = self.lines.len();
        let start = match (from, down) {
            (Some(from), _) => from,
            (None, true) => count.checked_sub(1)?,
            (None, false) => 0,
        };
        (1..=count)
            .map(|step| {
                let step = if down { step } else { count - step % count };
                (start + step) % count
            })
            .find(|index| self.can_choose(*index))
    }
}

/// A menu on the screen, or the one at the side of another.
pub struct Panel {
    menu: Rc<Menu>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The row under the pointer, and the one the keys are on.
    over: Option<usize>,
    chosen: Option<usize>,
    shown: Glide,
    /// Closed: it only fades.
    gone: bool,
    side: Option<Side>,
    parent: Option<WeakEntity<Self>>,
    /// Waits for the pointer to cross another row.
    crossing: Option<Task<()>>,
    row: Rc<Cell<Bounds<Pixels>>>,
}

struct Side {
    row: usize,
    panel: Entity<Panel>,
}

impl Panel {
    fn new(parent: Option<WeakEntity<Self>>, cx: &mut Context<Self>) -> Self {
        let mut shown = Glide::still(0.);
        shown.aim(1., motion::FAST, Curve::Spring, cx);
        Self {
            menu: Rc::default(),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            over: None,
            chosen: None,
            shown,
            gone: false,
            side: None,
            parent,
            crossing: None,
            row: Rc::default(),
        }
    }

    fn fill(&mut self, menu: Rc<Menu>, pick: bool) {
        self.menu = menu;
        if self.chosen.is_none() {
            let current = self.menu.lines.iter().position(
                |line| matches!(line, Line::Entry(entry) if entry.chosen && !entry.disabled),
            );
            let first = || self.menu.step(None, true).filter(|_| pick);
            self.chosen = current.or_else(first);
        }
    }

    /// Other entries in the place of these, which are the same in number.
    pub fn replace(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.fill(Rc::new(menu), false);
        cx.notify();
    }

    fn go(&mut self, to: Option<usize>, cx: &mut Context<Self>) {
        self.over = None;
        self.chosen = to.or(self.chosen);
        if let Some(chosen) = self.chosen {
            self.scroll.scroll_to_item(chosen);
        }
        cx.notify();
    }

    fn close_side(&mut self) {
        self.side = None;
        self.crossing = None;
    }

    fn open_side(&mut self, row: usize, keys: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.crossing = None;
        if self.side.as_ref().is_some_and(|side| side.row == row) {
            if let (true, Some(side)) = (keys, &self.side) {
                side.panel.update(cx, |panel, cx| {
                    let first = panel.menu.step(None, true);
                    panel.go(first, cx);
                    panel.focus.focus(window, cx);
                });
            }
            return;
        }
        let Some(Does::Open(menu)) = self.menu.entry(row).map(|entry| &entry.does) else {
            return;
        };
        let (menu, parent) = (menu.clone(), cx.weak_entity());
        let panel = cx.new(|cx| {
            let mut panel = Self::new(Some(parent), cx);
            panel.fill(menu, keys);
            panel
        });
        if keys {
            panel.focus_handle(cx).focus(window, cx);
        }
        self.side = Some(Side { row, panel });
        cx.notify();
    }

    fn point(&mut self, row: usize, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !on {
            if self.over == Some(row) {
                self.over = None;
                self.chosen = self.side.as_ref().map(|side| side.row);
                cx.notify();
            }
            return;
        }
        self.over = Some(row);
        if self.menu.can_choose(row) {
            self.chosen = Some(row);
        }
        self.focus.focus(window, cx);
        let opens = |entry: &Entry| matches!(entry.does, Does::Open(_));
        let opens = self.menu.entry(row).is_some_and(opens);
        match &self.side {
            Some(side) if side.row == row => self.crossing = None,
            // The pointer may only cross this row to reach the open one.
            Some(_) => {
                self.crossing = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(CROSSING).await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.over != Some(row) {
                            return;
                        }
                        this.close_side();
                        if opens {
                            this.open_side(row, false, window, cx);
                        }
                        cx.notify();
                    });
                }));
            }
            None if opens => self.open_side(row, false, window, cx),
            None => {}
        }
        cx.notify();
    }

    fn choose(&mut self, row: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = row.filter(|row| self.menu.can_choose(*row)) else {
            return;
        };
        match self.menu.entry(row).map(|entry| &entry.does) {
            Some(Does::Act(act)) => {
                let act = act.clone();
                let layer = Layer::of(window, cx);
                window.defer(cx, move |window, cx| {
                    layer.update(cx, |layer, cx| layer.close(window, cx));
                    act(window, cx);
                });
            }
            Some(Does::Open(_)) => self.open_side(row, true, window, cx),
            _ => {}
        }
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.parent.as_ref().and_then(WeakEntity::upgrade) else {
            return;
        };
        window.defer(cx, move |window, cx| {
            parent.update(cx, |parent, cx| {
                parent.close_side();
                parent.focus.focus(window, cx);
                cx.notify();
            });
        });
    }

    fn line(
        &self,
        index: usize,
        line: &Line,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let p = *cx.palette();
        let entry = match line {
            Line::Separator => {
                return div()
                    .flex_none()
                    .h(px(1.))
                    .mx(px(8.))
                    .my(px(5.))
                    .bg(p.border_subtle)
                    .into_any_element();
            }
            Line::Entry(entry) => entry,
        };
        let style = self.menu.style;
        let aside = self.side.as_ref().map(|side| side.row);
        let lit = match self.over {
            Some(over) => over == index,
            None => self.chosen == Some(index) || aside == Some(index),
        };
        let lit = if lit { 1. } else { 0. };
        let color = motion::follow(
            ("color", index),
            lit,
            motion::INSTANT,
            Curve::Smooth,
            window,
            cx,
        );
        let moves = style == Style::Context;
        let shift = match moves {
            true => {
                let time = motion::FAST;
                motion::follow(("shift", index), lit, time, Curve::Smooth, window, cx)
            }
            false => 0.,
        };
        let text = match (entry.disabled, entry.danger) {
            (true, _) => p.text_tertiary,
            (false, true) => p.error_text,
            (false, false) => p.text_primary,
        };
        let opens = matches!(entry.does, Does::Open(_));
        let (space, size, gap) = match style {
            Style::Context => (px(10.), px(12.), px(0.)),
            Style::Small => (px(8.), px(13.), px(8.)),
            Style::Words => (px(12.), px(11.), px(8.)),
        };
        let sign = entry.icon.map(|name| {
            div()
                .flex_none()
                .when(moves, |this| this.w(px(20.)))
                .child(icon(name).size(size))
        });
        let mark = if opens {
            Some(icon("caret-right"))
        } else {
            entry.chosen.then(|| icon("check"))
        };
        let spoken = match &entry.note {
            Some(note) => format!("{}: {note}", entry.label).into(),
            None => entry.label.clone(),
        };
        let place = self.row.clone();
        h_flex()
            .id(index)
            .role(Role::MenuItem)
            .aria_label(spoken)
            .relative()
            .left(px(2. * shift))
            .flex_none()
            .h(ROW)
            .px(space)
            .gap(gap)
            .rounded(RADIUS_SMALL)
            .bg(p.surface_hover.opacity(color))
            .text_size(size)
            .text_color(text)
            .when(entry.disabled, |this| this.opacity(0.58))
            .children(sign)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(entry.label.clone()),
            )
            .child(
                h_flex()
                    .flex_none()
                    .justify_end()
                    .when(moves || mark.is_some(), |this| this.w(px(16.)))
                    .children(mark.map(|mark| mark.size(px(12.)))),
            )
            .when(aside == Some(index), |this| {
                this.on_prepaint(move |bounds, _, _| place.set(bounds))
            })
            .when(!self.gone, |this| {
                this.on_hover(cx.listener(move |this, on, window, cx| {
                    this.point(index, *on, window, cx);
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose(Some(index), window, cx);
                }))
                .when_some(entry.note.clone(), |this, note| this.tooltip(hint(note)))
            })
            .into_any_element()
    }

    /// The menu at the side of its row, or on the other side when there is
    /// no room.
    fn beside(&self, window: &Window) -> Option<impl IntoElement + use<>> {
        let side = self.side.as_ref()?;
        let row = self.row.get();
        // The first drawing only finds where the row is.
        (row.size.width > px(0.)).then(|| {
            let panel = anchored()
                .attach(row, Anchor::TopRight)
                .anchor(Anchor::TopLeft)
                .offset(point(px(-2.), px(-7.)))
                .snap_to_window_with_margin(margin(window))
                .child(side.panel.clone());
            deferred(panel).with_priority(TOP_PRIORITY - 1)
        })
    }
}

/// From the edge of the window, where Linux windows have their shadow.
fn margin(window: &Window) -> Pixels {
    window.client_inset().unwrap_or_default() + px(MARGIN)
}

impl Focusable for Panel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let shown = self.shown.now(window, cx);
        let menu = self.menu.clone();
        let (radius, space, family) = match menu.style {
            Style::Context => (RADIUS, px(6.), FONT),
            Style::Small => (RADIUS_SMALL, px(4.), FONT_BUTTON),
            Style::Words => (RADIUS, px(4.), FONT_BUTTON),
        };
        let room = window.viewport_size().height - margin(window) * 2.;
        let lines = menu.lines.iter().enumerate();
        let lines: Vec<_> = lines
            .map(|(index, line)| self.line(index, line, window, cx))
            .collect();
        if self.side.is_some() && self.row.get().size.width == px(0.) {
            // Now the place of the row is known.
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        v_flex()
            .id("menu")
            .role(Role::Menu)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Next, _, cx| {
                let next = this.menu.step(this.chosen, true);
                this.go(next, cx);
            }))
            .on_action(cx.listener(|this, _: &Previous, _, cx| {
                let previous = this.menu.step(this.chosen, false);
                this.go(previous, cx);
            }))
            .on_action(cx.listener(|this, _: &First, _, cx| {
                let first = this.menu.step(None, true);
                this.go(first, cx);
            }))
            .on_action(cx.listener(|this, _: &Last, _, cx| {
                let last = this.menu.step(None, false);
                this.go(last, cx);
            }))
            .on_action(cx.listener(|this, _: &Enter, window, cx| {
                if let Some(chosen) = this.chosen {
                    this.open_side(chosen, true, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.leave(window, cx)))
            .on_action(cx.listener(|this, _: &Choose, window, cx| {
                this.choose(this.chosen, window, cx);
            }))
            .on_action(|_: &Close, window, cx| close_menu(window, cx))
            .when(!self.gone, |this| this.occlude())
            .relative()
            .top(px(-6. * (1. - shown)))
            .opacity(shown.clamp(0., 1.))
            .map(|this| match menu.width {
                Some(width) => this.w(width.min(window.viewport_size().width - px(16.))),
                None => this.min_w(menu.min_width),
            })
            .max_h(menu.max_height.min(room))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(space)
            .rounded(radius)
            .border_1()
            .border_color(p.border_default)
            .bg(p.surface_primary)
            .shadow(p.shadow(Height::Middle))
            .font_family(family)
            .cursor_default()
            .children(lines)
            .children(self.beside(window))
    }
}

/// Where a menu opens.
#[derive(Clone, Copy)]
enum Place {
    At(Point<Pixels>),
    /// Under a button, along its left or its right edge.
    Under(Bounds<Pixels>, Align),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Right,
}

struct Open {
    panel: Entity<Panel>,
    place: Place,
    /// Where the focus goes back to.
    before: Option<FocusHandle>,
    _left: Subscription,
}

/// Draws the open menu of a window.
#[derive(Default)]
pub struct Layer {
    open: Option<Open>,
    leaving: Option<(Entity<Panel>, Place)>,
    /// The button whose menu the current press has closed.
    pressed: Option<Bounds<Pixels>>,
}

#[derive(Default)]
struct Layers(HashMap<WindowId, Entity<Layer>>);

impl Global for Layers {}

impl Layer {
    fn of(window: &Window, cx: &mut App) -> Entity<Self> {
        let id = window.window_handle().window_id();
        if let Some(layer) = cx.default_global::<Layers>().0.get(&id) {
            return layer.clone();
        }
        let alive: Vec<_> = cx.windows().iter().map(|it| it.window_id()).collect();
        let layer = cx.new(|_| Self::default());
        let layers = &mut cx.global_mut::<Layers>().0;
        layers.retain(|id, _| alive.contains(id));
        layers.insert(id, layer.clone());
        layer
    }

    fn open(&mut self, place: Place, build: &Build, window: &mut Window, cx: &mut Context<Self>) {
        let before = match self.open.take() {
            Some(open) => open.before,
            None => window.focused(cx),
        };
        self.leaving = None;
        let panel = cx.new(|cx| Panel::new(None, cx));
        panel.update(cx, |panel, cx| {
            let menu = build(Menu::default(), window, cx);
            let pick = menu.picks || window.last_input_was_keyboard();
            panel.fill(Rc::new(menu), pick);
        });
        let focus = panel.read(cx).focus.clone();
        focus.focus(window, cx);
        let left = cx.on_focus_out(&focus, window, |this, _, window, cx| {
            // Something else took it: it does not come back.
            if let Some(open) = &mut this.open {
                open.before = None;
            }
            this.close(window, cx);
        });
        self.open = Some(Open {
            panel,
            place,
            before,
            _left: left,
        });
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.take() else {
            return;
        };
        if let Some(before) = open.before {
            before.focus(window, cx);
        }
        cx.notify();
        if cx.reduce_motion() {
            return;
        }
        open.panel.update(cx, |panel, cx| {
            panel.gone = true;
            panel.close_side();
            panel.shown.aim(0., motion::INSTANT, Curve::Smooth, cx);
        });
        self.leaving = Some((open.panel, open.place));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::INSTANT).await;
            let _ = this.update(cx, |this, cx| {
                this.leaving = None;
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Layer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let margin = margin(window);
        let draw = |panel: &Entity<Panel>, place: Place| {
            let around = anchored().snap_to_window_with_margin(margin);
            let around = match place {
                Place::At(at) => around.position(at),
                Place::Under(button, Align::Left) => around
                    .attach(button, Anchor::BottomLeft)
                    .anchor(Anchor::TopLeft)
                    .offset(point(px(0.), px(4.))),
                Place::Under(button, Align::Right) => around
                    .attach(button, Anchor::BottomRight)
                    .anchor(Anchor::TopRight)
                    .offset(point(px(0.), px(4.))),
            };
            around.child(panel.clone())
        };
        let leaving = self.leaving.as_ref();
        let open = self.open.as_ref();
        div()
            .absolute()
            .inset_0()
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                this.pressed = match &this.open {
                    Some(Open {
                        place: Place::Under(button, _),
                        ..
                    }) => Some(*button),
                    _ => None,
                };
                this.close(window, cx);
            }))
            .children(leaving.map(|(panel, place)| draw(panel, *place)))
            .children(open.map(|open| draw(&open.panel, open.place)))
    }
}

/// Goes last in every window.
pub fn menu_layer(window: &Window, cx: &mut App) -> impl IntoElement + use<> {
    deferred(Layer::of(window, cx)).with_priority(TOP_PRIORITY - 1)
}

pub fn close_menu(window: &mut Window, cx: &mut App) {
    let layer = Layer::of(window, cx);
    window.defer(cx, move |window, cx| {
        layer.update(cx, |layer, cx| layer.close(window, cx));
    });
}

/// Whether a menu is on the screen. The description of a row has to stay away
/// from it.
pub fn menu_open(cx: &App) -> bool {
    let layers = cx.try_global::<Layers>();
    layers.is_some_and(|layers| layers.0.values().any(|it| it.read(cx).open.is_some()))
}

type Build = dyn Fn(Menu, &mut Window, &mut Context<Panel>) -> Menu;

fn open_at(place: Place, build: Rc<Build>, window: &mut Window, cx: &mut App) {
    let layer = Layer::of(window, cx);
    // First the row under the pointer has to be selected.
    window.defer(cx, move |window, cx| {
        layer.update(cx, |layer, cx| layer.open(place, &*build, window, cx));
    });
}

/// A menu that opens with the right button of the mouse, or with Shift+F10.
pub trait ContextMenu: InteractiveElement + ParentElement + Styled + Sized {
    fn context_menu(
        self,
        build: impl Fn(Menu, &mut Window, &mut Context<Panel>) -> Menu + 'static,
    ) -> Self {
        let build: Rc<Build> = Rc::new(build);
        let place = Rc::new(Cell::new(Bounds::default()));
        let (seen, by_keys) = (place.clone(), build.clone());
        self.on_prepaint(move |bounds, _, _| seen.set(bounds))
            .on_action(move |_: &ShowContextMenu, window, cx| {
                let row = place.get();
                let at = point(row.left() + px(12.), row.bottom() - px(4.));
                open_at(Place::At(at), by_keys.clone(), window, cx);
            })
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                open_at(Place::At(event.position), build.clone(), window, cx);
            })
    }
}

impl<E: InteractiveElement + ParentElement + Styled> ContextMenu for E {}

impl Button {
    /// Opens a menu under it. A second press closes it.
    pub fn opens(
        self,
        align: Align,
        build: impl Fn(Menu, &mut Window, &mut Context<Panel>) -> Menu + 'static,
    ) -> Div {
        let build: Rc<Build> = Rc::new(build);
        let place = Rc::new(Cell::new(Bounds::default()));
        let seen = place.clone();
        let button = self.on_click(move |_, window, cx| {
            let layer = Layer::of(window, cx);
            let button = place.get();
            let closed = layer.update(cx, |layer, _| layer.pressed.take());
            if closed != Some(button) {
                open_at(Place::Under(button, align), build.clone(), window, cx);
            }
        });
        div()
            .flex()
            .flex_none()
            .child(button)
            .on_prepaint(move |bounds, _, _| seen.set(bounds))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(blocked: &[bool]) -> Menu {
        blocked.iter().fold(Menu::default(), |menu, blocked| {
            let reason = blocked.then(|| "no".into());
            menu.item(menu_item("copy", "entry", reason, |_, _| {}))
        })
    }

    #[test]
    fn keys_skip_what_cannot_be_chosen() {
        let menu = menu(&[true, false, true, false]).separator();
        assert_eq!(menu.step(None, true), Some(1));
        assert_eq!(menu.step(Some(1), true), Some(3));
        assert_eq!(menu.step(Some(3), true), Some(1));
        assert_eq!(menu.step(Some(1), false), Some(3));
        assert_eq!(menu.step(None, false), Some(3));
    }

    #[test]
    fn a_menu_without_choices_has_no_current_entry() {
        assert_eq!(menu(&[true, true]).step(None, true), None);
        assert_eq!(Menu::default().step(None, false), None);
    }
}
