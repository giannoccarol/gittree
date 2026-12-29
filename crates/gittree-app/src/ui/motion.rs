//! Movements, with the times and the curves of GitTree 1.x.
//!
//! A movement that is turned back starts from where it is, so nothing jumps
//! when the pointer runs over a list.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    App, DispatchPhase, ElementId, Entity, HitboxBehavior, Hsla, IntoElement, MouseButton,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Rgba, Window, canvas, px,
};
use gpui_base::motion::Easing;

/// A press.
pub const INSTANT: Duration = Duration::from_millis(100);
/// What the pointer touches, menus and messages.
pub const FAST: Duration = Duration::from_millis(180);
/// Panels, windows and pages.
pub const NORMAL: Duration = Duration::from_millis(280);

/// The screens that cover the window.
pub const SLOW: Duration = Duration::from_millis(420);

/// How a movement speeds up and slows down.
#[derive(Clone, Copy, PartialEq)]
pub enum Curve {
    /// Colors.
    Smooth,
    /// What enters: quick at first, then slower.
    Settle,
    /// Goes a little too far and comes back.
    Spring,
    /// For what has its own curve.
    Straight,
}

impl Curve {
    pub fn at(self, passed: f32) -> f32 {
        let (x1, y1, x2, y2) = match self {
            Self::Smooth => (0.25, 0.1, 0.25, 1.),
            Self::Settle => (0., 0., 0.2, 1.),
            Self::Spring => (0.22, 1.2, 0.36, 1.),
            Self::Straight => return passed,
        };
        Easing::CubicBezier { x1, y1, x2, y2 }.sample(passed)
    }
}

/// A value between 0 and 1 on its way to one of the two.
#[derive(Clone, Copy)]
pub struct Glide {
    from: f32,
    to: f32,
    since: Option<Instant>,
    time: Duration,
    curve: Curve,
}

impl Glide {
    pub fn still(at: f32) -> Self {
        Self {
            from: at,
            to: at,
            since: None,
            time: Duration::ZERO,
            curve: Curve::Smooth,
        }
    }

    /// Goes there from where it is. A shorter way takes less time.
    pub fn aim(&mut self, to: f32, time: Duration, curve: Curve, cx: &App) {
        if self.to == to {
            return;
        }
        let now = cx.background_executor().now();
        let from = self.at(now);
        *self = Self {
            from,
            to,
            since: Some(now),
            time: time.mul_f32((to - from).abs().clamp(0.3, 1.)),
            curve,
        };
    }

    fn passed(&self, now: Instant) -> f32 {
        match self.since {
            Some(since) if !self.time.is_zero() => {
                let passed = now.saturating_duration_since(since);
                (passed.as_secs_f32() / self.time.as_secs_f32()).min(1.)
            }
            _ => 1.,
        }
    }

    fn at(&self, now: Instant) -> f32 {
        let passed = self.passed(now);
        if passed >= 1. {
            return self.to;
        }
        self.from + (self.to - self.from) * self.curve.at(passed)
    }

    pub fn is_moving(&self, cx: &App) -> bool {
        !cx.reduce_motion() && self.passed(cx.background_executor().now()) < 1.
    }

    /// Where it is now. Asks for another frame until it is there.
    pub fn now(&self, window: &mut Window, cx: &App) -> f32 {
        if !self.is_moving(cx) {
            return self.to;
        }
        window.request_animation_frame();
        self.at(cx.background_executor().now())
    }
}

/// Goes from 0 to 1 when the element with this name is drawn for the first
/// time. A new name starts again.
pub fn arrival(
    id: impl Into<ElementId>,
    time: Duration,
    curve: Curve,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let glide = window.use_keyed_state(id, cx, |_, cx| {
        let mut glide = Glide::still(0.);
        glide.aim(1., time, curve, cx);
        glide
    });
    let glide = *glide.read(cx);
    glide.now(window, cx)
}

/// The first rows of a list come in one after the other, once.
#[derive(Clone, Copy, Default)]
pub struct Reveal(Option<Instant>);

impl Reveal {
    /// Between a row and the next one.
    const STEP: Duration = Duration::from_millis(12);
    const STEPS: u32 = 5;

    pub fn start(cx: &App) -> Self {
        Self(Some(cx.background_executor().now()))
    }

    /// How much of the row with this place on the screen is there.
    pub fn part(self, place: usize, window: &mut Window, cx: &App) -> f32 {
        let Some(since) = self.0.filter(|_| !cx.reduce_motion()) else {
            return 1.;
        };
        let passed = cx.background_executor().now() - since;
        if passed >= FAST + Self::STEP * Self::STEPS {
            return 1.;
        }
        window.request_animation_frame();
        let place = u32::try_from(place).unwrap_or(u32::MAX).min(Self::STEPS);
        let passed = passed.saturating_sub(Self::STEP * place);
        Curve::Settle.at((passed.as_secs_f32() / FAST.as_secs_f32()).min(1.))
    }
}

/// Follows a value of 0 or 1: the first one is taken at once.
pub fn follow(
    id: impl Into<ElementId>,
    to: f32,
    time: Duration,
    curve: Curve,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let state = window.use_keyed_state(id, cx, |_, _| Rc::new(Cell::new(Glide::still(to))));
    let state = state.read(cx).clone();
    let mut glide = state.get();
    glide.aim(to, time, curve, cx);
    state.set(glide);
    glide.now(window, cx)
}

/// Starts again each time `value` becomes another one: from 0 to 1, in a
/// straight line. `first` is for the first one that is seen.
pub fn since_change<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    value: T,
    first: bool,
    time: Duration,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let start = |cx: &App| {
        let mut glide = Glide::still(0.);
        glide.aim(1., time, Curve::Straight, cx);
        glide
    };
    let state = window.use_keyed_state(id, cx, |_, cx| {
        let glide = if first { start(cx) } else { Glide::still(1.) };
        Rc::new(Cell::new((value, glide)))
    });
    let state = state.read(cx).clone();
    let (seen, mut glide) = state.get();
    if seen != value {
        glide = start(cx);
        state.set((value, glide));
    }
    glide.now(window, cx)
}

/// A color on the way between two.
pub fn mix(from: Hsla, to: Hsla, part: f32) -> Hsla {
    let part = part.clamp(0., 1.);
    if part == 0. || from == to {
        return from;
    }
    if part == 1. {
        return to;
    }
    let (from, to) = (Rgba::from(from), Rgba::from(to));
    let between = |a: f32, b: f32| a + (b - a) * part;
    let a = between(from.a, to.a);
    // Something transparent has no color of its own.
    let channel = |x: f32, y: f32| match a > 0. {
        true => between(x * from.a, y * to.a) / a,
        false => 0.,
    };
    Rgba {
        r: channel(from.r, to.r),
        g: channel(from.g, to.g),
        b: channel(from.b, to.b),
        a,
    }
    .into()
}

/// What the pointer does on an element.
#[derive(Clone, Copy)]
struct Touch {
    pointed: bool,
    pressed: bool,
    color: Glide,
    place: Glide,
    press: Glide,
}

impl Touch {
    fn aim(&mut self, cx: &App) {
        let over = if self.pointed || self.pressed { 1. } else { 0. };
        self.color.aim(over, FAST, Curve::Smooth, cx);
        self.place.aim(over, FAST, Curve::Spring, cx);
        let press = if self.pressed { 1. } else { 0. };
        self.press.aim(press, INSTANT, Curve::Smooth, cx);
    }
}

/// How much an element is under the pointer and pressed, from 0 to 1.
pub struct Touched {
    state: Entity<Touch>,
    live: bool,
    /// For its colors.
    pub color: f32,
    /// For its place and its size: may go a little over 1.
    pub place: f32,
    pub press: f32,
}

impl Touched {
    /// `live` is false for what does not react. The element has to draw
    /// [`Touched::sense`] over itself.
    pub fn new(id: impl Into<ElementId>, live: bool, window: &mut Window, cx: &mut App) -> Self {
        let state = window.use_keyed_state(id, cx, |_, _| Touch {
            pointed: false,
            pressed: false,
            color: Glide::still(0.),
            place: Glide::still(0.),
            press: Glide::still(0.),
        });
        let touch = *state.read(cx);
        Self {
            live,
            color: touch.color.now(window, cx),
            place: touch.place.now(window, cx),
            press: touch.press.now(window, cx),
            state,
        }
    }

    /// Feels the pointer, also when the page moves under it. `moved` is how far
    /// to the right the element is from its place.
    pub fn sense(&self, moved: Pixels) -> impl IntoElement + use<> {
        let (state, live) = (self.state.clone(), self.live);
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, cx| {
                let before = *state.read(cx);
                let pointed = live && hitbox.is_hovered(window);
                if before.pointed != pointed || (before.pressed && !live) {
                    let state = state.clone();
                    window.on_next_frame(move |_, cx| {
                        change(&state, pointed, before.pressed && live, cx);
                    });
                }
                if !live {
                    return;
                }
                window.on_mouse_event({
                    let (state, hitbox) = (state.clone(), hitbox.clone());
                    move |_: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let pressed = state.read(cx).pressed;
                            change(&state, hitbox.is_hovered(window), pressed, cx);
                        }
                    }
                });
                window.on_mouse_event({
                    let state = state.clone();
                    move |_: &MouseExitEvent, _, _, cx| change(&state, false, false, cx)
                });
                window.on_mouse_event({
                    let state = state.clone();
                    move |event: &MouseDownEvent, phase, window, cx| {
                        let left = event.button == MouseButton::Left;
                        if phase == DispatchPhase::Capture && left && hitbox.is_hovered(window) {
                            change(&state, true, true, cx);
                        }
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let pointed = state.read(cx).pointed;
                        change(&state, pointed, false, cx);
                    }
                });
            },
        )
        .absolute()
        .inset(px(-1.))
        .left(-moved - px(1.))
        .right(moved - px(1.))
    }
}

fn change(state: &Entity<Touch>, pointed: bool, pressed: bool, cx: &mut App) {
    let before = state.read(cx);
    if (before.pointed, before.pressed) == (pointed, pressed) {
        return;
    }
    state.update(cx, |touch, cx| {
        (touch.pointed, touch.pressed) = (pointed, pressed);
        touch.aim(cx);
        cx.notify();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_start_and_end_in_place() {
        for curve in [Curve::Smooth, Curve::Settle, Curve::Spring] {
            assert_eq!(curve.at(0.), 0.);
            assert!((curve.at(1.) - 1.).abs() < 0.001);
        }
        assert!(Curve::Spring.at(0.6) > 1., "a spring goes too far");
        assert!(Curve::Settle.at(0.5) > 0.5, "quick at first");
    }

    #[test]
    fn a_transparent_color_does_not_darken_the_mix() {
        let half = Rgba::from(mix(gpui::transparent_black(), gpui::white(), 0.5));
        assert!((half.r - 1.).abs() < 0.01 && (half.a - 0.5).abs() < 0.01);
    }
}
