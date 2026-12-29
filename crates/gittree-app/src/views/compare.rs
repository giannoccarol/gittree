//! Comparisons of branches and commits, and the reflog. They cover the window.

use gittree_core::git::{BranchComparison, CommitComparison, FileChange, GraphCommit, ReflogEntry};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, FontWeight, SharedString,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};

use super::diff_view::DiffView;
use super::menus;
use crate::assets::icon;
use crate::format::{day, error_text, exact_time, file_name, short_hash};
use crate::i18n::t;
use crate::session::{Screen, Session, SessionEvent};
use crate::theme::{ActivePalette, Height, RADIUS, RADIUS_COVER, mono};
use crate::tr;
use crate::ui::{
    Form, Tone, badge, code, empty_state, hint, loading, pill, small_icon_button, small_pill,
    title_block, toast, toast_error,
};
use crate::work::Work;

/// The frame of a screen that covers the window.
pub(super) fn cover(cx: &App) -> Div {
    let p = *cx.palette();
    v_flex()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .rounded(RADIUS_COVER)
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_shell)
        .shadow(p.shadow(Height::High))
}

/// The bar of a comparison, with the button that closes it.
fn bar(title: impl IntoElement, close: SharedString, sign: &'static str, cx: &App) -> Div {
    let p = *cx.palette();
    h_flex()
        .flex_none()
        .min_h(px(56.))
        .m(px(12.))
        .px(px(16.))
        .gap(px(12.))
        .rounded(RADIUS)
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_primary)
        .child(div().flex_1().min_w_0().child(title))
        .child(
            small_pill("close-comparison", close)
                .border_1()
                .icon(icon(sign))
                .on_click(|_, _, cx| leave(cx)),
        )
}

fn leave(cx: &mut App) {
    menus::show_screen(Screen::Workspace, cx);
}

fn arrow(cx: &App) -> impl IntoElement + use<> {
    icon("arrow-right")
        .size(px(16.))
        .text_color(cx.palette().text_tertiary)
}

/// The small capitals under or next to a number.
fn caption(text: SharedString, cx: &App) -> Div {
    div()
        .text_size(px(9.5))
        .text_color(cx.palette().text_tertiary)
        .child(text.to_uppercase())
}

fn number(value: usize) -> Div {
    div()
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(value.to_string())
}

// --- Two branches ---------------------------------------------------------

pub struct CompareBranches {
    source: String,
    target: String,
    result: Option<BranchComparison>,
    scroll: UniformListScrollHandle,
}

impl CompareBranches {
    pub fn new(
        source: String,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(repository) = Session::global(cx).read(cx).repository.clone() {
            let (base, compare) = (target.clone(), source.clone());
            let job = move || repository.compare_branches(&base, &compare, 100);
            cx.work(window, job, |this, result, window, cx| {
                match result {
                    Ok(result) => this.result = Some(result),
                    Err(error) => {
                        toast_error(&error, window, cx);
                        leave(cx);
                    }
                }
                cx.notify();
            });
        }
        Self {
            source,
            target,
            result: None,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

fn compared_commit(index: usize, commit: &GraphCommit, cx: &App) -> impl IntoElement + use<> {
    let p = *cx.palette();
    let hash = commit.hash.clone();
    h_flex()
        .id(("commit", index))
        .w_full()
        .h(px(31.))
        .px(px(16.))
        .gap(px(12.))
        .border_b_1()
        .border_color(p.border_subtle)
        .cursor_pointer()
        .hover(move |style| style.bg(p.surface_hover))
        .child(
            code(short_hash(&hash).to_owned(), cx)
                .flex_none()
                .w(px(60.))
                .text_size(px(11.))
                .text_color(p.text_tertiary),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .child(commit.subject.clone()),
        )
        .child(
            div()
                .flex_none()
                .w(px(120.))
                .truncate()
                .text_size(px(11.))
                .text_color(p.text_secondary)
                .child(commit.author_name.clone()),
        )
        .child(
            div()
                .flex_none()
                .w(px(80.))
                .text_right()
                .text_size(px(10.5))
                .text_color(p.text_tertiary)
                .child(day(commit.date)),
        )
        // The comparison stays: the commit is behind it, once it is closed.
        .on_click(move |_, _, cx| {
            Session::global(cx).update(cx, |_, cx| {
                cx.emit(SessionEvent::ShowCommit(hash.clone()));
            });
        })
}

impl Render for CompareBranches {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let Some(result) = &self.result else {
            return cover(cx).child(loading(t("common.loading"), cx));
        };
        let title = h_flex()
            .gap(px(8.))
            .child(badge(self.source.clone(), Tone::Branch, cx).max_w(px(420.)))
            .child(arrow(cx))
            .child(badge(self.target.clone(), Tone::Info, cx).max_w(px(420.)));
        let summary = h_flex()
            .flex_none()
            .mx(px(12.))
            .mb(px(12.))
            .px(px(16.))
            .py(px(12.))
            .rounded(RADIUS)
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_secondary)
            .child(
                v_flex()
                    .items_center()
                    .gap(px(4.))
                    .child(number(result.total_commits))
                    .child(caption(t("compare.commitsAhead"), cx)),
            );
        let list = uniform_list(
            "commits",
            result.commits.len(),
            cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                let commits = this.result.as_ref().map_or(&[][..], |it| &it.commits);
                range
                    .map(|index| compared_commit(index, &commits[index], cx))
                    .collect::<Vec<_>>()
            }),
        );
        cover(cx)
            .child(bar(title, t("compare.backToHistory"), "arrow-left", cx))
            .child(summary)
            .child(
                div()
                    .id("commit-list")
                    .flex_1()
                    .min_h_0()
                    .child(list.track_scroll(&self.scroll).size_full())
                    .vertical_scrollbar(&self.scroll),
            )
    }
}

// --- Several branches -----------------------------------------------------

/// Commits of each branch that another one does not have.
pub struct CompareMatrix {
    names: Vec<String>,
    /// By row, then column. `None` on the diagonal and after an error.
    cells: Option<Vec<Vec<Option<usize>>>>,
}

impl CompareMatrix {
    pub fn new(names: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        if let Some(repository) = Session::global(cx).read(cx).repository.clone() {
            let names = names.clone();
            let count = move |base: &String, compare: &String| {
                if base == compare {
                    return None;
                }
                let result = repository.compare_branches(base, compare, 1);
                result.ok().map(|result| result.total_commits)
            };
            let job = move || {
                let row = |base| names.iter().map(|compare| count(base, compare)).collect();
                names.iter().map(row).collect()
            };
            cx.work(window, job, |this, cells, _, cx| {
                this.cells = Some(cells);
                cx.notify();
            });
        }
        Self { names, cells: None }
    }
}

impl Render for CompareMatrix {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let Some(cells) = &self.cells else {
            return cover(cx).child(loading(t("common.loading"), cx));
        };
        let cell = || {
            h_flex()
                .flex_1()
                .min_w(px(120.))
                .h(px(32.))
                .px(px(12.))
                .justify_center()
                .border_b_1()
                .border_r_1()
                .border_color(p.border_subtle)
                .text_size(px(11.))
        };
        let name = |id: SharedString, text: &str| {
            cell()
                .id(id)
                .bg(p.surface_secondary)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_secondary)
                .tooltip(hint(text.to_owned()))
                .child(div().min_w_0().truncate().child(text.to_owned()))
        };
        let titles = self.names.iter().enumerate();
        let head = h_flex()
            .child(cell().bg(p.surface_secondary))
            .children(titles.map(|(index, text)| name(format!("column-{index}").into(), text)));
        let rows = cells.iter().enumerate().map(|(row, counts)| {
            let counts = counts.iter().enumerate().map(|(column, count)| {
                let place = cell().id((SharedString::from(format!("cell-{row}")), column));
                match count {
                    _ if row == column => place
                        .bg(p.surface_secondary)
                        .text_color(p.text_tertiary)
                        .child("—"),
                    None => place.text_color(p.error_text).child("!"),
                    Some(count) => {
                        let screen = Screen::CompareBranches {
                            source: self.names[column].clone(),
                            target: self.names[row].clone(),
                        };
                        place
                            .cursor_pointer()
                            .hover(move |style| style.bg(p.surface_hover).text_color(p.text_link))
                            .on_click(move |_, _, cx| menus::show_screen(screen.clone(), cx))
                            .child(count.to_string())
                    }
                }
            });
            h_flex()
                .child(name(format!("row-{row}").into(), &self.names[row]))
                .children(counts.collect::<Vec<_>>())
        });
        let title = h_flex()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(p.text_tertiary)
                    .child(t("sidebar.batchCompare")),
            )
            .child(badge(
                tr!("compare.branches", count = self.names.len()),
                Tone::Branch,
                cx,
            ));
        let table = v_flex()
            .min_w_full()
            .border_t_1()
            .border_l_1()
            .border_color(p.border_subtle)
            .child(head)
            .children(rows.collect::<Vec<_>>());
        cover(cx)
            .child(bar(title, t("compare.back"), "arrow-left", cx))
            .child(
                div()
                    .id("matrix")
                    .flex_1()
                    .min_h_0()
                    .p(px(12.))
                    .overflow_scroll()
                    .child(table),
            )
    }
}

// --- Two commits ----------------------------------------------------------

pub struct CompareCommits {
    from: String,
    to: String,
    result: Option<CommitComparison>,
    selected: Option<String>,
    diff: Entity<DiffView>,
    scroll: UniformListScrollHandle,
}

impl CompareCommits {
    pub fn new(from: String, to: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let diff = cx.new(DiffView::new);
        diff.update(cx, |diff, cx| {
            diff.show_message("cursor-click", t("commitCompare.selectFile"), cx);
        });
        if let Some(repository) = Session::global(cx).read(cx).repository.clone() {
            let (first, second) = (from.clone(), to.clone());
            let job = move || repository.compare_commits(&first, &second);
            cx.work(window, job, |this, result, window, cx| {
                match result {
                    Ok(result) => this.result = Some(result),
                    Err(error) => {
                        toast_error(&error, window, cx);
                        leave(cx);
                    }
                }
                cx.notify();
            });
        }
        Self {
            from,
            to,
            result: None,
            selected: None,
            diff,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn select(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = Session::global(cx).read(cx).repository.clone() else {
            return;
        };
        self.selected = Some(path.clone());
        self.diff.update(cx, DiffView::show_loading);
        let (from, to, file) = (self.from.clone(), self.to.clone(), path.clone());
        let job = move || repository.commit_file_diff(&from, &to, &file);
        cx.work(window, job, move |this, patch, _, cx| {
            if this.selected.as_ref() != Some(&path) {
                return;
            }
            this.diff.update(cx, |diff, cx| match patch {
                Ok(patch) if patch.binary => {
                    diff.show_message("file-lock", t("commitCompare.binaryFile"), cx);
                }
                Ok(patch) if patch.hunks.is_empty() => {
                    diff.show_message("check-circle", t("commitCompare.noDiff"), cx);
                }
                Ok(patch) => diff.show_files(vec![crate::diff::DiffFile::of_patch(&patch)], cx),
                Err(error) => diff.show_message("warning", error_text(&error).into(), cx),
            });
        });
        cx.notify();
    }

    fn file(&self, index: usize, file: &FileChange, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let (soft, color) = match file.status {
            'A' => (p.success_soft, p.success_text),
            'D' => (p.error_soft, p.error_text),
            'R' | 'C' => (p.info_soft, p.info),
            _ => (p.warning_soft, p.warning_text),
        };
        let path = file.path.clone();
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let full = match &file.old_path {
            Some(old) => format!("{old} › {path}"),
            None => path.clone(),
        };
        let selected = self.selected.as_ref() == Some(&path);
        h_flex()
            .id(("file", index))
            .w_full()
            .h(px(33.))
            .px(px(12.))
            .gap(px(8.))
            .border_b_1()
            .border_color(p.border_subtle)
            .cursor_pointer()
            .when(selected, |this| this.bg(p.surface_active))
            .when(!selected, |this| {
                this.hover(move |style| style.bg(p.surface_hover))
            })
            .tooltip(hint(full))
            .child(
                h_flex()
                    .flex_none()
                    .size(px(16.))
                    .justify_center()
                    .rounded(px(5.))
                    .bg(soft)
                    .text_color(color)
                    .font_family(mono(cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(10.))
                    .child(file.status.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .child(file_name(&path).to_owned()),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(px(100.))
                    .truncate()
                    .text_size(px(10.))
                    .text_color(p.text_tertiary)
                    .child(folder.to_owned()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select(path.clone(), window, cx);
            }))
            .into_any_element()
    }
}

impl Render for CompareCommits {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let Some(result) = &self.result else {
            return cover(cx).child(loading(t("commitCompare.loading"), cx));
        };
        let hash = |hash: &str| hash.get(..8).unwrap_or(hash).to_owned();
        let title = h_flex()
            .gap(px(8.))
            .child(badge(hash(&self.from), Tone::Success, cx))
            .child(arrow(cx))
            .child(badge(hash(&self.to), Tone::Branch, cx))
            .child(
                h_flex()
                    .pl(px(16.))
                    .gap(px(4.))
                    .items_baseline()
                    .child(number(result.files.len()))
                    .child(caption(t("commitCompare.filesChanged"), cx)),
            );
        let list = uniform_list(
            "files",
            result.files.len(),
            cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                let files = this.result.as_ref().map_or(&[][..], |it| &it.files);
                range
                    .map(|index| this.file(index, &files[index], cx))
                    .collect::<Vec<_>>()
            }),
        );
        let card = || {
            div()
                .h_full()
                .overflow_hidden()
                .rounded(RADIUS)
                .border_1()
                .border_color(p.border_subtle)
                .bg(p.surface_primary)
        };
        let files = card().id("file-list").flex_none().w(px(280.));
        let files = if result.files.is_empty() {
            files.child(empty_state("check-circle", t("commitCompare.noDiff"), cx))
        } else {
            files
                .child(list.track_scroll(&self.scroll).size_full())
                .vertical_scrollbar(&self.scroll)
        };
        cover(cx)
            .child(bar(title, t("commitCompare.close"), "x", cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap(px(12.))
                    .px(px(12.))
                    .pb(px(12.))
                    .child(files)
                    .child(card().flex_1().min_w_0().child(self.diff.clone())),
            )
    }
}

// --- Reflog ---------------------------------------------------------------

pub struct Reflog {
    entries: Option<Vec<ReflogEntry>>,
    scroll: UniformListScrollHandle,
}

impl Reflog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        if let Some(repository) = Session::global(cx).read(cx).repository.clone() {
            let job = move || repository.reflog(200);
            cx.work(window, job, |this, entries, window, cx| {
                match entries {
                    Ok(entries) => this.entries = Some(entries),
                    Err(error) => {
                        toast_error(&error, window, cx);
                        leave(cx);
                    }
                }
                cx.notify();
            });
        }
        Self {
            entries: None,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

/// A branch at an entry. The reflog closes once it is there.
pub fn branch_here(hash: String, window: &mut Window, cx: &mut App) {
    Form::new(t("reflog.createBranchTitle"))
        .prompt()
        .eyebrow(t("reflog.createBranch"))
        .action(t("reflog.createBranchAction"))
        .text("name", t("branchMenu.branchNameLabel"), "")
        .then(|_, cx| leave(cx))
        .attempt(
            window,
            cx,
            None,
            |values| tr!("reflog.branchCreated", branch = values.text("name")),
            move |values, repository| repository.create_branch(&values.text("name"), Some(&hash)),
        );
}

fn reflog_row(index: usize, entry: &ReflogEntry, wide: bool, cx: &App) -> AnyElement {
    let p = *cx.palette();
    let (branch, copied) = (entry.hash.clone(), entry.hash.clone());
    let row = SharedString::from(format!("reflog-{index}"));
    let hash = entry.hash.get(..8).unwrap_or(&entry.hash).to_owned();
    h_flex()
        .id(row.clone())
        .group(row.clone())
        .w_full()
        .h(px(37.))
        .px(px(12.))
        .gap(px(12.))
        .border_b_1()
        .border_color(p.border_subtle)
        .text_size(px(11.))
        .text_color(p.text_secondary)
        .hover(move |style| style.bg(p.surface_hover))
        .child(
            code(hash, cx)
                .flex_none()
                .w(px(84.))
                .text_size(px(11.))
                .text_color(p.text_link),
        )
        .when(wide, |this| {
            this.child(
                code(entry.selector.clone(), cx)
                    .id(("reflog-ref", index))
                    .flex_none()
                    .w(px(96.))
                    .truncate()
                    .text_size(px(11.))
                    .text_color(p.text_primary)
                    .tooltip(hint(entry.selector.clone())),
            )
        })
        .child(
            div()
                .id(("reflog-message", index))
                .flex_1()
                .min_w_0()
                .truncate()
                .tooltip(hint(entry.message.clone()))
                .child(entry.message.clone()),
        )
        .when(wide, |this| {
            this.child(
                div()
                    .flex_none()
                    .text_color(p.text_tertiary)
                    .child(exact_time(entry.date)),
            )
        })
        .child(
            h_flex()
                .flex_none()
                .gap(px(4.))
                .opacity(0.)
                .group_hover(row, |style| style.opacity(1.))
                .child(
                    small_icon_button(
                        ("reflog-branch", index),
                        "git-branch",
                        t("reflog.createBranch"),
                    )
                    .on_click(move |_, window, cx| branch_here(branch.clone(), window, cx)),
                )
                .child(
                    small_icon_button(("reflog-copy", index), "copy", t("reflog.copyHash"))
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            toast(Tone::Success, t("reflog.hashCopied"), window, cx);
                        }),
                ),
        )
        .into_any_element()
}

impl Render for Reflog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let Some(entries) = &self.entries else {
            return cover(cx).child(loading(t("common.loading"), cx));
        };
        let wide = window.viewport_size().width > px(720.);
        let body = div().id("reflog-area").flex_1().min_h_0().p(px(12.));
        let body = if entries.is_empty() {
            let text = t("reflog.empty");
            body.child(empty_state("clock-counter-clockwise", text, cx))
        } else {
            let list = uniform_list(
                "reflog",
                entries.len(),
                cx.processor(
                    move |this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                        let entries = this.entries.as_deref().unwrap_or_default();
                        range
                            .map(|index| reflog_row(index, &entries[index], wide, cx))
                            .collect::<Vec<_>>()
                    },
                ),
            );
            body.child(list.track_scroll(&self.scroll).size_full())
                .vertical_scrollbar(&self.scroll)
        };
        let title = title_block(t("reflog.eyebrow").to_uppercase(), t("reflog.title"), cx);
        cover(cx)
            .bg(p.surface_primary)
            .child(
                h_flex()
                    .flex_none()
                    .min_h(px(72.))
                    .px(px(16.))
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(div().flex_1().min_w_0().child(title))
                    .child(
                        pill("close-reflog", t("common.close"))
                            .icon(icon("x"))
                            .on_click(|_, _, cx| leave(cx)),
                    ),
            )
            .child(body)
    }
}
