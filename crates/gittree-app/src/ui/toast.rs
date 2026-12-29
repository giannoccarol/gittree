//! The short messages at the top of the window: one at a time, and the next
//! one takes its place.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{App, Context, SharedString, Task, Window, div, px, relative};
use gpui_base::TOP_PRIORITY;
use gpui_component::h_flex;
use gpui_component::tooltip::Tooltip;

use super::motion::{self, Curve, Glide};
use super::{Tone, icon_button, of_window, turning_of};
use crate::assets::icon;
use crate::i18n::t;
use crate::theme::{ActivePalette, Height};

/// Under the tabs of the repositories.
const TOP: f32 = 62.;
/// It stays at least this long after the pointer has left it.
const LAST: Duration = Duration::from_millis(800);

struct Message {
    tone: Tone,
    /// As Git wrote it.
    full: SharedString,
    /// On one line, that wraps where there is no more room.
    text: SharedString,
}

pub struct Toasts {
    message: Option<Message>,
    shown: Glide,
    left: Duration,
    since: Instant,
    pointed: bool,
    timer: Option<Task<()>>,
}

impl Toasts {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            message: None,
            shown: Glide::still(0.),
            left: Duration::ZERO,
            since: cx.background_executor().now(),
            pointed: false,
            timer: None,
        }
    }

    fn show(&mut self, tone: Tone, full: SharedString, cx: &mut Context<Self>) {
        let text = full.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return;
        }
        let text = text.into();
        self.message = Some(Message { tone, full, text });
        self.shown.aim(1., motion::FAST, Curve::Settle, cx);
        self.left = Duration::from_millis(match tone {
            Tone::Success => 2800,
            Tone::Warning => 4200,
            Tone::Error => 5200,
            _ => 2500,
        });
        self.timer = None;
        if !self.pointed {
            self.count(cx);
        }
        cx.notify();
    }

    fn count(&mut self, cx: &mut Context<Self>) {
        self.since = cx.background_executor().now();
        let left = self.left;
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(left).await;
            let _ = this.update(cx, Self::dismiss);
        }));
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.timer = None;
        self.pointed = false;
        self.shown.aim(0., motion::FAST, Curve::Settle, cx);
        cx.notify();
    }

    /// Who is reading it keeps it there.
    fn point(&mut self, pointed: bool, cx: &mut Context<Self>) {
        self.pointed = pointed;
        if pointed {
            let passed = cx.background_executor().now() - self.since;
            self.left = self.left.saturating_sub(passed).max(LAST);
            self.timer = None;
        } else if self.timer.is_none() && self.message.is_some() {
            self.count(cx);
        }
    }
}

impl Render for Toasts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown.now(window, cx);
        if shown == 0. && !self.shown.is_moving(cx) {
            self.message = None;
        }
        let p = *cx.palette();
        let pill = self.message.as_ref().map(|message| {
            let (tone, full) = (message.tone, message.full.clone());
            let (back, color) = tone.colors(cx);
            let sign = match tone {
                Tone::Success => icon("check-circle").into_any_element(),
                Tone::Warning => icon("warning").into_any_element(),
                Tone::Error => icon("x-circle").into_any_element(),
                _ => turning_of(px(13.), color).into_any_element(),
            };
            h_flex()
                .id("toast")
                .occlude()
                .on_hover(cx.listener(|this, pointed, _, cx| this.point(*pointed, cx)))
                .max_w(px(360.))
                .min_h(px(34.))
                .py(px(2.))
                .pl(px(12.))
                .pr(px(2.))
                .gap(px(8.))
                .rounded_full()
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
                        .text_ellipsis()
                        .text_size(px(12.))
                        .line_height(relative(1.35))
                        .text_color(p.text_primary)
                        .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                        .child(message.text.clone()),
                )
                .child(
                    icon_button("dismiss", "x", t("common.close"))
                        .ghost()
                        .icon_size(px(13.))
                        .size(px(28.))
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
                )
        });
        h_flex()
            .absolute()
            .top(px(TOP - 8. * (1. - shown)))
            .left_0()
            .right_0()
            .px(px(24.))
            .justify_center()
            .opacity(shown.clamp(0., 1.))
            .children(pill)
    }
}

/// Goes last in every window.
pub fn toast_layer(window: &Window, cx: &mut App) -> impl IntoElement + use<> {
    gpui::deferred(of_window(window, cx, Toasts::new)).with_priority(TOP_PRIORITY)
}

/// [`Tone::Info`] is for something that has just started.
pub fn toast(tone: Tone, text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let toasts = of_window(window, cx, Toasts::new);
    let text = text.into();
    // Also from inside what draws the window.
    window.defer(cx, move |_, cx| {
        toasts.update(cx, |toasts, cx| toasts.show(tone, text, cx));
    });
}
