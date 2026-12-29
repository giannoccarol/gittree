//! Shows the files of a patch.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, EventEmitter, FontWeight, HighlightStyle, Hsla,
    ListAlignment, ListOffset, ListState, SharedString, StyledText, Window, div, list, px,
};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};
use std::collections::HashSet;
use std::sync::Arc;

use crate::assets::icon;
use crate::diff::{DiffFile, DiffRow, FileState, RowKind, SplitRow, parse_patch, split_rows};
use crate::i18n::t;
use crate::preferences::Preferences;
use crate::theme::{ActivePalette, RADIUS, mono};
use crate::tr;
use crate::ui::{
    ContextMenu, caret, empty_state, hint, loading, menu_item, small_icon_button, small_pill,
};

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
    Row(usize, Arc<DiffRow>, Option<usize>),
    Split(usize, SplitRow),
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
    /// The file somebody jumped to, marked for a moment.
    marked: Option<usize>,
    /// Text of the button of each hunk.
    pub hunk_action: Option<SharedString>,
    pub explain: bool,
    pub comments: bool,
    /// Whether each file has its name on top.
    pub headers: bool,
    /// Whoever shows it draws the frame and the name of the only file.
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
            digits: 2,
            split: Preferences::get(cx).split_diff,
            wide: false,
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
        self.files.clear();
        self.lines.clear();
        self.state.reset(0);
        cx.notify();
    }

    pub fn show_loading(&mut self, cx: &mut Context<Self>) {
        self.content = Content::Loading;
        cx.notify();
    }

    pub fn show_patch(&mut self, patch: &str, cx: &mut Context<Self>) {
        self.show_files(parse_patch(patch), cx);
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
        self.digits = numbers.max().unwrap_or(0).to_string().len().max(2);
        self.files = files;
        self.split = self.wants_split(cx);
        self.content = Content::Files;
        self.rebuild(cx);
        self.state.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
    }

    /// Side by side whatever the preference says, for a wide view.
    pub fn set_wide(&mut self, wide: bool, cx: &mut Context<Self>) {
        self.wide = wide;
        self.update_layout(cx);
    }

    /// The hunks of a changed file, with their buttons, are never split.
    fn wants_split(&self, cx: &App) -> bool {
        self.headers && (self.wide || Preferences::get(cx).split_diff)
    }

    fn update_layout(&mut self, cx: &mut Context<Self>) {
        let split = self.wants_split(cx);
        if split != self.split {
            self.split = split;
            self.rebuild(cx);
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.lines.clear();
        for (index, file) in self.files.iter().enumerate() {
            if self.headers {
                self.lines.push(Line::File(index));
            }
            if self.closed.contains(&index) {
                self.lines.push(Line::End);
                continue;
            }
            if self.split {
                self.lines.extend(
                    split_rows(&file.rows)
                        .into_iter()
                        .map(|row| Line::Split(index, row)),
                );
            } else {
                let mut hunk = 0;
                for row in &file.rows {
                    let is_hunk = row.kind == RowKind::Hunk;
                    self.lines
                        .push(Line::Row(index, row.clone(), is_hunk.then_some(hunk)));
                    hunk += usize::from(is_hunk);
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

    fn line(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let first = index == 0;
        // The list ignores the margins of its rows, so the space is padding.
        let sides = |element: AnyElement| {
            if self.bare {
                return element;
            }
            let area = div()
                .when(first, |this| this.border_t_1())
                .border_l_1()
                .border_r_1()
                .border_color(p.border_subtle)
                .bg(p.surface_primary)
                .child(element);
            div()
                .px(px(12.))
                .when(first, |this| this.pt(px(12.)))
                .child(area)
                .into_any_element()
        };
        match self.lines.get(index) {
            Some(Line::File(_) | Line::End) if self.bare => div().into_any_element(),
            Some(Line::File(file)) => div()
                .px(px(12.))
                .pt(px(if *file == 0 { 12. } else { 2. }))
                .child(self.file_header(*file, cx))
                .into_any_element(),
            Some(Line::Row(file, row, hunk)) => {
                let element = match row.kind {
                    RowKind::Hunk => self.hunk(*file, row, *hunk, cx),
                    RowKind::Binary => note(&t("details.binaryFile"), cx),
                    RowKind::Note => note(&row.text, cx),
                    _ => self.unified(index, *file, row, cx),
                };
                sides(element)
            }
            Some(Line::Split(file, row)) => {
                let element = match row {
                    SplitRow::Full(row) => match row.kind {
                        RowKind::Hunk => {
                            let file_ref = &self.files[*file];
                            let place = file_ref
                                .rows
                                .iter()
                                .filter(|it| it.kind == RowKind::Hunk)
                                .position(|it| Arc::ptr_eq(it, row));
                            self.hunk(*file, row, place, cx)
                        }
                        RowKind::Binary => note(&t("details.binaryFile"), cx),
                        _ => note(&row.text, cx),
                    },
                    SplitRow::Pair(left, right) => h_flex()
                        .items_stretch()
                        .w_full()
                        .child(self.half(index, *file, left.as_ref(), true, cx))
                        .child(div().flex_none().w(px(1.)).bg(p.border_subtle))
                        .child(self.half(index, *file, right.as_ref(), false, cx))
                        .into_any_element(),
                };
                sides(element)
            }
            Some(Line::End) => {
                let end = div()
                    .h(px(10.))
                    .bg(p.surface_primary)
                    .border_1()
                    .border_t_0()
                    .border_color(p.border_subtle)
                    .rounded_b(RADIUS);
                div().px(px(12.)).pb(px(10.)).child(end).into_any_element()
            }
            None => div().into_any_element(),
        }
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
        let marked = self.marked == Some(index);
        h_flex()
            .id(("file", index))
            .tab_index(0)
            .focus_visible(move |style| style.border_color(p.border_focus))
            .group("file")
            .h(px(36.))
            .px(px(12.))
            .gap(px(8.))
            .border_1()
            .border_color(if marked {
                p.border_focus
            } else {
                p.border_subtle
            })
            .rounded_t(RADIUS)
            .bg(if marked {
                p.primary_soft
            } else {
                p.surface_secondary
            })
            .cursor_pointer()
            .hover(move |style| style.bg(p.surface_hover))
            .child(caret(open).text_color(p.text_tertiary))
            .child(state_icon(file.state, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .font_family(mono(cx))
                    .text_size(px(11.))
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
                this.child(
                    div()
                        .max_w(px(160.))
                        .truncate()
                        .text_size(px(11.))
                        .text_color(p.text_tertiary)
                        .child(tr!("details.renamedFrom", path = old)),
                )
            })
            .when_some(file.mode_change.clone(), |this, (old, new)| {
                this.child(
                    div()
                        .id("mode")
                        .flex_none()
                        .font_family(mono(cx))
                        .text_size(px(11.))
                        .text_color(p.text_tertiary)
                        .child(format!("{old} → {new}"))
                        .tooltip(hint(t("details.modeChanged"))),
                )
            })
            .child(line_counts(file.additions, file.deletions, cx))
            .when(self.explain, |this| {
                this.child(
                    small_icon_button(("explain", index), "sparkle", t("details.aiBlame"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(DiffEvent::Explain(path.clone()));
                        })),
                )
            })
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)))
            .into_any_element()
    }

    fn hunk(
        &self,
        file: usize,
        row: &DiffRow,
        place: Option<usize>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = *cx.palette();
        let id = place
            .and_then(|place| self.files[file].hunks.get(place))
            .cloned();
        let action = self.hunk_action.clone().zip(id);
        h_flex()
            .w_full()
            .min_h(px(if action.is_some() { 38. } else { 22. }))
            .px(px(12.))
            // Over the code, not over its numbers.
            .when(self.bare, |this| this.pl(px(self.numbers() * 2. + 16.)))
            .gap(px(8.))
            .bg(p.diff_hunk)
            .text_color(p.info)
            .font_family(mono(cx))
            .text_size(px(if action.is_some() { 10. } else { 12. }))
            .child(div().flex_1().min_w_0().truncate().child(row.text.clone()))
            .when_some(action, |this, (label, id)| {
                this.child(
                    small_pill(SharedString::from(id.clone()), label)
                        .font_family(crate::theme::FONT)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(DiffEvent::Hunk(id.clone()));
                        })),
                )
            })
            .into_any_element()
    }

    /// The width of the numbers of the lines.
    #[expect(clippy::cast_precision_loss, reason = "a number of digits")]
    fn numbers(&self) -> f32 {
        (self.digits as f32 * 6.5 + 16.).max(36.)
    }

    /// The number of a line. A click starts a comment where the view allows it.
    fn number(
        &self,
        (index, file): (usize, usize),
        number: Option<u32>,
        old: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let commented = number.filter(|_| self.comments);
        div()
            .id((if old { "number-old" } else { "number-new" }, index))
            .flex_none()
            .w(px(self.numbers()))
            .px(px(8.))
            .border_r_1()
            .border_color(p.border_subtle)
            .text_right()
            .text_size(px(10.))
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
        row: &Arc<DiffRow>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let element = self.code_line(row, cx);
        let numbers = h_flex()
            .flex_none()
            .items_stretch()
            .when(self.bare, |this| this.pl(px(8.)))
            .child(self.number((index, file), row.old, true, cx))
            .child(self.number((index, file), row.new, false, cx));
        let line = h_flex()
            .id(("line", index))
            .group("line")
            .items_stretch()
            .w_full()
            .min_h(px(22.))
            .line_height(px(22.))
            .bg(line_colors(row.kind, cx).0)
            .child(numbers)
            .child(element);
        self.with_actions(line, index, file, row, row.new.is_none(), cx)
    }

    fn half(
        &self,
        index: usize,
        file: usize,
        row: Option<&Arc<DiffRow>>,
        old: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = *cx.palette();
        let side = div()
            .flex_1()
            .w(gpui::relative(0.5))
            .min_w_0()
            .min_h(px(22.))
            .line_height(px(22.));
        let Some(row) = row else {
            return side.bg(p.surface_secondary).into_any_element();
        };
        let number = if old { row.old } else { row.new };
        let line = h_flex()
            .id((if old { "old" } else { "new" }, index))
            .group("line")
            .items_stretch()
            .w_full()
            .h_full()
            .bg(line_colors(row.kind, cx).0)
            .child(self.number((index, file), number, old, cx))
            .child(self.code_line(row, cx));
        side.child(self.with_actions(line, index, file, row, old, cx))
            .into_any_element()
    }

    /// Copy, and a comment where the view allows it.
    fn with_actions(
        &self,
        line: gpui::Stateful<gpui::Div>,
        index: usize,
        file: usize,
        row: &Arc<DiffRow>,
        old: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let text = row.tabs.as_ref().unwrap_or(&row.text).clone();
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
                move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())),
            ))
        })
        .into_any_element()
    }

    fn code_line(&self, row: &DiffRow, cx: &App) -> impl IntoElement + use<> {
        let (_, color, word) = line_colors(row.kind, cx);
        let sign = match row.kind {
            RowKind::Added => "+",
            RowKind::Removed => "−",
            _ => "",
        };
        let marks = row
            .changed
            .clone()
            .filter(|_| Preferences::get(cx).word_diff);
        let style = HighlightStyle {
            background_color: Some(word),
            ..Default::default()
        };
        let text = StyledText::new(row.text.clone())
            .with_highlights(marks.into_iter().map(|range| (range, style)));
        h_flex()
            .flex_1()
            .min_w_0()
            .items_start()
            .px(px(8.))
            .font_family(mono(cx))
            .text_size(px(if self.wide { 13. } else { 12. }))
            .text_color(color)
            .child(div().flex_none().w(px(8.)).child(sign))
            .child(div().flex_1().min_w_0().child(text))
    }

    /// The hunk at the top of the view, with its button.
    fn pinned_hunk(&self, top: ListOffset, cx: &Context<Self>) -> Option<AnyElement> {
        let hunk = |line: &Line| match line {
            Line::Row(file, row, Some(place)) => Some((*file, row.clone(), *place)),
            _ => None,
        };
        let shown = self.lines.get(..=top.item_ix)?;
        if hunk(shown.last()?).is_some() && top.offset_in_item <= px(12.) {
            return None;
        }
        let (file, row, place) = shown.iter().rev().find_map(hunk)?;
        let p = *cx.palette();
        let header = div()
            .absolute()
            .top_0()
            .left(px(12.))
            .right(px(12.))
            .occlude()
            .border_1()
            .border_color(p.border_subtle)
            .child(self.hunk(file, &row, Some(place), cx));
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
        let file = match self.lines.get(top.item_ix)? {
            Line::Row(file, ..) | Line::Split(file, _) => *file,
            Line::File(file) if top.offset_in_item > px(2.) => *file,
            _ => return None,
        };
        let header = div().absolute().top_0().left(px(12.)).right(px(12.));
        Some(header.child(self.file_header(file, cx)).into_any_element())
    }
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

fn note(text: &str, cx: &App) -> AnyElement {
    div()
        .px(px(12.))
        .py(px(4.))
        .text_size(px(11.))
        .text_color(cx.palette().text_tertiary)
        .child(text.to_owned())
        .into_any_element()
}

pub fn state_icon(state: FileState, cx: &App) -> impl IntoElement + use<> {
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
        .size(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(background)
        .child(icon(name).size(px(12.)).text_color(color))
}

pub fn line_counts(additions: usize, deletions: usize, cx: &App) -> impl IntoElement + use<> {
    let p = cx.palette();
    h_flex()
        .flex_none()
        .gap(px(6.))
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

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.content {
            Content::Message(name, text) => empty_state(name, text.clone(), cx).into_any_element(),
            Content::Loading => loading(t("details.loading"), cx).into_any_element(),
            Content::Files => v_flex()
                .id("diff")
                .relative()
                .size_full()
                .child(
                    list(
                        self.state.clone(),
                        cx.processor(|this, index, window, cx| this.line(index, window, cx)),
                    )
                    .size_full(),
                )
                .children(self.pinned_header(cx))
                .vertical_scrollbar(&self.state)
                .into_any_element(),
        }
    }
}
