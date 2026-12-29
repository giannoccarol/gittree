//! Small pieces of controls that move when their state changes.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Bounds, Corners, Div, ElementId, FontWeight, Hsla, IntoElement, Pixels, Stateful, Window,
    canvas, div, fill, point, px, radians, size,
};
use gpui_component::{ElementExt, h_flex};

use super::Button;
use super::motion::{self, Curve, Glide, Touched, follow, mix, since_change};
use crate::assets::icon;
use crate::theme::{ActivePalette, Height};

fn part(on: bool) -> f32 {
    if on { 1. } else { 0. }
}

/// The arrow of what opens and closes. It turns, and it takes its name from
/// the row that holds it.
#[derive(IntoElement)]
pub struct Caret {
    open: bool,
    color: Option<Hsla>,
}

impl Caret {
    pub fn text_color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

pub fn caret(open: bool) -> Caret {
    Caret { open, color: None }
}

impl RenderOnce for Caret {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (time, curve) = (motion::FAST, Curve::Smooth);
        let open = follow("caret", part(self.open), time, curve, window, cx);
        icon("caret-down")
            .size(px(12.))
            .flex_none()
            .when_some(self.color, |this, color| this.text_color(color))
            .when(open < 1., |this| {
                this.rotate(radians((open - 1.) * std::f32::consts::FRAC_PI_2))
            })
    }
}

/// How many there are of something. It jumps when the number changes.
#[derive(IntoElement)]
pub struct Counter(pub(super) usize);

impl RenderOnce for Counter {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = *cx.palette();
        let passed = since_change("counter", self.0, true, motion::NORMAL, window, cx);
        // Larger than it will be for a moment.
        let scale = match passed {
            1.0.. => 1.,
            0.7.. => 1.1 - 0.1 * Curve::Smooth.at((passed - 0.7) / 0.3),
            _ => 0.6 + 0.5 * Curve::Settle.at(passed / 0.7),
        };
        h_flex()
            .relative()
            .flex_none()
            .justify_center()
            .h(px(18.))
            .min_w(px(18.))
            .px(px(5.))
            .opacity(passed)
            .child(
                div()
                    .absolute()
                    .inset(px(9. * (1. - scale)))
                    .rounded_full()
                    .bg(p.primary_soft),
            )
            .child(
                div()
                    .relative()
                    .text_color(p.text_link)
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.0.to_string()),
            )
    }
}

type Change = Box<dyn FnOnce(Stateful<Div>, &Touched) -> Stateful<Div>>;

/// An element that changes little by little under the pointer.
#[derive(IntoElement)]
pub struct Reacting {
    id: ElementId,
    element: Stateful<Div>,
    shift: f32,
    live: bool,
    change: Change,
}

/// `change` gives the element its look: [`Touched::color`] is for its colors.
/// It takes the place of `hover`, that changes them at once. What the element
/// contains has to be in it already.
pub fn reacting(
    id: impl Into<ElementId>,
    element: Stateful<Div>,
    change: impl FnOnce(Stateful<Div>, &Touched) -> Stateful<Div> + 'static,
) -> Reacting {
    Reacting {
        id: id.into(),
        element,
        shift: 0.,
        live: true,
        change: Box::new(change),
    }
}

impl Reacting {
    /// How far to the right the pointer moves it.
    pub fn shift(mut self, points: f32) -> Self {
        self.shift = points;
        self
    }

    /// Whether it reacts.
    pub fn live(mut self, live: bool) -> Self {
        self.live = live;
        self
    }
}

impl RenderOnce for Reacting {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let touched = Touched::new((self.id, "touch"), self.live, window, cx);
        let shift = px(self.shift * touched.place);
        let element = (self.change)(self.element.relative(), &touched);
        element
            .when(shift != px(0.), |this| this.left(shift))
            // It stays where it was, or its edge would come and go.
            .child(touched.sense(shift))
    }
}

/// What is inside of a switch.
#[derive(IntoElement)]
pub(super) struct Knob(pub bool);

impl RenderOnce for Knob {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = *cx.palette();
        let on = part(self.0);
        let place = follow("place", on, motion::NORMAL, Curve::Spring, window, cx);
        let color = follow("color", on, motion::FAST, Curve::Smooth, window, cx);
        // In the dark the knob is the same, on or off.
        let (line, back, knob, lit) = match p.dark {
            true => (
                p.border_strong,
                p.surface_active,
                p.text_secondary,
                p.text_secondary,
            ),
            false => (
                p.border_default,
                p.surface_tertiary,
                p.text_tertiary,
                p.primary,
            ),
        };
        div()
            .relative()
            .flex_none()
            .w(px(40.))
            .h(px(24.))
            .rounded_full()
            .border_1()
            .border_color(mix(line, p.primary_muted, color))
            .bg(mix(back, p.primary_soft, color))
            .child(
                div()
                    .absolute()
                    .top(px(3.))
                    .left(px(3. + 16. * place))
                    .size(px(16.))
                    .rounded_full()
                    .bg(mix(knob, lit, color)),
            )
    }
}

/// The buttons of a row of choices. The white part slides to the chosen one.
#[derive(IntoElement)]
pub(super) struct Choices {
    pub chosen: Option<usize>,
    /// Equal parts, unless a name needs more.
    pub even: bool,
    pub buttons: Vec<Button>,
}

impl RenderOnce for Choices {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (chosen, even) = (self.chosen, self.even);
        let thumb = Thumb::new(chosen, window, cx);
        let buttons = self.buttons.into_iter().enumerate().map(|(index, button)| {
            let place = thumb.chosen.clone();
            // Shares the room when the control is as wide as its parent.
            div()
                .map(|this| match even {
                    true => this.flex_1(),
                    false => this.flex_grow(1.),
                })
                .child(button)
                .when(chosen == Some(index), |this| {
                    this.on_prepaint(move |bounds, _, _| place.set(Some(bounds)))
                })
        });
        let buttons: Vec<_> = buttons.collect();
        h_flex()
            .relative()
            .flex_1()
            .gap(px(2.))
            .child(thumb.draw(cx))
            .children(buttons)
    }
}

/// The white part of a row of choices: it slides to the chosen one.
struct Thumb {
    state: Rc<Cell<Slide>>,
    chosen: Rc<Cell<Option<Bounds<Pixels>>>>,
}

#[derive(Clone, Copy)]
struct Slide {
    index: Option<usize>,
    from: Bounds<Pixels>,
    shown: Bounds<Pixels>,
    glide: Glide,
}

impl Thumb {
    /// `index` is the place of the chosen one.
    fn new(index: Option<usize>, window: &mut Window, cx: &mut App) -> Self {
        let state = window.use_keyed_state("thumb", cx, |_, _| {
            Rc::new(Cell::new(Slide {
                index,
                from: Bounds::default(),
                shown: Bounds::default(),
                glide: Glide::still(1.),
            }))
        });
        let state = state.read(cx).clone();
        let mut slide = state.get();
        if slide.index != index {
            slide.index = index;
            slide.from = slide.shown;
            slide.glide = Glide::still(0.);
            if slide.from.size.width > px(0.) {
                slide.glide.aim(1., motion::FAST, Curve::Settle, cx);
            } else {
                slide.glide = Glide::still(1.);
            }
            state.set(slide);
        }
        let chosen = Rc::default();
        Self { state, chosen }
    }

    /// Goes before the choices, in what holds them.
    fn draw(self, cx: &App) -> impl IntoElement + use<> {
        let p = *cx.palette();
        canvas(
            |_, _, _| (),
            move |around, (), window, cx| {
                let Some(mut to) = self.chosen.get() else {
                    return;
                };
                // Its place in the row: the row itself may be moving.
                to.origin -= around.origin;
                let mut slide = self.state.get();
                let part = slide.glide.now(window, cx);
                let between = |from: Pixels, to: Pixels| from + (to - from) * part;
                let from = slide.from;
                slide.shown = Bounds::new(
                    point(
                        between(from.origin.x, to.origin.x),
                        between(from.origin.y, to.origin.y),
                    ),
                    size(
                        between(from.size.width, to.size.width),
                        between(from.size.height, to.size.height),
                    ),
                );
                self.state.set(slide);
                let mut bounds = slide.shown;
                bounds.origin += around.origin;
                let corners = Corners::all(bounds.size.height / 2.);
                window.paint_drop_shadows(bounds, corners, &p.shadow(Height::Low));
                window.paint_quad(fill(bounds, p.surface_primary).corner_radii(corners));
            },
        )
        .absolute()
        .inset_0()
    }
}
