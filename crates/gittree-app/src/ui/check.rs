//! The box that is ticked, with its label.

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, ElementId, PathBuilder, Role, SharedString, StyleRefinement, Styled, Toggled,
    Window, canvas, div, point, px,
};
use gpui_component::{StyledExt, h_flex};

use super::{hint, outline};
use crate::assets::icon;
use crate::theme::ActivePalette;

type OnChange = Box<dyn Fn(bool, &mut Window, &mut App)>;

/// Lower and wider than the one of the library, which cannot be changed.
#[derive(IntoElement)]
pub struct Check {
    id: ElementId,
    label: SharedString,
    name: Option<SharedString>,
    checked: bool,
    disabled: bool,
    help: Option<SharedString>,
    icon: Option<&'static str>,
    style: StyleRefinement,
    on_change: OnChange,
}

impl Styled for Check {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Check {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        checked: bool,
        on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            name: None,
            checked,
            disabled: false,
            help: None,
            icon: None,
            style: StyleRefinement::default(),
            on_change: Box::new(on_change),
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The spoken name, when the label is somewhere else.
    pub fn named(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Before the label, as high as its letters.
    pub fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
        self
    }

    /// Says more under the pointer.
    pub fn help(mut self, text: impl Into<SharedString>) -> Self {
        self.help = Some(text.into());
        self
    }
}

impl RenderOnce for Check {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = *cx.palette();
        let focus = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let marked = focus.is_focused(window) && window.last_input_was_keyboard();
        let (checked, on_change) = (self.checked, self.on_change);
        let group = SharedString::from(format!("check-{}", self.id));
        let mark = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(at(3.1, 4.7));
                path.line_to(at(5.2, 6.8));
                path.line_to(at(8.9, 2.9));
                if let Ok(path) = path.build() {
                    window.paint_path(path, p.text_inverse);
                }
            },
        );
        let square = div()
            .rounded(px(3.))
            .border_1()
            .map(|this| match checked {
                // The ticked one is a little larger.
                true => this
                    .w(px(17.))
                    .h(px(15.))
                    .m(px(-0.5))
                    .border_color(p.primary)
                    .bg(p.primary)
                    .child(mark.size_full()),
                false => this
                    .w(px(16.))
                    .h(px(14.))
                    .border_color(p.border_default)
                    .bg(p.surface_input),
            })
            .when(!checked && !self.disabled, |this| {
                this.group_hover(group.clone(), move |style| {
                    style.border_color(p.border_strong).bg(p.surface_hover)
                })
            });
        let square = div()
            .relative()
            .flex_none()
            .w(px(16.))
            .h(px(14.))
            .child(square)
            .when(marked, |this| this.child(outline(px(3.), cx)));
        h_flex()
            .id(self.id)
            .group(group)
            .role(Role::CheckBox)
            .aria_label(self.name.unwrap_or_else(|| self.label.clone()))
            .aria_toggled(match checked {
                true => Toggled::True,
                false => Toggled::False,
            })
            .flex_none()
            .gap(px(6.))
            .refine_style(&self.style)
            .child(square)
            .children(self.icon.map(|name| icon(name).size(px(11.))))
            .when(!self.label.is_empty(), |this| this.child(self.label))
            .when_some(self.help, |this, help| this.tooltip(hint(help)))
            .map(|this| match self.disabled {
                true => this.cursor_not_allowed(),
                false => this
                    .track_focus(&focus.tab_stop(true))
                    .cursor_pointer()
                    .on_click(move |_: &ClickEvent, window, cx| on_change(!checked, window, cx)),
            })
    }
}
