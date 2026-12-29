//! The mouse wheel moves the content smoothly instead of in jumps.

use gpui::prelude::*;
use gpui::{
    App, DispatchPhase, InputEvent, Pixels, Point, ScrollDelta, ScrollEvent, Window, canvas, point,
    px,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The distance for one line of the wheel. Most systems send three per notch.
const LINE: Pixels = px(40.);
/// After this time about two thirds of the distance are covered.
const PACE: Duration = Duration::from_millis(45);

/// Belongs to one window and turns every wheel notch into small steps.
#[derive(Clone, Default)]
pub struct SmoothScroll(Rc<RefCell<Motion>>);

#[derive(Default)]
struct Motion {
    left: Point<Pixels>,
    /// The last wheel event: the steps go where the pointer was.
    event: ScrollEvent,
    /// Time of the last step, while the content moves.
    last: Option<Instant>,
}

impl Motion {
    fn add(&mut self, event: &ScrollEvent) {
        let delta = event.delta.pixel_delta(LINE);
        let axis = |left: Pixels, new: Pixels| {
            // A turn in the other direction takes effect at once.
            if left * f32::from(new) < px(0.) {
                new
            } else {
                left + new
            }
        };
        self.left = point(axis(self.left.x, delta.x), axis(self.left.y, delta.y));
        self.event = event.clone();
    }

    /// The part to cover after some time.
    fn step(&mut self, passed: Duration) -> ScrollEvent {
        let part = 1. - (-passed.as_secs_f32() / PACE.as_secs_f32()).exp();
        let axis = |left: Pixels| {
            if left.abs() < px(1.) {
                left
            } else {
                left * part
            }
        };
        let step = point(axis(self.left.x), axis(self.left.y));
        self.left -= step;
        ScrollEvent {
            delta: ScrollDelta::Pixels(step),
            ..self.event.clone()
        }
    }

    fn finished(&self) -> bool {
        self.left == Point::default()
    }
}

impl SmoothScroll {
    /// Has to be the first child of the window, to see the events first.
    pub fn layer(&self) -> impl IntoElement + use<> {
        let this = self.clone();
        let paint = move |_, (), window: &mut Window, _: &mut App| {
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && !event.delta.precise() {
                    cx.stop_propagation();
                    this.wheel(event, window, cx);
                }
            });
        };
        canvas(|_, _, _| (), paint).absolute().size_0()
    }

    fn wheel(&self, event: &ScrollEvent, window: &mut Window, cx: &mut App) {
        let mut motion = self.0.borrow_mut();
        motion.add(event);
        if cx.reduce_motion() {
            let whole = motion.step(Duration::MAX);
            window.defer(cx, |window, cx| {
                window.dispatch_event(whole.to_platform_input(), cx);
            });
        } else if motion.last.is_none() {
            motion.last = Some(Instant::now());
            drop(motion);
            self.follow(window);
        }
    }

    fn follow(&self, window: &Window) {
        let this = self.clone();
        window.on_next_frame(move |window, cx| {
            let step = {
                let mut motion = this.0.borrow_mut();
                let now = Instant::now();
                let last = motion.last.replace(now).unwrap_or(now);
                let step = motion.step(now - last);
                if motion.finished() {
                    motion.last = None;
                }
                step
            };
            let moving = this.0.borrow().last.is_some();
            window.dispatch_event(step.to_platform_input(), cx);
            if moving {
                this.follow(window);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notch(lines: f32) -> ScrollEvent {
        ScrollEvent {
            delta: ScrollDelta::Lines(point(0., lines)),
            ..ScrollEvent::default()
        }
    }

    #[test]
    fn a_notch_is_covered_in_steps() {
        let mut motion = Motion::default();
        motion.add(&notch(-3.));
        let (mut covered, mut steps) = (px(0.), 0);
        while !motion.finished() {
            covered += motion
                .step(Duration::from_millis(16))
                .delta
                .pixel_delta(LINE)
                .y;
            steps += 1;
        }
        assert!((covered + px(120.)).abs() < px(0.01), "{covered:?}");
        assert!((8..30).contains(&steps), "{steps}");
    }

    #[test]
    fn a_turn_back_does_not_wait() {
        let mut motion = Motion::default();
        motion.add(&notch(-3.));
        motion.add(&notch(-3.));
        assert_eq!(motion.left.y, px(-240.));
        motion.add(&notch(3.));
        assert_eq!(motion.left.y, px(120.));
        assert_eq!(
            motion.step(Duration::MAX).delta.pixel_delta(LINE).y,
            px(120.)
        );
    }
}
