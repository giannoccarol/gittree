//! Choice from a long list, with a search field.

use gpui::prelude::*;
use gpui::{App, Entity, SharedString, Window};
use gpui_component::IndexPath;
use gpui_component::select::{SearchableVec, SelectState};

pub type Picker = Entity<SelectState<SearchableVec<SharedString>>>;

pub fn branch_picker(
    names: impl IntoIterator<Item = String>,
    selected: &str,
    window: &mut Window,
    cx: &mut App,
) -> Picker {
    let names: Vec<SharedString> = names.into_iter().map(SharedString::from).collect();
    let index = names
        .iter()
        .position(|name| name.as_ref() == selected)
        .map(IndexPath::new);
    cx.new(|cx| SelectState::new(SearchableVec::new(names), index, window, cx).searchable(true))
}

pub fn picker_value(picker: &Picker, cx: &App) -> String {
    picker
        .read(cx)
        .selected_value()
        .map(|value| value.to_string())
        .unwrap_or_default()
}
