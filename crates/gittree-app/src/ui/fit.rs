//! Content that changes with the room it gets.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ElementId, GlobalElementId, InspectorElementId,
    LayoutId, Pixels, Style, Window, point, px, relative, size,
};

/// Shows the first of some versions that is not wider than the room, at its
/// right end. The last one is shown in any case.
pub struct Fit {
    height: Pixels,
    versions: Vec<AnyElement>,
}

/// The widest version comes first.
pub fn fit(height: Pixels, versions: impl IntoIterator<Item = AnyElement>) -> Fit {
    Fit {
        height,
        versions: versions.into_iter().collect(),
    }
}

impl Element for Fit {
    type RequestLayoutState = ();
    type PrepaintState = Option<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // All the room that the others leave.
        let mut style = Style {
            flex_grow: 1.,
            flex_shrink: 1.,
            flex_basis: relative(0.).into(),
            ..Style::default()
        };
        style.min_size.width = px(0.).into();
        style.size.height = self.height.into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let room = size(AvailableSpace::MaxContent, bounds.size.height.into());
        let mut versions = self.versions.drain(..).peekable();
        while let Some(mut version) = versions.next() {
            let taken = version.layout_as_root(room, window, cx);
            if taken.width <= bounds.size.width || versions.peek().is_none() {
                let above = (bounds.size.height - taken.height) / 2.;
                let origin = point(bounds.right() - taken.width, bounds.top() + above);
                version.prepaint_at(origin, window, cx);
                return Some(version);
            }
        }
        None
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        version: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(version) = version {
            version.paint(window, cx);
        }
    }
}
