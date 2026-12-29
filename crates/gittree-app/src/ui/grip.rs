//! The corner by which a field or a window is stretched.

use gpui::prelude::*;
use gpui::{
    App, Context, Div, DragMoveEvent, Empty, PathBuilder, Stateful, Window, canvas, div, point, px,
};

const SIZE: f32 = 14.;

/// Dragged while something with this name is stretched.
pub struct Grip(pub &'static str);

/// From the place where a [`Grip`] is held to the corner it moves.
pub const GRIP_CENTER: f32 = SIZE / 2.;

impl Render for Grip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The lower right corner of its parent. `sideways` tells whether the width
/// changes too.
pub fn grip(name: &'static str, sideways: bool, _: &App) -> Stateful<Div> {
    let grip = div()
        .id(name)
        .absolute()
        .right_0()
        .bottom_0()
        .size(px(SIZE))
        .child(lines().size_full())
        .on_drag(Grip(name), |grip, _, _, cx| cx.new(|_| Grip(grip.0)));
    if sideways {
        grip.cursor_nwse_resize()
    } else {
        grip.cursor_ns_resize()
    }
}

/// A field that its corner makes higher, from the height it starts with.
pub fn stretching(
    name: &'static str,
    start: f32,
    window: &mut Window,
    cx: &mut App,
    draw: impl FnOnce(f32, &Window, &App) -> Div,
) -> Div {
    let height = window.use_keyed_state(name, cx, |_, _| start);
    let field = draw(*height.read(cx), window, cx);
    field
        .relative()
        .on_drag_move(move |event: &DragMoveEvent<Grip>, window, cx| {
            if event.drag(cx).0 != name {
                return;
            }
            let wanted = event.event.position.y - event.bounds.top();
            let most = (window.viewport_size().height.as_f32() * 0.6).max(start);
            height.update(cx, |height, cx| {
                *height = (wanted.as_f32() + GRIP_CENTER).clamp(start, most);
                cx.notify();
            });
        })
        .child(grip(name, false, cx))
}

/// Two dark strokes with a light one next to each, visible on every surface.
fn lines() -> gpui::Canvas<()> {
    canvas(
        |_, _, _| (),
        |bounds, (), window, _| {
            let corner = bounds.bottom_right();
            let (dark, light) = (gpui::black().opacity(0.6), gpui::white().opacity(0.6));
            for (length, shift, color) in [
                (6.5, 1., light),
                (6.5, 0., dark),
                (3., 1., light),
                (3., 0., dark),
            ] {
                let at = |x: f32, y: f32| corner - point(px(x), px(y));
                let mut path = PathBuilder::stroke(px(0.8));
                path.move_to(at(2.2 + length - shift, 2.2));
                path.line_to(at(2.2, 2.2 + length - shift));
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
}
