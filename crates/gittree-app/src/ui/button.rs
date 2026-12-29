//! The button. It has the colors, the sizes and the movements of GitTree 1.x,
//! which the one of the library cannot take. Focus, keys and what a screen
//! reader says come from the base library.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, Hsla, Interactivity, IntoElement, Pixels,
    SharedString, StyleRefinement, Transformation, Window, div, px, relative, size,
    transparent_black,
};
use gpui_component::{Icon, Selectable, h_flex};

use super::motion::{self, Curve, Touched, mix, since_change};
use super::{Disableable, hint, menu_open, turning_of};
use crate::assets::icon;
use crate::theme::{ActivePalette, FONT_BUTTON, Height, Palette};

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// White, with a border that is seen.
    Plain,
    /// Of the bars, on their color.
    Quiet,
    /// Only an icon in a circle: it grows instead of rising.
    Round,
    Primary,
    Danger,
    /// Nothing but its content.
    Bare,
    /// Turns red under the pointer. In a row it is round.
    Discard {
        round: bool,
    },
}

#[derive(Clone, Copy)]
struct Colors {
    back: Hsla,
    line: Hsla,
    text: Hsla,
}

impl Look {
    fn is_round(self) -> bool {
        matches!(self, Self::Round | Self::Discard { round: true })
    }

    fn at_rest(self, p: &Palette) -> Colors {
        let colors = |back, line, text| Colors { back, line, text };
        // Dark themes have light main buttons.
        let on_primary = if p.dark {
            p.surface_primary
        } else {
            p.text_inverse
        };
        let none = transparent_black();
        match self {
            Self::Plain | Self::Discard { round: false } => {
                colors(p.surface_primary, p.border_default, p.text_secondary)
            }
            Self::Quiet | Self::Round => {
                colors(p.surface_secondary, p.border_subtle, p.text_secondary)
            }
            Self::Discard { round: true } => {
                colors(p.surface_secondary, p.border_subtle, p.text_tertiary)
            }
            Self::Primary => colors(p.primary, p.primary, on_primary),
            Self::Danger => colors(p.error, p.error, p.text_inverse),
            Self::Bare => colors(none, none, p.text_secondary),
        }
    }

    fn under_pointer(self, rest: Colors, p: &Palette) -> Colors {
        let colors = |back, line, text| Colors { back, line, text };
        match self {
            Self::Plain | Self::Quiet => colors(p.surface_hover, p.border_strong, p.text_primary),
            Self::Round => colors(p.surface_hover, p.border_default, p.text_primary),
            Self::Primary => colors(p.primary_hover, p.primary_hover, rest.text),
            Self::Danger => colors(p.error_text, p.error_text, rest.text),
            Self::Bare => colors(rest.back, rest.line, p.text_primary),
            Self::Discard { round: true } => colors(p.error_soft, p.error, p.error_text),
            Self::Discard { round: false } => colors(p.surface_hover, p.error, p.error_text),
        }
    }

    fn pressed(self, over: Colors, p: &Palette) -> Colors {
        let back = match self {
            Self::Plain | Self::Quiet => p.surface_active,
            Self::Primary => p.primary_active,
            _ => over.back,
        };
        Colors { back, ..over }
    }

    fn disabled(self, rest: Colors, p: &Palette) -> Colors {
        let (back, line) = match self {
            Self::Bare => (rest.back, rest.line),
            Self::Primary if p.dark => (p.surface_secondary, p.border_subtle),
            _ => (p.surface_secondary, rest.line),
        };
        Colors {
            back,
            line,
            text: p.text_tertiary,
        }
    }
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    base: gpui_base::Button,
    look: Look,
    back: Option<Hsla>,
    line: Option<Hsla>,
    text: Option<Hsla>,
    radius: Pixels,
    border: bool,
    raised: bool,
    /// Something else draws what is behind it.
    chosen: bool,
    flat: bool,
    icon: Option<Icon>,
    icon_size: Pixels,
    gap: Pixels,
    children: Vec<AnyElement>,
    caret: bool,
    disabled: bool,
    loading: bool,
    selected: bool,
    tooltip: Option<SharedString>,
    on_click: Option<OnClick>,
    focus: Option<FocusHandle>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self {
            base: gpui_base::Button::new(id.clone())
                .relative()
                .flex_none()
                .font_family(FONT_BUTTON)
                .line_height(relative(1.25)),
            id,
            look: Look::Plain,
            back: None,
            line: None,
            text: None,
            radius: px(999.),
            border: true,
            raised: false,
            chosen: false,
            flat: false,
            icon: None,
            icon_size: px(16.),
            gap: px(8.),
            children: Vec::new(),
            caret: false,
            disabled: false,
            loading: false,
            selected: false,
            tooltip: None,
            on_click: None,
            focus: None,
        }
    }

    fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    pub fn secondary(self) -> Self {
        self.look(Look::Quiet)
    }

    pub fn primary(self) -> Self {
        self.look(Look::Primary)
    }

    pub fn danger(self) -> Self {
        self.look(Look::Danger)
    }

    /// Without a background and a border.
    pub fn ghost(self) -> Self {
        self.look(Look::Bare).border_0()
    }

    pub(super) fn round(self) -> Self {
        self.look(Look::Round)
    }

    /// Turns red under the pointer, for what throws changes away.
    pub fn discards(self) -> Self {
        let round = self.look.is_round();
        self.look(Look::Discard { round })
    }

    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn icon_size(mut self, size: Pixels) -> Self {
        self.icon_size = size;
        self
    }

    pub fn gap(mut self, gap: Pixels) -> Self {
        self.gap = gap;
        self
    }

    /// An arrow after the content, for a button that opens a menu.
    pub fn dropdown_caret(mut self, caret: bool) -> Self {
        self.caret = caret;
        self
    }

    /// Waits for something: turns, and cannot be pressed.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    /// Stays in its place under the pointer.
    pub fn flat(mut self) -> Self {
        self.flat = true;
        self
    }

    /// Over what is around it.
    pub fn raised(mut self, raised: bool) -> Self {
        self.raised = raised;
        self
    }

    /// The one of a row where the pointer changes nothing.
    pub(super) fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Its name for a screen reader.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.base = self.base.accessibility_label(label);
        self
    }

    pub fn on_click(
        mut self,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(on_click));
        self
    }

    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    // The colors, the border and the corners are of the part that moves, not
    // of the room the button takes.

    pub fn bg(mut self, color: Hsla) -> Self {
        self.back = Some(color);
        self
    }

    pub fn border_color(mut self, color: Hsla) -> Self {
        self.line = Some(color);
        self
    }

    pub fn text_color(mut self, color: Hsla) -> Self {
        self.text = Some(color);
        self
    }

    pub fn rounded(mut self, radius: Pixels) -> Self {
        self.radius = radius;
        self
    }

    pub fn border_0(mut self) -> Self {
        self.border = false;
        self
    }

    pub fn border_1(mut self) -> Self {
        self.border = true;
        self
    }
}

impl Disableable for Button {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Selectable for Button {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl StatefulInteractiveElement for Button {}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = *cx.palette();
        let (look, live) = (self.look, !self.disabled && !self.loading);
        let touch = ElementId::from((self.id.clone(), "touch"));
        let touched = Touched::new(touch, live, window, cx);

        let own = look.at_rest(&p);
        let rest = Colors {
            back: self.back.unwrap_or(own.back),
            line: self.line.unwrap_or(own.line),
            text: self.text.unwrap_or(own.text),
        };
        let colors = if self.loading {
            Colors {
                text: p.text_secondary,
                ..look.disabled(rest, &p)
            }
        } else if self.disabled {
            look.disabled(rest, &p)
        } else if self.chosen {
            rest
        } else {
            let over = look.under_pointer(rest, &p);
            let down = look.pressed(over, &p);
            let to = |rest, over, down| mix(mix(rest, over, touched.color), down, touched.press);
            Colors {
                back: to(rest.back, over.back, down.back),
                line: to(rest.line, over.line, down.line),
                text: to(rest.text, over.text, down.text),
            }
        };

        // What it was busy with has ended.
        let ended = ElementId::from((self.id.clone(), "ended"));
        let ended = since_change(ended, self.loading, false, motion::NORMAL, window, cx);
        let ended = if self.loading { 1. } else { ended };
        let settle = match ended {
            1.0.. => 0.,
            0.55.. => 0.035 * (1. - Curve::Smooth.at((ended - 0.55) / 0.45)),
            _ => -0.04 + 0.075 * Curve::Settle.at(ended / 0.55),
        };
        let faint = 0.72 + 0.28 * (ended / 0.55).min(1.);

        let border = if self.border { 1. } else { 0. };
        let (place, press) = (touched.place, touched.press);
        // A circle grows by 6% and shrinks to 92%. The others rise by a point
        // and shrink to 97%: their content stays as it is, because text of
        // another size would shake.
        let scale = match look.is_round() {
            true => 1. + 0.06 * place * (1. - press) - 0.08 * press,
            false => 1.,
        };
        let (grow_x, grow_y, rise) = match look {
            _ if self.flat || look == Look::Bare => (0., 0., 0.),
            _ if look.is_round() => {
                let grow = (scale - 1.) * 17.;
                (grow, grow, 0.)
            }
            _ => (
                -1.5 * press + 44. * settle,
                -0.5 * press + 16. * settle,
                place * (1. - press),
            ),
        };
        let lifts = live && !self.flat && !look.is_round() && look != Look::Bare;
        let shadow = if self.raised {
            p.shadow(Height::Low)
        } else if lifts && place > 0. {
            let strength = (place * (1. - press)).clamp(0., 1.);
            let mut shadow = p.shadow(Height::Low);
            for layer in &mut shadow {
                layer.color = layer.color.opacity(strength);
            }
            shadow
        } else {
            Vec::new()
        };
        let skin = div()
            .absolute()
            .left(px(-border - grow_x))
            .right(px(-border - grow_x))
            .top(px(-border - grow_y - rise))
            .bottom(px(-border - grow_y + rise))
            .rounded(self.radius)
            .bg(colors.back)
            .when(border > 0., |this| {
                this.border_1().border_color(colors.line)
            })
            .shadow(shadow);

        let focus = self.focus.unwrap_or_else(|| {
            let key = ElementId::from((self.id.clone(), "focus"));
            let focus = window.use_keyed_state(key, cx, |_, cx| cx.focus_handle());
            focus.read(cx).clone()
        });
        let outlined = focus.is_focused(window) && window.last_input_was_keyboard();
        let ring = outlined.then(|| {
            div()
                .absolute()
                .inset(px(-border - 4.))
                .rounded(self.radius)
                .border_2()
                .border_color(p.border_focus)
        });

        let icon_size = self.icon_size;
        let sign = if self.loading {
            Some(turning_of(icon_size, p.primary).into_any_element())
        } else {
            self.icon.map(|icon| {
                icon.size(icon_size)
                    .flex_none()
                    .when(scale != 1., |icon| {
                        icon.transform(Transformation::scale(size(scale, scale)))
                    })
                    .into_any_element()
            })
        };
        let content = h_flex()
            .relative()
            .top(px(-rise))
            .size_full()
            .min_w_0()
            .justify_center()
            .gap(self.gap)
            .whitespace_nowrap()
            .children(sign)
            .children(self.children)
            .when(self.caret, |this| {
                this.child(icon("caret-down").size(px(12.)).flex_none())
            });

        self.base
            // It holds the room of the border, that the skin draws.
            .when(self.border, |this| {
                this.border_1().border_color(transparent_black())
            })
            .map(|this| match self.disabled {
                true => this.cursor_not_allowed(),
                false => this.cursor_pointer(),
            })
            .when(faint < 1., |this| this.opacity(faint))
            .when(self.disabled && look.is_round(), |this| this.opacity(0.4))
            .text_color(colors.text)
            .track_focus(&focus)
            .disabled(!live)
            .child(skin)
            .children(ring)
            .child(content)
            .child(touched.sense(px(0.)))
            .when(live, |this| {
                this.on_any_mouse_down(|_, window, cx| {
                    // A press does not move the focus nor selects the text.
                    window.prevent_default();
                    gpui_base::GlobalState::suppress_text_selection(cx);
                })
            })
            .when_some(self.on_click.filter(|_| live), |this, on_click| {
                this.on_click(on_click)
            })
            .when_some(self.tooltip.filter(|_| !menu_open(cx)), |this, text| {
                this.tooltip(hint(text))
            })
    }
}
