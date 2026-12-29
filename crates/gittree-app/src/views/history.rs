//! The commit graph.

use gittree_core::Result;
use gittree_core::git::{GraphPage, GraphRef, RefKind};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, DragMoveEvent, Empty, Entity, FocusHandle, Hsla,
    KeyDownEvent, PathBuilder, Pixels, Point, ScrollStrategy, SharedString, Task,
    UniformListScrollHandle, Window, canvas, div, point, px, uniform_list,
};
use gpui_component::h_flex;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::menu::ContextMenuExt;
use gpui_component::scroll::ScrollableElement;
use gpui_component::v_flex;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::time::Duration;

use super::menus;
use super::sidebar::ref_badge;
use crate::assets::icon;
use crate::format::{date_time, short_hash};
use crate::graph_layout::{Layout, Row};
use crate::i18n::t;
use crate::preferences::{ColumnWidths, Preferences};
use crate::session::{Session, SessionEvent, Target};
use crate::theme::{ActivePalette, mono};
use crate::ui::{dropdown, empty_state, icon_button, loading, search_field};
use crate::work::Work;

const PAGE: usize = 500;
/// Commits read at once when an already long history is read again.
const RELOAD: usize = 1000;
const ROW: f32 = 38.;
const LANE: f32 = 18.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefFilter {
    All,
    Branches,
    Tags,
    Head,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Topology,
    Newest,
    Oldest,
    Author,
    Subject,
    Hash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Graph,
    Message,
    Author,
    Date,
    Hash,
}

impl Column {
    const ALL: [Self; 5] = [
        Self::Graph,
        Self::Message,
        Self::Author,
        Self::Date,
        Self::Hash,
    ];

    fn label(self) -> SharedString {
        t(match self {
            Self::Graph => "history.graph",
            Self::Message => "history.message",
            Self::Author => "history.author",
            Self::Date => "history.date",
            Self::Hash => "history.hash",
        })
    }

    fn right(self) -> bool {
        matches!(self, Self::Date | Self::Hash)
    }

    fn limits(self) -> (f32, f32) {
        match self {
            Self::Graph => (64., 400.),
            Self::Message => (160., 1200.),
            Self::Author => (90., 420.),
            Self::Date => (90., 320.),
            Self::Hash => (70., 320.),
        }
    }

    fn width(self, widths: &mut ColumnWidths) -> &mut f32 {
        match self {
            Self::Graph => &mut widths.graph,
            Self::Message => &mut widths.message,
            Self::Author => &mut widths.author,
            Self::Date => &mut widths.date,
            Self::Hash => &mut widths.hash,
        }
    }
}

struct ResizeColumn(Column);

impl Render for ResizeColumn {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// What the filters keep for one repository.
#[derive(Clone)]
struct Filters {
    query: String,
    author: String,
    refs: RefFilter,
    sort: Sort,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            query: String::new(),
            author: String::new(),
            refs: RefFilter::All,
            sort: Sort::Topology,
        }
    }
}

pub struct History {
    session: Entity<Session>,
    rows: Vec<Row>,
    layout: Layout,
    refs: HashMap<String, Vec<GraphRef>>,
    authors: BTreeMap<String, String>,
    /// Indices into `rows` after filters and sorting.
    visible: Vec<usize>,
    filters: Filters,
    saved_filters: HashMap<std::path::PathBuf, Filters>,
    query: Entity<InputState>,
    selected: HashSet<String>,
    current: Option<String>,
    anchor: Option<String>,
    snapshot: Option<String>,
    next_offset: usize,
    has_more: bool,
    loading: bool,
    failed: Option<SharedString>,
    /// Drops answers of earlier requests.
    request: u64,
    scroll: UniformListScrollHandle,
    horizontal: gpui::ScrollHandle,
    focus: FocusHandle,
    pending: Option<Task<()>>,
}

impl History {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.subscribe_in(
            &session,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                SessionEvent::Opened => this.reset(window, cx),
                SessionEvent::History { select } => this.reload(select.clone(), window, cx),
                SessionEvent::ShowCommit(hash) => this.select(hash, window, cx),
                _ => {}
            },
        )
        .detach();
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("history.filterPlaceholder")));
        cx.subscribe_in(
            &query,
            window,
            |this: &mut Self, state, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = state.read(cx).value().to_string();
                    this.pending = Some(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(150))
                            .await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            if this.filters.query != text {
                                this.filters.query = text;
                                this.filters_changed(window, cx);
                            }
                        });
                    }));
                }
            },
        )
        .detach();
        Self {
            session,
            rows: Vec::new(),
            layout: Layout::default(),
            refs: HashMap::new(),
            authors: BTreeMap::new(),
            visible: Vec::new(),
            filters: Filters::default(),
            saved_filters: HashMap::new(),
            query,
            selected: HashSet::new(),
            current: None,
            anchor: None,
            snapshot: None,
            next_offset: 0,
            has_more: false,
            loading: false,
            failed: None,
            request: 0,
            scroll: UniformListScrollHandle::new(),
            horizontal: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
            pending: None,
        }
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rows.clear();
        self.visible.clear();
        self.refs.clear();
        self.authors.clear();
        self.layout = Layout::default();
        self.selected.clear();
        self.current = None;
        self.anchor = None;
        self.snapshot = None;
        self.next_offset = 0;
        self.has_more = false;
        self.failed = None;
        self.request += 1;
        self.loading = self.session.read(cx).repository.is_some();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        let path = self.session.read(cx).path().map(ToOwned::to_owned);
        self.filters = path
            .and_then(|path| self.saved_filters.get(&path).cloned())
            .unwrap_or_default();
        let text = self.filters.query.clone();
        self.query
            .update(cx, |query, cx| query.set_value(text, window, cx));
        cx.notify();
    }

    /// Reads the first commits again, as many as are on screen.
    fn reload(&mut self, select: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        self.request += 1;
        let request = self.request;
        self.loading = true;
        let (known, limit) = (self.snapshot.clone(), self.rows.len().clamp(PAGE, RELOAD));
        let first = self.rows.is_empty();
        cx.work(
            window,
            move || repository.graph_page(0, limit, None),
            move |this, page: Result<GraphPage>, window, cx| {
                if this.request != request {
                    return;
                }
                this.loading = false;
                match page {
                    Ok(page) => {
                        this.failed = None;
                        // Nothing moved: keep every row that is loaded.
                        if known.as_deref() != Some(&page.snapshot) {
                            this.rows.clear();
                            this.authors.clear();
                            this.layout = Layout::default();
                            this.append(page, cx);
                        }
                        if first {
                            this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        }
                        if let Some(hash) = select {
                            this.select(&hash, window, cx);
                        } else if first && this.current.is_none() {
                            let newest =
                                this.visible.first().map(|&row| &this.rows[row].commit.hash);
                            if let Some(hash) = newest.cloned() {
                                this.select(&hash, window, cx);
                            }
                        }
                        this.fill(window, cx);
                    }
                    Err(error) => this.failed = Some(crate::format::error_text(&error).into()),
                }
                cx.notify();
            },
        );
    }

    fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        if self.loading || !self.has_more {
            return;
        }
        self.loading = true;
        self.request += 1;
        let (request, offset, token) = (self.request, self.next_offset, self.snapshot.clone());
        cx.work(
            window,
            move || repository.graph_page(offset, PAGE, token.as_deref()),
            move |this, page: Result<GraphPage>, window, cx| {
                if this.request != request {
                    return;
                }
                this.loading = false;
                match page {
                    Ok(page) if this.snapshot.as_deref() == Some(&page.snapshot) => {
                        this.append(page, cx);
                        this.fill(window, cx);
                    }
                    // The history moved in the meantime: start again.
                    Ok(_) => this.reload(None, window, cx),
                    Err(error) => {
                        this.has_more = false;
                        crate::ui::toast_error(&error, window, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    /// With a filter a page may add nothing: continue until the list is full.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_more && self.visible.len() < 40 {
            self.load_more(window, cx);
        }
    }

    fn append(&mut self, page: GraphPage, cx: &mut Context<Self>) {
        if let Some(refs) = page.refs {
            self.refs.clear();
            for reference in refs {
                self.refs
                    .entry(reference.commit.clone())
                    .or_default()
                    .push(reference);
            }
            for refs in self.refs.values_mut() {
                refs.sort_by_key(|it| match it.kind {
                    RefKind::Head => 0,
                    RefKind::Branch => 1,
                    RefKind::Tag => 2,
                    RefKind::Remote => 3,
                });
            }
        }
        for commit in page.commits {
            if !self.authors.contains_key(&commit.author_email) {
                self.authors
                    .insert(commit.author_email.clone(), commit.author_name.clone());
            }
            self.rows.push(self.layout.place(commit));
        }
        self.next_offset = page.next_offset;
        self.has_more = page.has_more;
        self.snapshot = Some(page.snapshot);
        self.apply_filters();
        cx.notify();
    }

    fn apply_filters(&mut self) {
        let query = self.filters.query.trim().to_lowercase();
        let matches = |row: &Row| {
            let commit = &row.commit;
            let has = |kinds: &[RefKind]| {
                let refs = self
                    .refs
                    .get(&commit.hash)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                refs.iter().any(|it| kinds.contains(&it.kind))
            };
            let by_ref = match self.filters.refs {
                RefFilter::All => true,
                RefFilter::Branches => has(&[RefKind::Branch, RefKind::Remote, RefKind::Head]),
                RefFilter::Tags => has(&[RefKind::Tag]),
                RefFilter::Head => has(&[RefKind::Head]),
                RefFilter::None => !self.refs.contains_key(&commit.hash),
            };
            by_ref
                && (self.filters.author.is_empty() || commit.author_email == self.filters.author)
                && (query.is_empty()
                    || commit.hash.starts_with(&query)
                    || [&commit.subject, &commit.author_name, &commit.author_email]
                        .iter()
                        .any(|text| text.to_lowercase().contains(&query)))
        };
        let mut visible: Vec<usize> = (0..self.rows.len())
            .filter(|&index| matches(&self.rows[index]))
            .collect();
        let commit = |index: &usize| &self.rows[*index].commit;
        let text = |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase());
        type Compare<'a> = Box<dyn Fn(&usize, &usize) -> Ordering + 'a>;
        let compare: Option<Compare> = match self.filters.sort {
            Sort::Topology => None,
            Sort::Newest => Some(Box::new(|a, b| commit(b).date.cmp(&commit(a).date))),
            Sort::Oldest => Some(Box::new(|a, b| commit(a).date.cmp(&commit(b).date))),
            Sort::Author => Some(Box::new(|a, b| {
                text(&commit(a).author_name, &commit(b).author_name)
            })),
            Sort::Subject => Some(Box::new(|a, b| {
                text(&commit(a).subject, &commit(b).subject)
            })),
            Sort::Hash => Some(Box::new(|a, b| commit(a).hash.cmp(&commit(b).hash))),
        };
        if let Some(compare) = compare {
            visible.sort_by(compare);
        }
        self.visible = visible;
    }

    fn filters_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.session.read(cx).path() {
            self.saved_filters
                .insert(path.to_path_buf(), self.filters.clone());
        }
        self.apply_filters();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.fill(window, cx);
        cx.notify();
    }

    fn position(&self, hash: &str) -> Option<usize> {
        self.visible
            .iter()
            .position(|&row| self.rows[row].commit.hash == hash)
    }

    pub fn refs_of(&self, hash: &str) -> &[GraphRef] {
        self.refs.get(hash).map(Vec::as_slice).unwrap_or_default()
    }

    /// Whether there is a newer and an older commit next to this one.
    pub fn neighbors(&self, hash: &str) -> (bool, bool) {
        self.position(hash).map_or((false, false), |place| {
            (place > 0, place + 1 < self.visible.len() || self.has_more)
        })
    }

    /// Selects a commit, also one that is not in the list.
    pub fn select(&mut self, hash: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = HashSet::from([hash.to_owned()]);
        self.current = Some(hash.to_owned());
        self.anchor = self.current.clone();
        if let Some(place) = self.position(hash) {
            self.scroll.scroll_to_item(place, ScrollStrategy::Nearest);
        }
        self.inspect(cx);
        cx.notify();
    }

    fn inspect(&mut self, cx: &mut Context<Self>) {
        if let Some(hash) = self.current.clone() {
            let session = self.session.clone();
            cx.defer(move |cx| {
                session.update(cx, |session, cx| session.inspect(Target::Commit(hash), cx));
            });
        }
    }

    pub fn step(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.current.as_deref().and_then(|hash| self.position(hash));
        let next = place.map_or(0, |place| {
            place.saturating_add_signed(if older { 1 } else { -1 })
        });
        if Some(next) == place {
            return;
        }
        let Some(&row) = self.visible.get(next) else {
            return;
        };
        let hash = self.rows[row].commit.hash.clone();
        self.selected = HashSet::from([hash.clone()]);
        self.current = Some(hash.clone());
        self.anchor = Some(hash.clone());
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
        // A held arrow key does not read every commit on the way.
        self.pending = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.current.as_deref() == Some(&hash) {
                    this.inspect(cx);
                }
            });
        }));
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return cx.propagate();
        }
        match event.keystroke.key.as_str() {
            "down" => self.step(true, window, cx),
            "up" => self.step(false, window, cx),
            _ => cx.propagate(),
        }
    }

    fn click(
        &mut self,
        hash: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        let modifiers = event.modifiers();
        let anchor = self
            .anchor
            .as_deref()
            .and_then(|anchor| self.position(anchor));
        if let (true, Some(from), Some(to)) = (modifiers.shift, anchor, self.position(hash)) {
            if !modifiers.secondary(cx) {
                self.selected.clear();
            }
            let range = &self.visible[from.min(to)..=from.max(to)];
            self.selected
                .extend(range.iter().map(|&row| self.rows[row].commit.hash.clone()));
        } else if modifiers.secondary(cx) {
            if !self.selected.remove(hash) {
                self.selected.insert(hash.to_owned());
            }
            self.anchor = Some(hash.to_owned());
        } else {
            self.selected = HashSet::from([hash.to_owned()]);
            self.anchor = Some(hash.to_owned());
        }
        self.current = (!self.selected.is_empty()).then(|| hash.to_owned());
        self.inspect(cx);
        cx.notify();
    }

    /// Selected commits from the oldest one, as a cherry-pick wants them.
    pub fn selection(&self) -> Vec<String> {
        let rows = self.rows.iter().rev().map(|row| &row.commit.hash);
        rows.filter(|hash| self.selected.contains(*hash))
            .cloned()
            .collect()
    }

    fn lanes(&self) -> f32 {
        #[expect(clippy::cast_precision_loss, reason = "a few hundred lanes at most")]
        let lanes = self.layout.width as f32;
        (lanes * LANE + 20.).clamp(64., 240.)
    }

    fn widths(&self, cx: &App) -> ColumnWidths {
        let mut widths = Preferences::get(cx).columns.clone();
        // Until the user chooses a width, all lanes are visible.
        #[expect(clippy::float_cmp, reason = "compares with the untouched default")]
        if widths.graph == ColumnWidths::default().graph {
            widths.graph = widths.graph.max(self.lanes());
        }
        widths
    }

    fn resize(
        &mut self,
        event: &DragMoveEvent<ResizeColumn>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let column = event.drag(cx).0;
        let mut widths = self.widths(cx);
        let mut left = f32::from(event.bounds.left()) + 16.;
        for other in Column::ALL.into_iter().take_while(|other| *other != column) {
            left += *other.width(&mut widths);
        }
        let (min, max) = column.limits();
        let width = (f32::from(event.event.position.x) - left)
            .clamp(min, max)
            .round();
        *column.width(&mut cx.global_mut::<Preferences>().columns) = width;
        cx.notify();
    }

    fn header(&self, widths: &ColumnWidths, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let mut widths = widths.clone();
        let cells = Column::ALL.into_iter().map(|column| {
            let id = SharedString::from(format!("column-{column:?}"));
            h_flex()
                .flex_none()
                .w(px(*column.width(&mut widths)))
                .h_full()
                .justify_between()
                .child(
                    div()
                        .truncate()
                        .text_size(px(9.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .when(column.right(), |this| this.flex_1().text_right().pr(px(4.)))
                        .child(column.label().to_uppercase()),
                )
                .child(
                    div()
                        .id(id)
                        .flex_none()
                        .w(px(9.))
                        .h_full()
                        .cursor_col_resize()
                        .flex()
                        .justify_center()
                        .group("column")
                        .child(
                            div()
                                .w(px(2.))
                                .h_full()
                                .group_hover("column", move |style| style.bg(p.border_strong)),
                        )
                        .on_drag(ResizeColumn(column), |drag, _, _, cx| {
                            cx.new(|_| ResizeColumn(drag.0))
                        })
                        .on_click(cx.listener(move |_, event: &ClickEvent, _, cx| {
                            if event.click_count() == 2 {
                                Preferences::update(cx, |preferences| {
                                    let mut defaults = ColumnWidths::default();
                                    *column.width(&mut preferences.columns) =
                                        *column.width(&mut defaults);
                                });
                                cx.notify();
                            }
                        })),
                )
        });
        let cells = cells.collect::<Vec<_>>();
        h_flex()
            .id("graph-header")
            .flex_none()
            .h(px(36.))
            .px(px(16.))
            .bg(p.surface_secondary)
            .border_b_1()
            .border_color(p.border_subtle)
            .text_color(p.text_tertiary)
            .on_drag_move(cx.listener(Self::resize))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|_, _, _, cx| Preferences::update(cx, |_| ())),
            )
            .children(cells)
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if self.has_more && !self.loading && range.end + 80 >= self.visible.len() {
            cx.defer_in(window, |this, window, cx| this.load_more(window, cx));
        }
        let widths = self.widths(cx);
        range
            .filter_map(|place| self.visible.get(place).map(|&row| (place, row)))
            .map(|(place, row)| self.row(place, row, &widths, cx))
            .collect()
    }

    fn row(
        &self,
        place: usize,
        index: usize,
        widths: &ColumnWidths,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = *cx.palette();
        let row = &self.rows[index];
        let commit = &row.commit;
        let hash = commit.hash.clone();
        let selected = self.selected.contains(&hash);
        let refs = self.refs_of(&hash);
        let is_head = refs.iter().any(|it| it.kind == RefKind::Head);
        let graph = if self.filters.sort == Sort::Topology {
            graph_cell(row.clone(), is_head, cx).into_any_element()
        } else {
            icon("git-commit")
                .size(px(14.))
                .text_color(p.text_tertiary)
                .into_any_element()
        };
        let hidden = refs.len().saturating_sub(4);
        // The branch comes before the mark of the current position.
        let mut refs: Vec<&GraphRef> = refs.iter().collect();
        refs.sort_by_key(|it| match it.kind {
            RefKind::Branch => 0,
            RefKind::Head => 1,
            RefKind::Remote => 2,
            RefKind::Tag => 3,
        });
        let badges = refs
            .iter()
            .take(4)
            .map(|it| ref_badge(&it.name, it.kind, cx));
        let this = cx.weak_entity();
        let badged = !refs.is_empty();
        let cell = |width: f32| div().flex_none().w(px(width)).pr(px(10.)).truncate();
        div()
            .id(("commit", place))
            .w_full()
            .child(
                h_flex()
                    .id(("commit-row", place))
                    .h(px(ROW))
                    .w_full()
                    .pl(px(8.))
                    .pr(px(16.))
                    .relative()
                    .cursor_pointer()
                    .when(selected, |this| this.bg(p.primary_soft))
                    .when(!selected, |this| {
                        this.hover(move |style| style.bg(p.surface_hover))
                    })
                    // Under the lines of the graph, which a border would cut.
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .w_full()
                            .h(px(1.))
                            .bg(p.border_subtle),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(widths.graph + 8.))
                            .h_full()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .child(graph),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .w(px(widths.message))
                            .pr(px(10.))
                            .gap(px(4.))
                            .overflow_hidden()
                            .children(badges)
                            .when(hidden > 0, |this| {
                                this.child(crate::ui::badge(
                                    format!("+{hidden}"),
                                    crate::ui::Tone::Neutral,
                                    cx,
                                ))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .pl(px(if badged { 4. } else { 8. }))
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(commit.subject.clone()),
                            ),
                    )
                    .child(
                        cell(widths.author)
                            .text_size(px(11.5))
                            .text_color(p.text_secondary)
                            .child(commit.author_name.clone()),
                    )
                    .child(
                        cell(widths.date)
                            .text_right()
                            .text_size(px(10.5))
                            .text_color(p.text_tertiary)
                            .child(date_time(commit.date)),
                    )
                    .child(
                        cell(widths.hash)
                            .text_right()
                            .font_family(mono(cx))
                            .text_size(px(11.))
                            .text_color(p.text_tertiary)
                            .child(short_hash(&hash).to_owned()),
                    )
                    .on_click(cx.listener({
                        let hash = hash.clone();
                        move |this, event, window, cx| this.click(&hash, event, window, cx)
                    }))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener({
                            let hash = hash.clone();
                            move |this, _, window, cx| {
                                if !this.selected.contains(&hash) {
                                    this.select(&hash, window, cx);
                                }
                            }
                        }),
                    ),
            )
            .context_menu(move |menu, _, cx| {
                let hashes = this
                    .read_with(cx, |this, _| this.selection())
                    .unwrap_or_default();
                menus::commit_menu(menu, hashes, cx)
            })
            .into_any_element()
    }

    /// Commits shown with the current filters.
    pub fn count(&self) -> usize {
        self.visible.len()
    }

    pub fn current_row(&self) -> Option<usize> {
        self.current.as_deref().and_then(|hash| self.position(hash))
    }

    /// A row for a narrow list: lines, one reference and the subject.
    pub fn compact_row(
        &self,
        place: usize,
        history: &Entity<Self>,
        cx: &App,
    ) -> Option<AnyElement> {
        let p = *cx.palette();
        let row = &self.rows[*self.visible.get(place)?];
        let hash = row.commit.hash.clone();
        let refs = self.refs_of(&hash);
        let is_head = refs.iter().any(|it| it.kind == RefKind::Head);
        let main = [RefKind::Branch, RefKind::Remote, RefKind::Tag];
        let main = main
            .into_iter()
            .find_map(|kind| refs.iter().find(|it| it.kind == kind));
        let current = self.current.as_ref() == Some(&hash);
        #[expect(clippy::cast_precision_loss, reason = "a few hundred lanes at most")]
        let width = (self.layout.width as f32 * LANE + 6.).clamp(24., 96.);
        let history = history.clone();
        Some(
            h_flex()
                .id(("compact-commit", place))
                .h(px(ROW))
                .w_full()
                .pr(px(8.))
                .gap(px(4.))
                .border_b_1()
                .border_color(p.border_subtle)
                .cursor_pointer()
                .when(current, |this| {
                    this.bg(p.primary_soft)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .when(!current, |this| {
                    this.text_color(p.text_secondary)
                        .hover(move |style| style.bg(p.surface_hover))
                })
                .text_size(px(11.))
                .child(div().flex_none().w(px(width)).h_full().child(graph_cell(
                    row.clone(),
                    is_head,
                    cx,
                )))
                .children(main.map(|it| ref_badge(&it.name, it.kind, cx).max_w(px(72.))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(row.commit.subject.clone()),
                )
                .on_click(move |_, window, cx| {
                    history.update(cx, |history, cx| history.select(&hash, window, cx));
                })
                .into_any_element(),
        )
    }

    fn filter_row(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let this = cx.weak_entity();
        let mut authors: Vec<(String, SharedString)> = self
            .authors
            .iter()
            .map(|(email, name)| (email.clone(), name.clone().into()))
            .collect();
        authors.sort_by_key(|(_, name)| name.to_lowercase());
        authors.insert(0, (String::new(), t("history.allAuthors")));
        let refs = vec![
            (RefFilter::All, t("history.allRefs")),
            (RefFilter::Branches, t("history.branchesOnly")),
            (RefFilter::Tags, t("history.tagsOnly")),
            (RefFilter::Head, t("history.headOnly")),
            (RefFilter::None, t("history.withoutRefs")),
        ];
        let sorts = vec![
            (Sort::Topology, t("history.sortTopology")),
            (Sort::Newest, t("history.sortNewest")),
            (Sort::Oldest, t("history.sortOldest")),
            (Sort::Author, t("history.sortAuthor")),
            (Sort::Subject, t("history.sortSubject")),
            (Sort::Hash, t("history.sortHash")),
        ];
        let (by_author, by_ref, by_sort) = (this.clone(), this.clone(), this);
        h_flex()
            .flex_none()
            .h(px(52.))
            .px(px(12.))
            .gap(px(8.))
            .border_b_1()
            .border_color(p.border_subtle)
            .child(
                search_field(&self.query, "funnel", window, cx)
                    .flex_1()
                    .min_w(px(110.))
                    .bg(p.surface_secondary)
                    .border_color(p.border_subtle),
            )
            .child(div().w(px(172.)).min_w(px(90.)).child(dropdown(
                "author-filter",
                authors,
                &self.filters.author,
                move |author, window, cx| {
                    let _ = by_author.update(cx, |this, cx| {
                        this.filters.author = author;
                        this.filters_changed(window, cx);
                    });
                },
            )))
            .child(div().w(px(170.)).min_w(px(90.)).child(dropdown(
                "ref-filter",
                refs,
                &self.filters.refs,
                move |refs, window, cx| {
                    let _ = by_ref.update(cx, |this, cx| {
                        this.filters.refs = refs;
                        this.filters_changed(window, cx);
                    });
                },
            )))
            .child(div().w(px(190.)).min_w(px(90.)).child(dropdown(
                "sort",
                sorts,
                &self.filters.sort,
                move |sort, window, cx| {
                    let _ = by_sort.update(cx, |this, cx| {
                        this.filters.sort = sort;
                        this.filters_changed(window, cx);
                    });
                },
            )))
            .child(
                icon_button("clear-filters", "x", t("history.clearFilters")).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.filters = Filters::default();
                        this.query.update(cx, |query, cx| {
                            query.set_value("", window, cx);
                            query.focus(window, cx);
                        });
                        this.filters_changed(window, cx);
                    },
                )),
            )
    }
}

impl Render for History {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let widths = self.widths(cx);
        let total = widths.graph + widths.message + widths.author + widths.date + widths.hash + 32.;
        let body = if let Some(error) = &self.failed {
            empty_state("warning", error.clone(), cx).into_any_element()
        } else if self.visible.is_empty() {
            match self.loading {
                true => loading(t("history.loading"), cx).into_any_element(),
                false => empty_state("git-commit", t("history.empty"), cx).into_any_element(),
            }
        } else {
            let mut list = uniform_list(
                "commits",
                self.visible.len(),
                cx.processor(Self::render_rows),
            )
            .track_scroll(&self.scroll)
            .size_full();
            // Each direction moves only its own scrollbar.
            list.style().restrict_scroll_to_axis = Some(true);
            div()
                .id("graph-scroll")
                .size_full()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&self.horizontal)
                .child(
                    v_flex()
                        .min_w_full()
                        .w(px(total))
                        .h_full()
                        .child(self.header(&widths, cx))
                        .child(div().flex_1().min_h_0().child(list)),
                )
                .into_any_element()
        };
        v_flex()
            .size_full()
            .child(self.filter_row(window, cx))
            .child(
                div()
                    .id("graph")
                    .relative()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key))
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .vertical_scrollbar(&self.scroll)
                    .horizontal_scrollbar(&self.horizontal),
            )
    }
}

/// Lines and node of one commit.
fn graph_cell(row: Row, is_head: bool, cx: &App) -> impl IntoElement + use<> {
    let p = *cx.palette();
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| paint_row(&row, is_head, bounds, &p, window),
    )
    .size_full()
}

fn paint_row(
    row: &Row,
    is_head: bool,
    bounds: Bounds<Pixels>,
    p: &crate::theme::Palette,
    window: &mut Window,
) {
    #[expect(clippy::cast_precision_loss, reason = "a few hundred lanes at most")]
    let x = |lane: usize| bounds.left() + px(12. + lane as f32 * LANE);
    let (top, middle, bottom) = (
        bounds.top() - px(0.5),
        bounds.center().y,
        bounds.bottom() + px(1.),
    );
    let mut line = |color: Hsla, draw: &dyn Fn(&mut PathBuilder)| {
        let mut path = PathBuilder::stroke(px(2.));
        draw(&mut path);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    };
    let straight = |from: Point<Pixels>, to: Point<Pixels>| {
        move |path: &mut PathBuilder| {
            path.move_to(from);
            path.line_to(to);
        }
    };
    for &lane in &row.passing {
        line(
            p.lane(lane),
            &straight(point(x(lane), top), point(x(lane), bottom)),
        );
    }
    if row.incoming {
        line(
            p.lane(row.lane),
            &straight(point(x(row.lane), top), point(x(row.lane), middle)),
        );
    }
    for (index, &lane) in row.parents.iter().enumerate() {
        let (from, to) = (point(x(row.lane), middle), point(x(lane), bottom));
        // The first parent keeps the color of the line it continues.
        let color = p.lane(if index == 0 && lane != row.lane {
            row.lane
        } else {
            lane
        });
        if lane == row.lane {
            line(color, &straight(from, to));
        } else {
            line(color, &move |path: &mut PathBuilder| {
                path.move_to(from);
                path.cubic_bezier_to(
                    to,
                    point(from.x, from.y + px(10.)),
                    point(to.x, to.y - px(10.)),
                );
            });
        }
    }
    let center = point(x(row.lane), middle);
    let mut dot = |radius: f32, fill: Hsla, border: f32, color: Hsla| {
        let bounds = Bounds::centered_at(center, gpui::size(px(radius * 2.), px(radius * 2.)));
        window.paint_quad(gpui::quad(
            bounds,
            px(radius),
            fill,
            px(border),
            color,
            gpui::BorderStyle::Solid,
        ));
    };
    if is_head {
        dot(9., p.surface_primary, 2., p.primary);
    }
    let merge = row.parents.len() > 1;
    dot(
        if merge { 5. } else { 4.5 },
        p.lane(row.lane),
        1.5,
        p.surface_primary,
    );
}
