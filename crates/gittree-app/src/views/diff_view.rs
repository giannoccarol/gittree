//! Shows the files of a patch.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, EventEmitter, FontWeight, Hsla, ListAlignment,
    ListOffset, ListState, Pixels, SharedString, StyledText, TextLayout, Window, canvas, div, fill,
    list, point, px, relative,
};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};
use std::collections::HashSet;
use std::ops::Range;
use std::time::{Duration, Instant};

use crate::assets::icon;
use crate::diff::{DiffFile, DiffRow, FileState, RowKind, SplitRow, split_rows};
use crate::i18n::t;
use crate::preferences::Preferences;
use crate::theme::{ActivePalette, RADIUS, RADIUS_SMALL, mono};
use crate::tr;
use crate::ui::motion::{self, Curve, mix};
use crate::ui::{
    ContextMenu, caret, empty_state, hint, loading, menu_item, reachable, reacting,
    small_icon_button, small_pill,
};

/// Width of a digit of the numbers.
const DIGIT: f32 = 5.7;
/// The corners of what is inside the border of a card.
const INNER_RADIUS: Pixels = px(11.);

#[derive(Debug, Clone)]
pub enum DiffEvent {
    /// The button of a hunk, with its identifier.
    Hunk(String),
    /// The AI button of a file.
    Explain(String),
    /// A line to comment.
    Comment { path: String, line: u64, old: bool },
}

impl EventEmitter<DiffEvent> for DiffView {}

enum Content {
    /// An icon and a text in place of the files.
    Message(&'static str, SharedString),
    Loading,
    Files,
}

enum Line {
    File(usize),
    Row(u32, u32, Option<u32>),
    Split(u32, SplitRow),
    /// End of a file card.
    End,
}

pub struct DiffView {
    content: Content,
    pub files: Vec<DiffFile>,
    lines: Vec<Line>,
    /// Files shown only with their name.
    closed: HashSet<usize>,
    state: ListState,
    digits: usize,
    split: bool,
    /// It has the whole window.
    wide: bool,
    /// Side by side whatever the preference says.
    always_split: bool,
    entrance: Entrance,
    /// The file somebody jumped to, marked for a moment.
    marked: Option<usize>,
    /// Text of the button of each hunk.
    pub hunk_action: Option<SharedString>,
    pub explain: bool,
    pub comments: bool,
    /// Whether each file has its name on top.
    pub headers: bool,
    /// Only the rows: the view around draws the name and the frame.
    pub bare: bool,
}

impl DiffView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Preferences>(|this, cx| {
            this.update_layout(cx);
            cx.notify();
        })
        .detach();
        Self {
            content: Content::Message("cursor-click", t("details.placeholder")),
            files: Vec::new(),
            lines: Vec::new(),
            closed: HashSet::new(),
            state: ListState::new(0, ListAlignment::Top, px(400.)),
            digits: 3,
            split: Preferences::get(cx).split_diff,
            wide: false,
            always_split: false,
            entrance: Entrance::new(motion::NORMAL, Duration::from_millis(35), 6),
            marked: None,
            hunk_action: None,
            explain: false,
            comments: false,
            headers: true,
            bare: false,
        }
    }

    pub fn is_split(&self) -> bool {
        self.split
    }

    pub fn show_message(&mut self, icon: &'static str, text: SharedString, cx: &mut Context<Self>) {
        self.content = Content::Message(icon, text);
        // Not `clear`: the room of a long diff would stay taken.
        self.files = Vec::new();
        self.lines = Vec::new();
        self.state.reset(0);
        cx.notify();
    }

    pub fn show_loading(&mut self, cx: &mut Context<Self>) {
        self.content = Content::Loading;
        cx.notify();
    }

    pub fn show_files(&mut self, files: Vec<DiffFile>, cx: &mut Context<Self>) {
        if files.is_empty() {
            return self.show_message("check-circle", t("details.noChanges"), cx);
        }
        let generated = files
            .iter()
            .enumerate()
            .filter(|(_, file)| file.is_generated());
        self.closed = generated.map(|(index, _)| index).collect();
        self.marked = None;
        let numbers = files
            .iter()
            .flat_map(|file| &file.rows)
            .filter_map(|row| row.old.max(row.new));
        self.digits = numbers.max().unwrap_or(0).to_string().len().max(3);
        self.files = files;
        self.split = self.wants_split(cx);
        self.content = Content::Files;
        self.rebuild(cx);
        self.state.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
    }

    /// A wide view has larger text, and starts side by side.
    pub fn set_wide(&mut self, wide: bool, cx: &mut Context<Self>) {
        self.wide = wide;
        self.always_split = wide;
        self.update_layout(cx);
        self.state.remeasure();
    }

    /// Somebody chose the layout: from now on it is the one of the preferences.
    pub fn use_preference(&mut self, cx: &mut Context<Self>) {
        self.always_split = false;
        self.update_layout(cx);
    }

    /// The hunks of a changed file, with their buttons, are never split.
    fn wants_split(&self, cx: &App) -> bool {
        self.headers && (self.always_split || Preferences::get(cx).split_diff)
    }

    /// The files come in from below. Not in a long patch, as in 1.x.
    pub fn arrive(&mut self, cx: &mut Context<Self>) {
        const LONG: usize = 1200;
        if self.files.iter().map(|file| file.rows.len()).sum::<usize>() <= LONG {
            self.entrance.start(cx);
            cx.notify();
        }
    }

    fn update_layout(&mut self, cx: &mut Context<Self>) {
        let split = self.wants_split(cx);
        if split != self.split {
            self.split = split;
            self.rebuild(cx);
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let open = self.files.iter().enumerate();
        let open = open.filter(|(index, _)| !self.closed.contains(index));
        let rows: usize = open.map(|(_, file)| file.rows.len()).sum();
        // The room of the diff before is given back.
        self.lines = Vec::with_capacity(rows + self.files.len() * 2);
        for (index, file) in (0..).zip(&self.files) {
            if self.headers {
                self.lines.push(Line::File(index as usize));
            }
            if self.closed.contains(&(index as usize)) {
                self.lines.push(Line::End);
                continue;
            }
            if self.split {
                let rows = split_rows(&file.rows).into_iter();
                self.lines.extend(rows.map(|row| Line::Split(index, row)));
            } else {
                let mut hunk = 0;
                for (place, row) in (0..).zip(&file.rows) {
                    let is_hunk = row.kind == RowKind::Hunk;
                    self.lines
                        .push(Line::Row(index, place, is_hunk.then_some(hunk)));
                    hunk += u32::from(is_hunk);
                }
            }
            if self.headers {
                self.lines.push(Line::End);
            }
        }
        let top = self.state.logical_scroll_top();
        self.state.reset(self.lines.len());
        if top.item_ix < self.lines.len() {
            self.state.scroll_to(top);
        }
        cx.notify();
    }

    fn toggle(&mut self, file: usize, cx: &mut Context<Self>) {
        if !self.closed.remove(&file) {
            self.closed.insert(file);
        }
        self.rebuild(cx);
    }

    pub fn scroll_to_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter().position(|file| file.path == path) else {
            return;
        };
        if self.closed.remove(&file) {
            self.rebuild(cx);
        }
        let line = self
            .lines
            .iter()
            .position(|line| matches!(line, Line::File(it) if *it == file));
        if let Some(item_ix) = line {
            self.state.scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(0.),
            });
            self.marked = Some(file);
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.marked == Some(file) {
                        this.marked = None;
                        cx.notify();
                    }
                });
            })
            .detach();
            cx.notify();
        }
    }

    /// Room at the sides, over the first file and under the last one.
    fn margins(&self) -> (f32, f32, f32) {
        if self.bare {
            (0., 0., 0.)
        } else if self.wide {
            (24., 20., 24.)
        } else {
            (12., 12., 12.)
        }
    }

    /// Letters, lines and least height of the rows of code.
    fn sizes(&self) -> (f32, f32, f32) {
        if self.wide {
            (13., 22.1, 24.1)
        } else {
            (12., 17.4, 22.)
        }
    }

    fn row(&self, file: u32, row: u32) -> &DiffRow {
        &self.files[file as usize].rows[row as usize]
    }

    fn line(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (side, top, bottom) = self.margins();
        let last = index + 1 == self.lines.len();
        let next = self.lines.get(index + 1);
        // The last row of a card has its corners.
        let ends = !self.bare && matches!(next, Some(Line::End));
        let element = match self.lines.get(index) {
            Some(Line::File(_) | Line::End) if self.bare => return div().into_any_element(),
            Some(Line::File(file)) => self.file_header(*file, cx),
            Some(&Line::Row(file, row, hunk)) => {
                let (row, file) = (self.row(file, row), file as usize);
                let element = match row.kind {
                    RowKind::Hunk => self.hunk(index, file, row, hunk, cx),
                    RowKind::Binary => self.note(index, file, &t("details.binaryFile"), cx),
                    RowKind::Note => self.note(index, file, &self.files[file].shown(row), cx),
                    _ => self.unified(index, file, row, ends, cx),
                };
                let part = last || matches!(next, Some(Line::Row(_, _, Some(_))));
                self.in_card(file, element, ends, part, cx)
            }
            Some(&Line::Split(place, row)) => {
                let file = place as usize;
                let side = |row: Option<u32>| row.map(|row| self.row(place, row));
                let element = match row {
                    SplitRow::Full(row) => {
                        let row = self.row(place, row);
                        match row.kind {
                            RowKind::Hunk => self.hunk(index, file, row, None, cx),
                            RowKind::Binary => self.note(index, file, &t("details.binaryFile"), cx),
                            _ => self.note(index, file, &self.files[file].shown(row), cx),
                        }
                    }
                    SplitRow::Pair(left, right) => h_flex()
                        .items_stretch()
                        .w_full()
                        .child(self.half(index, file, side(left), true, ends, cx))
                        .child(self.half(index, file, side(right), false, ends, cx))
                        .into_any_element(),
                };
                self.in_card(file, element, ends, false, cx)
            }
            Some(Line::End) => {
                let room = if last { bottom } else { 12. };
                return div().h(px(room)).into_any_element();
            }
            None => return div().into_any_element(),
        };
        // All the rows of a file come in together, as one card.
        let part = match self.lines.get(index) {
            Some(Line::File(file)) => self.entrance.part(*file, cx),
            Some(Line::Row(file, ..) | Line::Split(file, _)) => {
                self.entrance.part(*file as usize, cx)
            }
            _ => 1.,
        };
        // The list ignores the margins of its rows, so the space is padding.
        div()
            .px(px(side))
            .when(index == 0, |this| this.pt(px(top)))
            .when(last, |this| this.pb(px(bottom)))
            .child(come_in(div(), part).child(element))
            .into_any_element()
    }

    /// The piece of the card of a file around one of its rows. Without the
    /// names of the files there are no cards, only a line under each hunk.
    fn in_card(
        &self,
        file: usize,
        element: AnyElement,
        ends: bool,
        hunk_ends: bool,
        cx: &App,
    ) -> AnyElement {
        if self.bare {
            return element;
        }
        let p = cx.palette();
        let area = div()
            .relative()
            .border_color(p.border_subtle)
            .child(element);
        if !self.headers {
            return area
                .when(hunk_ends, |this| this.border_b_1())
                .into_any_element();
        }
        area.border_l_1()
            .border_r_1()
            .when(ends, |this| this.border_b_1().rounded_b(RADIUS))
            .bg(p.surface_primary)
            .children(self.mark(file, false, ends, cx))
            .into_any_element()
    }

    /// The line around the file somebody jumped to, in the pieces of its card.
    fn mark(&self, file: usize, first: bool, last: bool, cx: &App) -> Option<impl IntoElement> {
        let color = cx.palette().border_focus;
        (self.marked == Some(file)).then(|| {
            div()
                .absolute()
                .left(px(-1.))
                .right(px(-1.))
                .top(px(if first { -1. } else { 0. }))
                .bottom(px(if last { -1. } else { 0. }))
                .border_l_2()
                .border_r_2()
                .border_color(color)
                .when(first, |this| this.border_t_2().rounded_t(RADIUS))
                .when(last, |this| this.border_b_2().rounded_b(RADIUS))
        })
    }

    fn file_header(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let file = &self.files[index];
        let open = !self.closed.contains(&index);
        let (folder, name) = match file.path.rsplit_once('/') {
            Some((folder, name)) => (format!("{folder}/"), name.to_owned()),
            None => (String::new(), file.path.clone()),
        };
        let path = file.path.clone();
        let tooltip = match &file.old_path {
            Some(old) => format!("{old} → {path}"),
            None => path.clone(),
        };
        let more = |id: &'static str, text: String| {
            div()
                .id(id)
                .flex_none()
                .max_w(relative(0.4))
                .truncate()
                .text_color(p.text_tertiary)
                .child(text)
        };
        let header = reachable(h_flex().id(("file", index)), cx)
            .relative()
            .group("file")
            // The borders are part of it.
            .h(px(if open { 37. } else { 38. }))
            .px(px(12.))
            .gap(px(8.))
            .border_1()
            .border_color(p.border_subtle)
            .rounded_t(RADIUS)
            .when(!open, |this| this.rounded_b(RADIUS))
            .font_family(mono(cx))
            .text_size(px(11.))
            .cursor_pointer()
            .child(caret(open).text_color(p.text_tertiary))
            .child(state_icon(file.state, 20., cx))
            .child(
                h_flex()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(p.text_tertiary)
                            .child(folder),
                    )
                    .child(div().flex_none().font_weight(FontWeight::BOLD).child(name)),
            )
            .when_some(file.old_path.clone(), |this, old| {
                this.child(more(
                    "renamed",
                    tr!("details.renamedFrom", path = old).to_string(),
                ))
            })
            .when_some(file.mode_change.clone(), |this, (old, new)| {
                this.child(
                    more("mode", format!("{old} → {new}")).tooltip(hint(t("details.modeChanged"))),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .ml_auto()
                    .gap(px(8.))
                    .child(line_counts(file.additions, file.deletions, cx))
                    .when(self.explain, |this| {
                        this.child(
                            small_icon_button(("explain", index), "sparkle", t("details.aiBlame"))
                                .icon_size(px(11.))
                                .text_color(p.text_link)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(DiffEvent::Explain(path.clone()));
                                })),
                        )
                    }),
            )
            .children(self.mark(index, true, !open, cx))
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)));
        reacting(("file", index), header, move |header, touched| {
            header.bg(mix(p.surface_secondary, p.surface_hover, touched.color))
        })
        .into_any_element()
    }

    fn hunk(
        &self,
        index: usize,
        file: usize,
        row: &DiffRow,
        place: Option<u32>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = *cx.palette();
        let title = self.files[file].shown(row).into_owned();
        if self.headers {
            let (text, line, height) = self.sizes();
            return self
                .bare_row(index, file, cx)
                .min_h(px(height))
                .bg(p.diff_hunk)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .py(px(1.))
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(px(text))
                        .line_height(px(line))
                        .text_color(p.info)
                        .child(title),
                )
                .into_any_element();
        }
        let id = place
            .and_then(|place| self.files[file].hunks.get(place as usize))
            .cloned();
        let action = self.hunk_action.clone().zip(id);
        h_flex()
            .min_h(px(38.))
            .px(px(12.))
            .py(px(4.))
            .gap(px(12.))
            .bg(p.diff_hunk)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .child(title),
            )
            .when_some(action, |this, (label, id)| {
                this.child(
                    small_pill(SharedString::from(id.clone()), label).on_click(cx.listener(
                        move |_, _, _, cx| {
                            cx.emit(DiffEvent::Hunk(id.clone()));
                        },
                    )),
                )
            })
            .into_any_element()
    }

    /// A row that is not of code. The columns of the numbers go through it.
    fn bare_row(&self, index: usize, file: usize, cx: &Context<Self>) -> gpui::Div {
        h_flex()
            .items_stretch()
            .w_full()
            .px(px(8.))
            .child(self.number((index, file), None, true, cx))
            .child(self.number((index, file), None, false, cx).mr(px(8.)))
    }

    fn note(&self, index: usize, file: usize, text: &str, cx: &Context<Self>) -> AnyElement {
        let (_, _, height) = self.sizes();
        self.bare_row(index, file, cx)
            .min_h(px(height))
            .pt(px(4.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .py(px(1.))
                    .text_size(px(11.))
                    .line_height(px(if self.wide { 18.7 } else { 16. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.palette().text_tertiary)
                    .child(text.to_owned()),
            )
            .into_any_element()
    }

    /// The number of a line. A click starts a comment where the view allows it.
    fn number(
        &self,
        (index, file): (usize, usize),
        number: Option<u32>,
        old: bool,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let p = *cx.palette();
        let commented = number.filter(|_| self.comments);
        #[expect(clippy::cast_precision_loss, reason = "a number of digits")]
        let width = self.digits as f32 * DIGIT + 20.;
        div()
            .id((if old { "number-old" } else { "number-new" }, index))
            .flex_none()
            .w(px(width))
            .px(px(7.))
            .border_r_1()
            .border_color(p.border_subtle)
            .text_right()
            .font_family(mono(cx))
            .text_size(px(9.5))
            .line_height(px(if self.wide { 16.2 } else { 13.8 }))
            .text_color(p.text_tertiary)
            .children(number.map(|number| number.to_string()))
            .when_some(commented, |this, line| {
                let path = self.files[file].path.clone();
                this.cursor_pointer()
                    .hover(move |style| style.bg(p.signal_soft).text_color(p.signal))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let (path, line) = (path.clone(), u64::from(line));
                        cx.emit(DiffEvent::Comment { path, line, old });
                    }))
            })
    }

    fn unified(
        &self,
        index: usize,
        file: usize,
        row: &DiffRow,
        ends: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let line = h_flex()
            .id(("line", index))
            .group("line")
            .items_stretch()
            .w_full()
            .min_h(px(self.sizes().2))
            .px(px(8.))
            .when(ends, |this| this.rounded_b(INNER_RADIUS))
            .bg(line_colors(row.kind, cx).0)
            .child(self.number((index, file), row.old, true, cx))
            .child(self.number((index, file), row.new, false, cx).mr(px(8.)))
            .child(self.code_line(file, row, cx));
        self.with_actions(line, index, file, row, row.new.is_none(), cx)
    }

    fn half(
        &self,
        index: usize,
        file: usize,
        row: Option<&DiffRow>,
        old: bool,
        ends: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let number = row.and_then(|row| if old { row.old } else { row.new });
        let line = h_flex()
            .id((if old { "old" } else { "new" }, index))
            .group("line")
            .items_stretch()
            .flex_1()
            .min_w_0()
            .min_h(px(self.sizes().2))
            .px(px(8.))
            .when(old, |this| {
                this.border_r_1().border_color(cx.palette().border_subtle)
            })
            .when(ends && old, |this| this.rounded_bl(INNER_RADIUS))
            .when(ends && !old, |this| this.rounded_br(INNER_RADIUS))
            .child(self.number((index, file), number, old, cx).mr(px(8.)));
        match row {
            Some(row) => {
                let line = line
                    .bg(line_colors(row.kind, cx).0)
                    .child(self.code_line(file, row, cx));
                self.with_actions(line, index, file, row, old, cx)
            }
            None => line.into_any_element(),
        }
    }

    /// Copy, and a comment where the view allows it.
    fn with_actions(
        &self,
        line: gpui::Stateful<gpui::Div>,
        index: usize,
        file: usize,
        row: &DiffRow,
        old: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let text: SharedString = self.files[file].text(row).to_owned().into();
        let number = if old { row.old } else { row.new };
        let line = line.when(self.comments && number.is_some(), |this| {
            let path = self.files[file].path.clone();
            let id = (if old { "comment-old" } else { "comment-new" }, index);
            this.child(
                div()
                    .flex_none()
                    .invisible()
                    .group_hover("line", |style| style.visible())
                    .child(
                        small_icon_button(id, "chat-text", t("pullRequests.addInline"))
                            .size(px(20.))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let line = u64::from(number.unwrap_or_default());
                                cx.emit(DiffEvent::Comment {
                                    path: path.clone(),
                                    line,
                                    old,
                                });
                            })),
                    ),
            )
        });
        line.context_menu(move |menu, _, _| {
            let text = text.clone();
            menu.item(menu_item(
                "copy",
                t("details.copyLine"),
                None,
                move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_string())),
            ))
        })
        .into_any_element()
    }

    fn code_line(&self, file: usize, row: &DiffRow, cx: &App) -> impl IntoElement + use<> {
        let (_, color, word) = line_colors(row.kind, cx);
        let (size, line, _) = self.sizes();
        let sign = match row.kind {
            RowKind::Added => "+",
            RowKind::Removed => "-",
            _ => "",
        };
        // In the hunks of a changed file the sign is the first letter of the line.
        let letter = size * 0.6;
        let sign_width = if self.headers { letter * 1.5 } else { letter };
        let marks = row
            .changed
            .clone()
            .filter(|_| Preferences::get(cx).word_diff);
        let text = StyledText::new(self.files[file].shown(row).into_owned());
        let layout = text.layout().clone();
        h_flex()
            .flex_1()
            .min_w_0()
            .items_start()
            .py(px(1.))
            .font_family(mono(cx))
            .text_size(px(size))
            .line_height(px(line))
            .text_color(color)
            .child(
                div()
                    .flex_none()
                    .w(px(sign_width))
                    .text_center()
                    .child(sign),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .children(marks.map(|range| {
                        let range = range.start as usize..range.end as usize;
                        changed_words(layout, range, size, word)
                    }))
                    .child(text),
            )
    }

    /// The hunk at the top of the view, with its button.
    fn pinned_hunk(&self, top: ListOffset, cx: &Context<Self>) -> Option<AnyElement> {
        let hunk = |line: &Line| match line {
            Line::Row(file, row, Some(place)) => Some((*file, *row, *place)),
            _ => None,
        };
        let shown = self.lines.get(..=top.item_ix)?;
        let (side, room, _) = self.margins();
        let over = if top.item_ix == 0 { room } else { 0. };
        if hunk(shown.last()?).is_some() && top.offset_in_item <= px(over) {
            return None;
        }
        let (file, row, place) = shown.iter().rev().find_map(hunk)?;
        let header = div()
            .id("pinned")
            .absolute()
            .top_0()
            .left(px(side))
            .right(px(side))
            .occlude()
            .child(self.hunk(
                top.item_ix,
                file as usize,
                self.row(file, row),
                Some(place),
                cx,
            ));
        Some(header.into_any_element())
    }

    /// The header of the file whose lines fill the top of the view.
    fn pinned_header(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.bare {
            return None;
        }
        let top = self.state.logical_scroll_top();
        if !self.headers {
            return self.pinned_hunk(top, cx);
        }
        let (side, room, _) = self.margins();
        let over = if top.item_ix == 0 { room } else { 0. };
        let file = match self.lines.get(top.item_ix)? {
            Line::Row(file, ..) | Line::Split(file, _) => *file as usize,
            Line::File(file) if top.offset_in_item > px(over) => *file,
            _ => return None,
        };
        // With its own name: the row under it is on the screen too for a while.
        let header = div()
            .id("pinned")
            .absolute()
            .top_0()
            .left(px(side))
            .right(px(side));
        Some(header.child(self.file_header(file, cx)).into_any_element())
    }
}

/// The color behind the words that changed. It is painted here because the one
/// of the text would be as high as the line and without corners.
fn changed_words(
    text: TextLayout,
    range: Range<usize>,
    size: f32,
    color: Hsla,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let ends = text
                .position_for_index(range.start)
                .zip(text.position_for_index(range.end));
            let Some((from, to)) = ends else {
                return;
            };
            let (line, area) = (text.line_height(), text.bounds());
            let height = px((size * 1.385).round_ties_even());
            let mut top = from.y;
            // One piece for each line of a text that goes on.
            while top <= to.y {
                let left = if top == from.y { from.x } else { area.left() };
                let right = if top + line > to.y {
                    to.x
                } else {
                    area.right()
                };
                let corner = point(left, top + (line - height) / 2.);
                let piece = Bounds::new(corner, gpui::size(right - left, height));
                window.paint_quad(fill(piece, color).corner_radii(px(2.)));
                top += line;
            }
        },
    )
    .absolute()
    .size_full()
}

/// Background, text and marked words of a line.
fn line_colors(kind: RowKind, cx: &App) -> (Hsla, Hsla, Hsla) {
    let p = cx.palette();
    match kind {
        RowKind::Added => (p.diff_add_line, p.diff_add_text, p.diff_add_bg),
        RowKind::Removed => (p.diff_del_line, p.diff_del_text, p.diff_del_bg),
        _ => (
            gpui::transparent_black(),
            p.text_secondary,
            gpui::transparent_black(),
        ),
    }
}

pub fn state_icon(state: FileState, size: f32, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    let (name, background, color) = match state {
        FileState::Added => ("plus", p.success_soft, p.success_text),
        FileState::Removed => ("minus", p.error_soft, p.error_text),
        FileState::Renamed => ("arrows-left-right", p.warning_soft, p.warning_text),
        FileState::Modified => ("pencil-simple", p.surface_tertiary, p.text_tertiary),
    };
    let label = t(match state {
        FileState::Added => "details.fileAdded",
        FileState::Removed => "details.fileDeleted",
        FileState::Renamed => "details.fileRenamed",
        FileState::Modified => "details.fileModified",
    });
    div()
        .id("state")
        .tooltip(hint(label))
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_SMALL)
        .bg(background)
        .child(icon(name).size(px(11.)).text_color(color))
}

pub fn line_counts(additions: usize, deletions: usize, cx: &App) -> gpui::Div {
    let p = cx.palette();
    h_flex()
        .flex_none()
        .gap(px(8.))
        .font_family(mono(cx))
        .text_size(px(11.))
        .when(additions > 0, |this| {
            this.child(
                div()
                    .text_color(p.success_text)
                    .child(format!("+{additions}")),
            )
        })
        .when(deletions > 0, |this| {
            this.child(
                div()
                    .text_color(p.error_text)
                    .child(format!("−{deletions}")),
            )
        })
}

/// Pieces that come in one after the other, once for each new content. The time
/// is kept here and not in the pieces, so a row that a scroll brings into view
/// does not come in again.
#[derive(Clone, Copy)]
pub(super) struct Entrance {
    since: Option<Instant>,
    time: Duration,
    /// Between a piece and the next one.
    step: Duration,
    /// From this piece on they come together.
    last: usize,
}

impl Entrance {
    pub const fn new(time: Duration, step: Duration, last: usize) -> Self {
        Self {
            since: None,
            time,
            step,
            last,
        }
    }

    pub fn start(&mut self, cx: &App) {
        self.since = (!cx.reduce_motion()).then(|| cx.background_executor().now());
    }

    fn wait(&self, index: usize) -> Duration {
        self.step * u32::try_from(index.min(self.last)).unwrap_or_default()
    }

    /// Asks for another frame until all the pieces are in their place.
    pub fn go_on(&mut self, window: &Window, cx: &App) {
        let Some(since) = self.since else {
            return;
        };
        let passed = cx.background_executor().now() - since;
        if passed < self.wait(self.last) + self.time {
            window.request_animation_frame();
        } else {
            self.since = None;
        }
    }

    /// How far a piece has come, from 0 to 1.
    pub fn part(&self, index: usize, cx: &App) -> f32 {
        self.since.map_or(1., |since| {
            self.part_after(cx.background_executor().now() - since, index)
        })
    }

    fn part_after(&self, passed: Duration, index: usize) -> f32 {
        let moving = passed.saturating_sub(self.wait(index));
        let part = moving.as_secs_f32() / self.time.as_secs_f32();
        if part < 1. {
            Curve::Settle.at(part)
        } else {
            1.
        }
    }
}

/// An element on its way up to its place.
pub(super) fn come_in<E: Styled + FluentBuilder>(element: E, part: f32) -> E {
    element.when(part < 1., |this| {
        this.relative().top(px(12. * (1. - part))).opacity(part)
    })
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.go_on(window, cx);
        match &self.content {
            Content::Message(name, text) => empty_state(name, text.clone(), cx).into_any_element(),
            Content::Loading => loading(t("details.loading"), cx).into_any_element(),
            Content::Files => {
                // Two columns need more room than the narrow panel has.
                let slides = self.split && !self.wide;
                let page = div()
                    .relative()
                    .size_full()
                    .when(slides, |this| this.min_w(px(544.)))
                    .child(
                        list(
                            self.state.clone(),
                            cx.processor(|this, index, window, cx| this.line(index, window, cx)),
                        )
                        .size_full(),
                    )
                    .children(self.pinned_header(cx));
                v_flex()
                    .id("diff")
                    .relative()
                    .size_full()
                    .child(
                        div()
                            .id("diff-columns")
                            .size_full()
                            .when(slides, |this| {
                                this.overflow_x_scroll().restrict_scroll_to_axis()
                            })
                            .child(page),
                    )
                    .vertical_scrollbar(&self.state)
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_come_in_one_after_the_other_and_stay() {
        let ms = Duration::from_millis;
        let entrance = Entrance::new(ms(280), ms(35), 6);
        assert_eq!(entrance.part_after(ms(0), 0), 0.);
        let halfway = entrance.part_after(ms(140), 0);
        assert!(halfway > entrance.part_after(ms(140), 2));
        assert_eq!(entrance.part_after(ms(200), 6), 0., "a piece waits");
        assert_eq!(entrance.part_after(ms(280), 0), 1.);
        // The ones far down do not wait longer than the seventh.
        assert_eq!(entrance.part_after(ms(490), 400), 1.);
    }
}
