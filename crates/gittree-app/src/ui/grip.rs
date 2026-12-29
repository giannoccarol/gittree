//! The corner by which a field or a window is stretched.

use gpui::prelude::*;
use gpui::{App, Context, Div, Empty, Stateful, Window, div, px};

use crate::assets::icon;
use crate::theme::ActivePalette;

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
pub fn grip(name: &'static str, sideways: bool, cx: &App) -> Stateful<Div> {
    let p = *cx.palette();
    let grip = div()
        .id(name)
        .absolute()
        .right(px(2.))
        .bottom(px(2.))
        .size(px(SIZE))
        .text_color(p.text_tertiary)
        .hover(move |style| style.text_color(p.text_primary))
        .child(icon("notches").size(px(SIZE)))
        .on_drag(Grip(name), |grip, _, _, cx| cx.new(|_| Grip(grip.0)));
    if sideways {
        grip.cursor_nwse_resize()
    } else {
        grip.cursor_ns_resize()
    }
}
