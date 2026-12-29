//! The edges of the window, which carries its own buttons in the header.
//!
//! GPUI hides the title bar of the system wherever the desktop can draw the
//! shadow of the window. X11 without transparency is left out: there the bar
//! goes away and the edges react to the mouse thanks to this module.

use gpui::{AnyElement, Decorations, Window};

/// Whether the header has to show the window buttons.
pub fn draws_buttons(window: &Window) -> bool {
    if cfg!(target_os = "macos") {
        return false;
    }
    let own_frame = matches!(window.window_decorations(), Decorations::Client { .. });
    cfg!(windows) || own_frame || plain::x11_window(window).is_some()
}

/// Called once, when the window opens.
pub fn hide_title_bar(window: &Window) {
    if let Some(id) = plain::x11_window(window)
        && let Err(error) = plain::hide_title_bar(id)
    {
        log::warn!("Could not hide the title bar: {error}");
    }
}

/// Where the mouse resizes a window that has no frame at all.
pub fn resize_edges(window: &Window) -> Vec<AnyElement> {
    let own_frame = matches!(window.window_decorations(), Decorations::Client { .. });
    let fixed = own_frame || window.is_maximized() || window.is_fullscreen();
    if fixed || plain::x11_window(window).is_none() {
        return Vec::new();
    }
    plain::resize_edges()
}

#[cfg(target_os = "linux")]
mod plain {
    use gpui::{
        AnyElement, CursorStyle, InteractiveElement, IntoElement, MouseButton, ResizeEdge, Styled,
        Window, div, px,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, PropMode};
    use x11rb::wrapper::ConnectionExt as _;

    const EDGE: f32 = 5.;
    const CORNER: f32 = 12.;

    pub fn x11_window(window: &Window) -> Option<u32> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
            _ => None,
        }
    }

    pub fn hide_title_bar(window: u32) -> Result<(), Box<dyn std::error::Error>> {
        let (connection, _) = x11rb::connect(None)?;
        let hints = connection
            .intern_atom(false, b"_MOTIF_WM_HINTS")?
            .reply()?
            .atom;
        // Only the second field, "decorations", is meant: none.
        let value = [1 << 1, 0, 0, 0, 0];
        connection
            .change_property32(PropMode::REPLACE, window, hints, hints, &value)?
            .check()?;
        connection.flush()?;
        Ok(())
    }

    pub fn resize_edges() -> Vec<AnyElement> {
        let zone = |edge: ResizeEdge, cursor| {
            div()
                .absolute()
                .cursor(cursor)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cx.stop_propagation();
                    window.start_window_resize(edge);
                })
                .occlude()
        };
        let (edge, corner) = (px(EDGE), px(CORNER));
        let across = |it, cursor| zone(it, cursor).h(edge).left(corner).right(corner);
        let along = |it, cursor| zone(it, cursor).w(edge).top(corner).bottom(corner);
        let angle = |it, cursor| zone(it, cursor).size(px(EDGE * 1.5));
        let (up_down, left_right) = (CursorStyle::ResizeUpDown, CursorStyle::ResizeLeftRight);
        let (falling, rising) = (
            CursorStyle::ResizeUpLeftDownRight,
            CursorStyle::ResizeUpRightDownLeft,
        );
        [
            across(ResizeEdge::Top, up_down).top_0(),
            across(ResizeEdge::Bottom, up_down).bottom_0(),
            along(ResizeEdge::Left, left_right).left_0(),
            along(ResizeEdge::Right, left_right).right_0(),
            angle(ResizeEdge::TopLeft, falling).top_0().left_0(),
            angle(ResizeEdge::TopRight, rising).top_0().right_0(),
            angle(ResizeEdge::BottomLeft, rising).bottom_0().left_0(),
            angle(ResizeEdge::BottomRight, falling).bottom_0().right_0(),
        ]
        .map(IntoElement::into_any_element)
        .into()
    }
}

#[cfg(not(target_os = "linux"))]
mod plain {
    use gpui::{AnyElement, Window};

    pub fn x11_window(_: &Window) -> Option<u32> {
        None
    }

    pub fn hide_title_bar(_: u32) -> Result<(), Box<dyn std::error::Error>> {
        Ok(())
    }

    pub fn resize_edges() -> Vec<AnyElement> {
        Vec::new()
    }
}
