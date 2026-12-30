//! The commit graph.

use gittree_core::Result;
use gittree_core::git::{GraphPage, GraphRef, RefKind};
use gpui::prelude::*;
use gpui::{
    AnyElement, AnyView, App, Bounds, ClickEvent, Context, DragMoveEvent, Empty, Entity,
    FocusHandle, Focusable, Hsla, KeyDownEvent, PathBuilder, Pixels, Point, ScrollStrategy,
    SharedString, Task, UniformListScrollHandle, Window, canvas, div, point, px, relative,
    uniform_list,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::tooltip::Tooltip;
use gpui_component::v_flex;
use gpui_component::{Sizable, h_flex};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

use super::menus;
use super::sidebar::ref_badge;
use crate::ahead::{Ahead, First};
use crate::assets::icon;
use crate::format::{date_time, short_hash};
use crate::graph_layout::{Layout, Row};
use crate::i18n::t;
use crate::preferences::{ColumnWidths, HistoryFilters, HistorySort, Preferences, RefFilter};
use crate::session::{Session, SessionEvent, Target};
use crate::theme::{ActivePalette, FONT_BUTTON, FONT_CAPTION, Height, RADIUS, mono};
use crate::ui::{
    ContextMenu, Translated, dropdown, empty_state, enter, enter_in, hint, icon_button, loading,
    motion, reachable,
};
use crate::work::Work;

/// Commits read at a time.
pub const PAGE: usize = 500;
/// Commits read at once until a long history reaches the place on screen, and
/// where that search ends.
const RELOAD: usize = 1000;
const MAX_ANCHOR: usize = 100_000;
const ROW: f32 = 38.;
const LANE: f32 = 18.;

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
            Self::Graph => (64., 240.),
            Self::Message => (220., 900.),
            Self::Author => (110., 420.),
            Self::Date => (110., 260.),
            Self::Hash => (74., 180.),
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

/// The first commit on screen and how much of it is above the edge.
struct Anchor {
    hash: String,
    above: Pixels,
}

pub struct History {
    session: Entity<Session>,
    rows: Vec<Row>,
    layout: Layout,
    refs: HashMap<String, Vec<GraphRef>>,
    authors: BTreeMap<String, String>,
    /// Indices into `rows` after filters and sorting.
    visible: Vec<usize>,
    filters: HistoryFilters,
    query: Entity<InputState>,
    /// In the order in which they were chosen.
    selected: Vec<String>,
    current: Option<String>,
    /// How often another branch was checked out, and from where it comes.
    switched: (usize, f32),
    anchor: Option<String>,
    snapshot: Option<String>,
    next_offset: usize,
    has_more: bool,
    loading: bool,
    /// The next answer is shown from its top.
    from_top: bool,
    failed: Option<SharedString>,
    /// Drops answers of earlier requests.
    request: u64,
    scroll: UniformListScrollHandle,
    horizontal: gpui::ScrollHandle,
    focus: FocusHandle,
    /// The edges of the columns, for the arrow keys.
    edges: [FocusHandle; 5],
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
                SessionEvent::Switched => {
                    this.switched = (this.switched.0 + 1, this.side_of_switch(cx));
                    this.start_over();
                }
                SessionEvent::History { select } => this.reload(select.clone(), window, cx),
                SessionEvent::ShowCommit(hash) => this.select(hash, window, cx),
                _ => {}
            },
        )
        .detach();
        let query = cx.new(|cx| {
            InputState::new(window, cx).translated("history.filterPlaceholder", window, cx)
        });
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
            filters: HistoryFilters::default(),
            query,
            selected: Vec::new(),
            current: None,
            switched: (0, 6.),
            anchor: None,
            snapshot: None,
            next_offset: 0,
            has_more: false,
            loading: false,
            from_top: false,
            failed: None,
            request: 0,
            scroll: UniformListScrollHandle::new(),
            horizontal: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
            edges: Column::ALL.map(|_| cx.focus_handle().tab_stop(true)),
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
            .map(|path| Preferences::get(cx).repository(&path).history)
            .unwrap_or_default();
        let text = self.filters.query.clone();
        self.query
            .update(cx, |query, cx| query.set_value(text, window, cx));
        cx.notify();
    }

    /// The commits stay on screen until the new ones arrive.
    /// The history comes from the side of the branch in the list.
    fn side_of_switch(&self, cx: &App) -> f32 {
        let session = self.session.read(cx);
        let branches = &session.branches.branches;
        let from = branches.iter().position(|branch| branch.current);
        let to = session.switching.as_ref().and_then(|(kind, name)| {
            let mut all = branches.iter();
            all.position(|branch| branch.kind == *kind && branch.name == *name)
        });
        match (from, to) {
            (Some(from), Some(to)) if to < from => 16.,
            (Some(_), Some(_)) => -16.,
            _ => 6.,
        }
    }

    fn start_over(&mut self) {
        self.selected.clear();
        self.current = None;
        self.anchor = None;
        self.from_top = true;
    }

    fn anchor(&self) -> Option<Anchor> {
        let top = -self.scroll.0.borrow().base_handle.offset().y;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a row of a list that exists"
        )]
        let place = (f32::from(top).max(0.) / ROW) as usize;
        let row = *self.visible.get(place)?;
        // At the top, new commits are to be seen.
        (place > 0 || top > px(1.)).then(|| Anchor {
            hash: self.rows[row].commit.hash.clone(),
            above: top - row_top(place),
        })
    }

    fn return_to(&self, anchor: &Anchor) {
        if let Some(place) = self.position(&anchor.hash) {
            let state = self.scroll.0.borrow();
            let mut offset = state.base_handle.offset();
            offset.y = -(row_top(place) + anchor.above);
            state.base_handle.set_offset(offset);
        }
    }

    /// Reads the first commits again, down to the ones on screen.
    fn reload(&mut self, select: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        self.request += 1;
        let request = self.request;
        self.loading = true;
        let known = self.snapshot.clone();
        let first = self.rows.is_empty() || self.from_top;
        let anchor = self.anchor().filter(|_| !first);
        let wanted = anchor.as_ref().map(|anchor| anchor.hash.clone());
        let ahead = Ahead::page(&repository, cx);
        let read = {
            let known = known.clone();
            move || read_down_to(&repository, known.as_deref(), wanted.as_deref())
        };
        let then = move |this: &mut Self,
                         page: Result<GraphPage>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            if this.request != request {
                return;
            }
            this.loading = false;
            match page {
                Ok(page) => {
                    this.failed = None;
                    this.from_top = false;
                    // Nothing moved: keep every row that is loaded.
                    if known.as_deref() != Some(&page.snapshot) {
                        this.rows.clear();
                        this.authors.clear();
                        this.layout = Layout::default();
                        this.append(page, cx);
                        let rows = this.rows.iter().map(|row| &row.commit.hash);
                        let known: HashSet<&String> = rows.collect();
                        this.selected.retain(|hash| known.contains(hash));
                        if let Some(anchor) = anchor {
                            this.return_to(&anchor);
                        }
                    }
                    if first {
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    if let Some(hash) = select {
                        this.select(&hash, window, cx);
                    } else if first && this.current.is_none() {
                        let newest = this.visible.first().map(|&row| &this.rows[row].commit.hash);
                        if let Some(hash) = newest.cloned() {
                            this.select(&hash, window, cx);
                        }
                    }
                    this.fill(window, cx);
                }
                Err(error) => this.failed = Some(crate::format::error_text(&error).into()),
            }
            cx.notify();
        };
        match ahead {
            First::Ready(page) => then(self, Ok(page), window, cx),
            ahead => cx.work(window, move || ahead.or_read(read), then),
        }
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
                        this.failed = Some(crate::format::error_text(&error).into());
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
        if !self.has_more && !self.authors.contains_key(&self.filters.author) {
            self.filters.author.clear();
        }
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
                RefFilter::Branches => has(&[RefKind::Branch, RefKind::Remote]),
                RefFilter::Tags => has(&[RefKind::Tag]),
                RefFilter::Head => has(&[RefKind::Head]),
                RefFilter::None => !self.refs.contains_key(&commit.hash),
            };
            by_ref
                && (self.filters.author.is_empty() || commit.author_email == self.filters.author)
                && (query.is_empty()
                    || [
                        &commit.hash,
                        &commit.subject,
                        &commit.author_name,
                        &commit.author_email,
                    ]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&query)))
        };
        let mut visible: Vec<usize> = (0..self.rows.len())
            .filter(|&index| matches(&self.rows[index]))
            .collect();
        let commit = |index: &usize| &self.rows[*index].commit;
        match self.filters.sort {
            HistorySort::Topology => {}
            HistorySort::Newest => visible.sort_by_key(|row| std::cmp::Reverse(commit(row).date)),
            HistorySort::Oldest => visible.sort_by_key(|row| commit(row).date),
            HistorySort::Author => {
                visible.sort_by_cached_key(|row| sort_key(&commit(row).author_name));
            }
            HistorySort::Subject => {
                visible.sort_by_cached_key(|row| sort_key(&commit(row).subject));
            }
            HistorySort::Hash => visible.sort_by(|a, b| commit(a).hash.cmp(&commit(b).hash)),
        }
        self.visible = visible;
    }

    fn filters_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.session.read(cx).path().map(ToOwned::to_owned) {
            let filters = self.filters.clone();
            Preferences::update_repository(&path, cx, |saved| saved.history = filters);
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

    fn mark(&mut self, hash: &str) {
        self.selected = vec![hash.to_owned()];
        self.current = Some(hash.to_owned());
        self.anchor = self.current.clone();
    }

    /// Selects a commit, also one that is not in the list.
    pub fn select(&mut self, hash: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.mark(hash);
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
        let place = self.current_place();
        let next = place.map_or(0, |place| {
            place.saturating_add_signed(if older { 1 } else { -1 })
        });
        if Some(next) == place {
            return;
        }
        let Some(&row) = self.visible.get(next) else {
            return self.load_more(window, cx);
        };
        let hash = self.rows[row].commit.hash.clone();
        self.mark(&hash);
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
            for &row in range {
                let hash = &self.rows[row].commit.hash;
                if !self.selected.contains(hash) {
                    self.selected.push(hash.clone());
                }
            }
        } else if modifiers.secondary(cx) {
            match self.selected.iter().position(|chosen| chosen == hash) {
                Some(place) => drop(self.selected.remove(place)),
                None => self.selected.push(hash.to_owned()),
            }
            self.anchor = Some(hash.to_owned());
        } else {
            self.selected = vec![hash.to_owned()];
            self.anchor = Some(hash.to_owned());
        }
        self.current = (!self.selected.is_empty()).then(|| hash.to_owned());
        self.inspect(cx);
        cx.notify();
    }

    /// The two selected commits, in the order in which they were chosen.
    fn chosen_pair(&self) -> Option<(String, String)> {
        match &self.selected[..] {
            [from, to] => Some((from.clone(), to.clone())),
            _ => None,
        }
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
        let mut left = f32::from(event.bounds.left()) + 8.;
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

    /// The arrows move the edge of a column, Home gives its width back.
    fn resize_key(&mut self, column: Column, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let step = if event.keystroke.modifiers.shift {
            24.
        } else {
            8.
        };
        let mut widths = self.widths(cx);
        let width = *column.width(&mut widths);
        let width = match event.keystroke.key.as_str() {
            "left" => width - step,
            "right" => width + step,
            "home" => *column.width(&mut ColumnWidths::default()),
            _ => return,
        };
        let (min, max) = column.limits();
        cx.stop_propagation();
        Preferences::update(cx, |preferences| {
            *column.width(&mut preferences.columns) = width.clamp(min, max);
        });
        cx.notify();
    }

    fn header(&self, widths: &ColumnWidths, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let mut widths = widths.clone();
        let cells = Column::ALL
            .into_iter()
            .zip(&self.edges)
            .map(|(column, edge)| {
                let id = SharedString::from(format!("column-{column:?}"));
                h_flex()
                    .relative()
                    .flex_none()
                    .w(px(*column.width(&mut widths)))
                    .h_full()
                    .px(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(column.right(), |this| this.text_right())
                            .child(column.label().to_uppercase()),
                    )
                    .child(
                        reachable(div().id(id), cx)
                            .absolute()
                            .right(px(-5.))
                            .top_0()
                            .bottom_0()
                            .w(px(10.))
                            .cursor_col_resize()
                            .group("column")
                            .track_focus(edge)
                            .on_key_down(cx.listener(move |this, event, _, cx| {
                                this.resize_key(column, event, cx);
                            }))
                            .child(
                                div()
                                    .absolute()
                                    .top(px(7.))
                                    .bottom(px(7.))
                                    .left(px(5.))
                                    .w(px(1.))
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
            .px(px(8.))
            .bg(p.surface_secondary)
            .border_b_1()
            .border_color(p.border_subtle)
            .font_family(FONT_CAPTION)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_size(px(9.5))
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
        let graph = if self.filters.sort == HistorySort::Topology {
            graph_cell(row.clone(), is_head, cx).into_any_element()
        } else {
            icon("git-commit")
                .size(px(15.))
                .ml(px(12.))
                .text_color(p.primary)
                .into_any_element()
        };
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
            .enumerate()
            .map(|(index, it)| ref_badge(&it.name, it.kind, cx).id(("ref", index)))
            .zip(&refs)
            .map(|(badge, it)| badge.tooltip(hint(it.name.clone())));
        let this = cx.weak_entity();
        let badged = !refs.is_empty();
        let cell = |width: f32| div().flex_none().w(px(width)).px(px(8.)).truncate();
        div()
            .id(("commit", place))
            .w_full()
            .child(
                h_flex()
                    .id(("commit-row", place))
                    .h(px(ROW))
                    .w_full()
                    .px(px(8.))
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
                            .w(px(widths.graph))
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
                            .px(px(8.))
                            .gap(px(4.))
                            .overflow_hidden()
                            .children(badges)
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
                            .text_size(px(11.))
                            .text_color(p.text_secondary)
                            .child(commit.author_name.clone()),
                    )
                    .child(
                        cell(widths.date)
                            .id("date")
                            .text_right()
                            .text_size(px(10.))
                            .text_color(p.text_tertiary)
                            .child(date_time(commit.date))
                            .tooltip(hint(date_time(commit.date))),
                    )
                    .child(
                        cell(widths.hash)
                            .text_right()
                            .font_family(mono(cx))
                            .text_size(px(10.))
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
                            move |this, _, _, cx| {
                                if !this.selected.contains(&hash) {
                                    this.mark(&hash);
                                    cx.notify();
                                }
                            }
                        }),
                    ),
            )
            .context_menu(move |menu, window, cx| {
                let (hashes, pair) = this
                    .read_with(cx, |this, _| (this.selection(), this.chosen_pair()))
                    .unwrap_or_default();
                menus::commit_menu(menu, hashes, pair, window, cx)
            })
            .into_any_element()
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    fn current_place(&self) -> Option<usize> {
        self.current.as_deref().and_then(|hash| self.position(hash))
    }

    /// All commits that were read, whatever the filters say.
    pub fn count(&self) -> usize {
        self.rows.len()
    }

    /// The place of the current commit among all of them.
    pub fn current_row(&self) -> Option<usize> {
        let current = self.current.as_ref()?;
        self.rows.iter().position(|row| row.commit.hash == *current)
    }

    /// Reads more commits when a list shows its last ones.
    pub fn shown_until(&mut self, last: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_more && !self.loading && last + 80 >= self.rows.len() {
            cx.defer_in(window, |this, window, cx| this.load_more(window, cx));
        }
    }

    /// A row for a narrow list: lines, one reference and the subject.
    pub fn compact_row(
        &self,
        place: usize,
        history: &Entity<Self>,
        cx: &App,
    ) -> Option<AnyElement> {
        let p = *cx.palette();
        let row = self.rows.get(place)?;
        let hash = row.commit.hash.clone();
        let refs = self.refs_of(&hash);
        let is_head = refs.iter().any(|it| it.kind == RefKind::Head);
        let main = [RefKind::Branch, RefKind::Remote, RefKind::Tag];
        let main = main
            .into_iter()
            .find_map(|kind| refs.iter().find(|it| it.kind == kind));
        let current = self.current.as_ref() == Some(&hash);
        #[expect(clippy::cast_precision_loss, reason = "a few hundred lanes at most")]
        let width = (self.layout.width as f32 * LANE + 6.).clamp(28., 190.);
        let history = history.clone();
        let names = refs
            .iter()
            .filter(|it| matches!(it.kind, RefKind::Branch | RefKind::Remote));
        let names: Vec<_> = names.map(|it| it.name.as_str()).collect();
        let branches = match names.is_empty() {
            true => t("details.graphNoBranch"),
            false => names.join(", ").into(),
        };
        let (short, subject) = (short_hash(&hash).to_owned(), row.commit.subject.clone());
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
                    this.bg(p.surface_selected)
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
                .children(main.map(|it| {
                    let badge = ref_badge(&it.name, it.kind, cx);
                    badge.max_w(px(72.)).text_ellipsis()
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(row.commit.subject.clone()),
                )
                .tooltip(move |window, cx| {
                    let hint = commit_hint(short.clone(), branches.clone(), subject.clone(), cx);
                    let hint = hint.build(window, cx);
                    cx.new(|_| ComingHint(hint)).into()
                })
                .on_click(move |_, window, cx| {
                    history.update(cx, |history, cx| history.select(&hash, window, cx));
                })
                .into_any_element(),
        )
    }

    /// Quieter than the other fields, because it belongs to the row of the lists.
    fn query_field(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let writing = self.query.focus_handle(cx).contains_focused(window, cx);
        let (border, sign) = match writing {
            true => (p.primary, p.primary),
            false => (p.border_subtle, p.text_tertiary),
        };
        h_flex()
            .flex_grow(1.)
            .flex_shrink(0.)
            .flex_basis(px(180.))
            .h(px(34.))
            .pl(px(12.))
            .pr(px(4.))
            .rounded_full()
            .border_1()
            .border_color(border)
            .bg(p.surface_secondary)
            .child(icon("funnel").flex_none().size(px(13.)).text_color(sign))
            .child(
                Input::new(&self.query)
                    .appearance(false)
                    .small()
                    .font_family(FONT_BUTTON)
                    .text_size(px(11.))
                    .cleanable(true),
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
        authors.sort_by_cached_key(|(_, name)| sort_key(name));
        authors.insert(0, (String::new(), t("history.allAuthors")));
        let refs = vec![
            (RefFilter::All, t("history.allRefs")),
            (RefFilter::Branches, t("history.branchesOnly")),
            (RefFilter::Tags, t("history.tagsOnly")),
            (RefFilter::Head, t("history.headOnly")),
            (RefFilter::None, t("history.withoutRefs")),
        ];
        let sorts = vec![
            (HistorySort::Topology, t("history.sortTopology")),
            (HistorySort::Newest, t("history.sortNewest")),
            (HistorySort::Oldest, t("history.sortOldest")),
            (HistorySort::Author, t("history.sortAuthor")),
            (HistorySort::Subject, t("history.sortSubject")),
            (HistorySort::Hash, t("history.sortHash")),
        ];
        let (by_author, by_ref, by_sort) = (this.clone(), this.clone(), this);
        // They become narrower by the same amount.
        let list = |width: f32, least: f32| {
            div()
                .flex_basis(px(width))
                .flex_shrink(170. / width)
                .min_w(px(least))
        };
        h_flex()
            .flex_none()
            .h(px(51.))
            .px(px(12.))
            .gap(px(8.))
            .border_b_1()
            .border_color(p.border_subtle)
            .child(self.query_field(window, cx))
            // Gets the first room that is left.
            .child(
                list(170., 120.)
                    .flex_grow(1000.)
                    .max_w(px(180.))
                    .child(dropdown(
                        "author-filter",
                        authors,
                        &self.filters.author,
                        move |author, window, cx| {
                            let _ = by_author.update(cx, |this, cx| {
                                this.filters.author = author;
                                this.filters_changed(window, cx);
                            });
                        },
                    )),
            )
            .child(list(170., 120.).child(dropdown(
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
            .child(list(190., 140.).child(dropdown(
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
                        this.filters = HistoryFilters::default();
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
        let total = widths.graph + widths.message + widths.author + widths.date + widths.hash + 16.;
        let table = |header: AnyElement, rows: AnyElement| {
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
                        .child(header)
                        .child(div().flex_1().min_h_0().child(rows)),
                )
        };
        let message = if let Some(error) = &self.failed {
            Some(empty_state("warning", error.clone(), cx).into_any_element())
        } else if self.visible.is_empty() {
            Some(match self.loading {
                true => loading(t("history.loading"), cx).into_any_element(),
                false => empty_state("git-commit", t("history.empty"), cx).into_any_element(),
            })
        } else {
            None
        };
        let header = self.header(&widths, cx).into_any_element();
        let body = if let Some(message) = message {
            // The titles move sideways, the message stays in the middle.
            div()
                .relative()
                .size_full()
                .child(table(header, Empty.into_any_element()))
                .child(
                    div()
                        .absolute()
                        .top(px(36.))
                        .bottom_0()
                        .w_full()
                        .child(message),
                )
                .into_any_element()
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
            table(header, list.into_any_element()).into_any_element()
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
                    .child(enter(
                        ("history", self.switched.0),
                        point(px(0.), px(self.switched.1)),
                        div().size_full().child(body),
                    ))
                    .vertical_scrollbar(&self.scroll)
                    .horizontal_scrollbar(&self.horizontal),
            )
    }
}

#[expect(clippy::cast_precision_loss, reason = "a pixel more or less")]
fn row_top(place: usize) -> Pixels {
    px(place as f32 * ROW)
}

/// The first page of the history, longer when `wanted` comes later. When the
/// history is still the known one, the first page is enough.
fn read_down_to(
    repository: &gittree_core::git::Repository,
    known: Option<&str>,
    wanted: Option<&str>,
) -> Result<GraphPage> {
    let mut page = repository.graph_page(0, PAGE, None)?;
    if known == Some(&page.snapshot) {
        return Ok(page);
    }
    let Some(wanted) = wanted else {
        return Ok(page);
    };
    let mut checked = 0;
    while page.has_more && page.commits.len() < MAX_ANCHOR {
        if page.commits[checked..].iter().any(|it| it.hash == wanted) {
            break;
        }
        checked = page.commits.len();
        let next = repository.graph_page(page.next_offset, RELOAD, Some(&page.snapshot))?;
        // It moved again: what was read so far still fits together, and the
        // next page starts over.
        if next.snapshot != page.snapshot {
            break;
        }
        page.commits.extend(next.commits);
        page.next_offset = next.next_offset;
        page.has_more = next.has_more;
    }
    Ok(page)
}

/// Letters without accents and case, so that É stands next to E.
fn sort_key(text: &str) -> String {
    let marks = '\u{300}'..='\u{36f}';
    let letters = text.nfd().filter(|letter| !marks.contains(letter));
    letters.flat_map(char::to_lowercase).collect()
}

/// The tip of a commit comes from the side of the row.
struct ComingHint(AnyView);

impl Render for ComingHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let from = point(px(-4.), px(0.));
        enter_in(motion::FAST, "hint", from, div().child(self.0.clone()))
    }
}

fn commit_hint(hash: String, branches: SharedString, subject: String, cx: &App) -> Tooltip {
    let p = *cx.palette();
    Tooltip::element(move |_, cx| {
        let p = *cx.palette();
        let part = |label: &str, text: SharedString| {
            h_flex()
                .items_start()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        // Room for the longest label.
                        .w(px(62.))
                        .font_family(FONT_CAPTION)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_size(px(10.))
                        .text_color(p.text_tertiary)
                        .child(t(label).to_uppercase()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(relative(1.45))
                        .child(text),
                )
        };
        v_flex()
            .w(px(314.))
            .gap(px(4.))
            .text_size(px(11.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .pb(px(8.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .text_color(p.text_tertiary)
                    .child(icon("git-commit").size(px(11.)))
                    .child(div().font_family(mono(cx)).child(hash.clone())),
            )
            .child(part("details.graphBranch", branches.clone()))
            .child(part("details.graphMessage", subject.clone().into()))
    })
    .p(px(12.))
    .rounded(RADIUS)
    .border_color(p.border_default)
    .shadow(p.shadow(Height::Middle))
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
        bounds.top() - px(1.),
        bounds.center().y,
        bounds.bottom() + px(1.),
    );
    let mut line = |color: Hsla, draw: &dyn Fn(&mut PathBuilder)| {
        let mut path = PathBuilder::stroke(px(1.65));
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
    for &lane in &row.parents {
        let (from, to) = (point(x(row.lane), middle), point(x(lane), bottom));
        let color = p.lane(lane);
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
    // The edges of 1.x are half inside and half outside of its circles.
    let (radius, edge) = match row.parents.len() > 1 {
        true => (6.25, 2.5),
        false => (4.75, 1.5),
    };
    dot(radius, p.lane(row.lane), edge, p.surface_primary);
    if is_head {
        dot(9., gpui::transparent_black(), 2., p.graph_head);
    }
}
