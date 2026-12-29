//! The windows inside the window: their frames, their titles and the questions.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, BoxShadow, Div, Entity, FocusHandle, FontWeight, SharedString, Window, div,
    px, relative,
};
use gpui_component::dialog::{Dialog, DialogEntrance};
use gpui_component::{WindowExt, h_flex, v_flex};

use super::attempt::waiting;
use super::{Disableable, danger, eyebrow, icon_button, pill, primary};
use crate::assets::icon;
use crate::i18n::t;
use crate::theme::{ActivePalette, FONT_TITLE, Height, RADIUS, RADIUS_COVER};

/// The usual width of a dialog.
pub const FRAME: f32 = 480.;
/// How far the library moves a dialog down when it opens over another.
const STACKED: f32 = 16.;

/// For the button that Enter presses in a dialog about to open.
pub fn first_focus(window: &mut Window, cx: &mut App) -> FocusHandle {
    let focus = cx.focus_handle();
    let wanted = focus.clone();
    window.defer(cx, move |window, cx| wanted.focus(window, cx));
    focus
}

/// The title of a dialog.
pub fn window_title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(16.))
        .line_height(px(23.2))
        .font_weight(FontWeight::BOLD)
        .child(text.into())
}

/// The title of a window with more than one area.
pub fn page_title(text: impl Into<SharedString>, line: f32) -> Div {
    div()
        .font_family(FONT_TITLE)
        .text_size(px(20.))
        .line_height(px(line))
        .font_weight(FontWeight::BOLD)
        .child(text.into())
}

/// The buttons at the end of a dialog.
pub fn buttons() -> Div {
    h_flex().w_full().justify_end().gap(px(8.))
}

/// What every dialog has in common: the edge, the shadow, the place. Escape
/// and a click outside close it, unless it waits for an operation.
pub fn dialog_frame(dialog: Dialog, width: f32, cx: &App) -> Dialog {
    let p = cx.palette();
    dialog
        .w(px(width))
        .centered()
        .p_0()
        .line_height(relative(1.45))
        .rounded(RADIUS_COVER)
        .border_color(p.border_default)
        .shadow(p.shadow(Height::High))
        .close_button(false)
        .entrance(DialogEntrance::FadeSlide)
        // Enter in a text field would close it, with what was written.
        .on_ok(|_, _, _| false)
        .overlay_closable(!waiting(cx))
        .keyboard(!waiting(cx))
}

/// A dialog with the usual room around its content.
pub fn framed(dialog: Dialog, width: f32, content: impl IntoElement, cx: &App) -> Dialog {
    // The padding is of the content, so that nothing cuts the line around what
    // has the keyboard.
    dialog_frame(dialog, width, cx).child(div().p(px(24.)).child(content))
}

/// Dialog around a view that keeps its own state.
pub fn show_view<V: Render>(width: f32, view: Entity<V>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, cx| {
        framed(dialog, width, view.clone(), cx)
    });
}

/// Hides the window behind a dialog. The library has one color for what is
/// behind all of them.
pub fn ground(cx: &App) -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), cx.palette().surface_overlay).spread_radius(px(9999.))
}

/// The wide dialogs about repositories, on a ground that hides the window.
pub fn wide_frame(dialog: Dialog, cx: &App) -> Dialog {
    let p = cx.palette();
    let mut shadow = p.shadow(Height::High);
    shadow.insert(0, ground(cx));
    dialog_frame(dialog, 760., cx).shadow(shadow)
}

/// The top of a [`wide_frame`]. `note` is a path under the title.
pub fn wide_head(
    caption: impl Into<SharedString>,
    title: impl Into<SharedString>,
    note: Option<SharedString>,
    close: bool,
    cx: &App,
) -> Div {
    let p = *cx.palette();
    h_flex()
        .flex_none()
        .w_full()
        .gap(px(16.))
        .p(px(20.))
        .border_b_1()
        .border_color(p.border_subtle)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(eyebrow(caption.into().to_uppercase(), cx))
                .child(
                    page_title(title, 29.)
                        .font_family(crate::theme::FONT)
                        .mt(px(4.)),
                )
                .when_some(note, |this, note| {
                    this.child(
                        div()
                            .mt(px(8.))
                            .max_w(px(620.))
                            .truncate()
                            .font_family(crate::theme::mono(cx))
                            .text_size(px(11.))
                            .text_color(p.text_tertiary)
                            .child(note),
                    )
                }),
        )
        .when(close, |this| {
            this.child(
                icon_button("dialog-close", "x", t("common.close"))
                    .disabled(waiting(cx))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
        })
}

/// The bottom of a [`wide_frame`].
pub fn wide_foot(cx: &App) -> Div {
    let p = cx.palette();
    h_flex()
        .flex_none()
        .w_full()
        .gap(px(16.))
        .p(px(20.))
        // The corners of the dialog do not cut what is in it.
        .rounded_b(RADIUS_COVER - px(1.))
        .border_t_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .text_size(px(12.))
        .text_color(p.text_secondary)
}

/// Opens a [`wide_frame`] with this content.
pub fn show_wide(
    window: &mut Window,
    cx: &mut App,
    content: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
) {
    window.open_dialog(cx, move |dialog, window, cx| {
        let content = content(window, cx);
        wide_frame(dialog, cx).child(content)
    });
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
        let stacked = window.has_active_dialog(cx);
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
            let content = v_flex()
                .child(window_title(self.title.clone()))
                .child(
                    div()
                        .mt(px(8.))
                        .mb(px(20.))
                        .text_color(cx.palette().text_secondary)
                        .child(self.message.clone()),
                )
                .child(
                    buttons()
                        .child(
                            pill("cancel", t("common.cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(button),
                );
            framed(dialog, FRAME, content, cx)
                .when(stacked, |this| this.top(px(-STACKED)))
                .on_ok(move |_, window, cx| {
                    confirm(window, cx);
                    true
                })
        });
    }
}

/// The top of a window with more than one area.
pub fn page_head(caption: SharedString, title: SharedString, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .h(px(80.))
        .px(px(24.))
        .gap(px(16.))
        .border_b_1()
        .border_color(cx.palette().border_subtle)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(eyebrow(caption.to_uppercase(), cx))
                .child(page_title(title, 24.).mt(px(2.))),
        )
        .child(
            icon_button("dialog-close", "x", t("common.close"))
                .disabled(waiting(cx))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
}

/// What an area is about, over a line.
pub fn topic(name: &'static str, title: SharedString, help: Div, cx: &App) -> Div {
    let p = *cx.palette();
    h_flex()
        .flex_none()
        .items_start()
        .gap(px(12.))
        .pb(px(20.))
        .border_b_1()
        .border_color(p.border_subtle)
        .child(
            h_flex()
                .flex_none()
                .size(px(40.))
                .justify_center()
                .rounded(RADIUS)
                .bg(p.primary_soft)
                .text_color(p.text_link)
                .child(icon(name).size(px(20.))),
        )
        .child(
            v_flex()
                .min_w_0()
                .child(
                    // A line of 20.8, with its letters where a browser puts them.
                    window_title(title)
                        .font_family(FONT_TITLE)
                        .line_height(px(19.))
                        .pb(px(1.8)),
                )
                .child(
                    help.mt(px(4.))
                        .max_w(px(580.))
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.text_secondary),
                ),
        )
}
