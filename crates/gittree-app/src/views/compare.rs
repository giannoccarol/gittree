//! Comparisons of branches and commits, and the reflog.

use gittree_core::git::{BranchComparison, CommitComparison, ReflogEntry};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, FontWeight, SharedString,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};

use super::diff_view::{DiffView, state_icon};
use super::menus;
use crate::assets::icon;
use crate::diff::FileState;
use crate::format::{date, date_time, error_text, file_name, short_hash};
use crate::i18n::t;
use crate::session::{Screen, Session};
use crate::theme::{ActivePalette, mono};
use crate::tr;
use crate::ui::{
    Tone, badge, code, empty_state, heading, list_row, loading, panel, pill, small_icon_button,
    title_block, toast,
};
use crate::work::Work;

/// Loaded in the background.
enum Loaded<T> {
    Waiting,
    Ready(T),
    Failed(SharedString),
}

impl<T> From<gittree_core::Result<T>> for Loaded<T> {
    fn from(result: gittree_core::Result<T>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(error) => Self::Failed(error_text(&error).into()),
        }
    }
}

impl<T> Loaded<T> {
    fn show(&self, cx: &App, content: impl FnOnce(&T) -> AnyElement) -> AnyElement {
        match self {
            Self::Waiting => loading(t("common.loading"), cx).into_any_element(),
            Self::Failed(error) => empty_state("warning", error.clone(), cx).into_any_element(),
            Self::Ready(value) => content(value),
        }
    }
}

/// A view that takes the place of the workspace.
fn page(title: impl IntoElement, back: SharedString, body: AnyElement, cx: &App) -> Div {
    let p = *cx.palette();
    div().flex_1().min_h_0().flex().p(px(12.)).child(
        panel(cx)
            .flex_1()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(72.))
                    .px(px(20.))
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(div().flex_1().min_w_0().child(title))
                    .child(
                        pill("back", back)
                            .icon(icon("arrow-left"))
                            .on_click(|_, _, cx| {
                                menus::show_screen(Screen::Workspace, cx);
                            }),
                    ),
            )
            .child(div().flex_1().min_h_0().child(body)),
    )
}

// --- Two branches ---------------------------------------------------------

pub struct CompareBranches {
    source: String,
    target: String,
    result: Loaded<BranchComparison>,
    diff: Entity<DiffView>,
    scroll: UniformListScrollHandle,
}

impl CompareBranches {
    pub fn new(
        source: String,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let diff = cx.new(DiffView::new);
        if let Some(repository) = Session::global(cx).read(cx).repository.clone() {
            let (base, compare) = (target.clone(), source.clone());
            let job = move || repository.compare_branches(&base, &compare, 200);
            cx.work(window, job, |this, result, _, cx| {
                if let Ok(result) = &result {
                    this.diff
                        .update(cx, |diff, cx| diff.show_patch(&result.diff.text, cx));
                }
                this.result = result.into();
                cx.notify();
            });
        }
        let scroll = UniformListScrollHandle::new();
        Self {
            source,
            target,
            result: Loaded::Waiting,
            diff,
            scroll,
        }
    }
}

impl Render for CompareBranches {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let title = h_flex()
            .gap(px(10.))
            .child(badge(self.source.clone(), Tone::Info, cx).max_w(px(320.)))
            .child(
                icon("arrow-right")
                    .size(px(14.))
                    .text_color(p.text_tertiary),
            )
            .child(badge(self.target.clone(), Tone::Neutral, cx).max_w(px(320.)))
            .when_some(
                match &self.result {
                    Loaded::Ready(result) => Some(result.total_commits),
                    _ => None,
                },
                |this, count| {
                    this.child(
                        h_flex()
                            .pl(px(12.))
                            .gap(px(6.))
                            .child(heading(count.to_string()))
                            .child(
                                div()
                                    .text_color(p.text_secondary)
                                    .child(t("compare.commitsAhead")),
                            ),
                    )
                },
            );
        let body = self.result.show(cx, |result| {
            let commits = result.commits.clone();
            let list = uniform_list("commits", commits.len(), move |range, _, cx| {
                let p = *cx.palette();
                range
                    .map(|index| {
                        let commit = &commits[index];
                        let hash = commit.hash.clone();
                        list_row(("commit", index), false, cx)
                            .h(px(48.))
                            .px(px(10.))
                            .gap(px(10.))
                            .child(
                                code(short_hash(&hash).to_owned(), cx)
                                    .flex_none()
                                    .text_color(p.text_link),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(commit.subject.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.))
                                            .text_color(p.text_tertiary)
                                            .child(format!(
                                                "{} · {}",
                                                commit.author_name,
                                                date(commit.date)
                                            )),
                                    ),
                            )
                            .on_click(move |_, window, cx| {
                                menus::show_commit(hash.clone(), window, cx)
                            })
                    })
                    .collect::<Vec<_>>()
            });
            h_flex()
                .size_full()
                .items_stretch()
                .child(
                    div()
                        .id("commit-list")
                        .flex_none()
                        .w(px(380.))
                        .h_full()
                        .p(px(8.))
                        .border_r_1()
                        .border_color(p.border_subtle)
                        .child(list.track_scroll(&self.scroll).size_full())
                        .vertical_scrollbar(&self.scroll),
                )
                .child(div().flex_1().min_w_0().h_full().child(self.diff.clone()))
                .into_any_element()
        });
        page(title, t("compare.backToHistory"), body, cx)
    }
}

// --- Several branches -----------------------------------------------------

/// Commits of each branch that another one does not have.
pub struct CompareMatrix {
    names: Vec<String>,
    /// By row, then column. `None` on the diagonal and after an error.
    cells: Loaded<Vec<Vec<Option<usize>>>>,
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
                this.cells = Loaded::Ready(cells);
                cx.notify();
            });
        }
        Self {
            names,
            cells: Loaded::Waiting,
        }
    }
}

impl Render for CompareMatrix {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let cell = || {
            div()
                .flex_none()
                .w(px(150.))
                .h(px(44.))
                .px(px(10.))
                .flex()
                .items_center()
                .border_b_1()
                .border_r_1()
                .border_color(p.border_subtle)
        };
        let name = |text: &str| {
            cell()
                .bg(p.surface_secondary)
                .font_family(mono(cx))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().truncate().child(text.to_owned()))
        };
        let body = self.cells.show(cx, |cells| {
            let head = h_flex()
                .child(cell().bg(p.surface_secondary))
                .children(self.names.iter().map(|text| name(text)));
            let rows = cells.iter().enumerate().map(|(row, counts)| {
                let counts = counts.iter().enumerate().map(|(column, count)| {
                    let text = match count {
                        _ if row == column => "—".to_owned(),
                        Some(count) => count.to_string(),
                        None => "!".to_owned(),
                    };
                    let screen = Screen::CompareBranches {
                        source: self.names[column].clone(),
                        target: self.names[row].clone(),
                    };
                    cell()
                        .id((SharedString::from(format!("cell-{row}")), column))
                        .justify_center()
                        .child(text)
                        .when(row == column, |this| this.text_color(p.text_tertiary))
                        .when(row != column, |this| {
                            this.cursor_pointer()
                                .hover(move |style| style.bg(p.surface_hover))
                                .on_click(move |_, _, cx| menus::show_screen(screen.clone(), cx))
                        })
                });
                h_flex()
                    .child(name(&self.names[row]))
                    .children(counts.collect::<Vec<_>>())
            });
            div()
                .id("matrix")
                .size_full()
                .p(px(20.))
                .overflow_scroll()
                .child(v_flex().child(head).children(rows.collect::<Vec<_>>()))
                .into_any_element()
        });
        let title = title_block(
            t("sidebar.batchCompare").to_uppercase(),
            tr!("sidebar.batchSelected", count = self.names.len()),
            cx,
        );
        page(title, t("compare.back"), body, cx)
    }
}

// --- Two commits ----------------------------------------------------------

pub struct CompareCommits {
    from: String,
    to: String,
    result: Loaded<CommitComparison>,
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
                let first = result.as_ref().ok().and_then(|result| result.files.first());
                let first = first.map(|file| file.path.clone());
                this.result = result.into();
                if let Some(path) = first {
                    this.select(path, window, cx);
                }
                cx.notify();
            });
        }
        let scroll = UniformListScrollHandle::new();
        Self {
            from,
            to,
            result: Loaded::Waiting,
            selected: None,
            diff,
            scroll,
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
}

impl Render for CompareCommits {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let count = match &self.result {
            Loaded::Ready(result) => result.files.len(),
            _ => 0,
        };
        let title = h_flex()
            .gap(px(10.))
            .child(
                badge(short_hash(&self.from).to_owned(), Tone::Success, cx).font_family(mono(cx)),
            )
            .child(
                icon("arrow-right")
                    .size(px(14.))
                    .text_color(p.text_tertiary),
            )
            .child(badge(short_hash(&self.to).to_owned(), Tone::Info, cx).font_family(mono(cx)))
            .child(
                h_flex()
                    .pl(px(12.))
                    .gap(px(6.))
                    .child(heading(count.to_string()))
                    .child(
                        div()
                            .text_color(p.text_secondary)
                            .child(t("commitCompare.filesChanged")),
                    ),
            );
        let body = self.result.show(cx, |result| {
            if result.files.is_empty() {
                return empty_state("check-circle", t("commitCompare.noDiff"), cx)
                    .into_any_element();
            }
            let list = uniform_list(
                "files",
                result.files.len(),
                cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                    let Loaded::Ready(result) = &this.result else {
                        return Vec::new();
                    };
                    let p = *cx.palette();
                    let row = |index: usize| {
                        let file = &result.files[index];
                        let state = match file.status {
                            'A' => FileState::Added,
                            'D' => FileState::Removed,
                            'R' | 'C' => FileState::Renamed,
                            _ => FileState::Modified,
                        };
                        let path = file.path.clone();
                        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
                        list_row(("file", index), this.selected.as_ref() == Some(&path), cx)
                            .h(px(44.))
                            .px(px(8.))
                            .gap(px(10.))
                            .child(state_icon(state, cx))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono(cx))
                                    .text_size(px(12.))
                                    .child(div().truncate().child(file_name(&path).to_owned()))
                                    .when(!folder.is_empty(), |this| {
                                        this.child(
                                            div()
                                                .truncate()
                                                .text_size(px(10.5))
                                                .text_color(p.text_tertiary)
                                                .child(folder.to_owned()),
                                        )
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select(path.clone(), window, cx);
                            }))
                    };
                    range.map(row).collect::<Vec<_>>()
                }),
            );
            h_flex()
                .size_full()
                .items_stretch()
                .child(
                    div()
                        .id("file-list")
                        .flex_none()
                        .w(px(320.))
                        .h_full()
                        .p(px(8.))
                        .border_r_1()
                        .border_color(p.border_subtle)
                        .child(list.track_scroll(&self.scroll).size_full())
                        .vertical_scrollbar(&self.scroll),
                )
                .child(div().flex_1().min_w_0().h_full().child(self.diff.clone()))
                .into_any_element()
        });
        page(title, t("compare.backToHistory"), body, cx)
    }
}

// --- Reflog ---------------------------------------------------------------

pub struct Reflog {
    entries: Loaded<Vec<ReflogEntry>>,
    scroll: UniformListScrollHandle,
}

impl Reflog {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        if let Some(repository) = Session::global(cx).read(cx).repository.clone() {
            cx.work(
                window,
                move || repository.reflog(500),
                |this, entries, _, cx| {
                    this.entries = entries.into();
                    cx.notify();
                },
            );
        }
        Self {
            entries: Loaded::Waiting,
            scroll: UniformListScrollHandle::new(),
        }
    }
}

fn reflog_row(index: usize, entry: &ReflogEntry, cx: &App) -> impl IntoElement + use<> {
    let p = *cx.palette();
    let (branch, copied) = (entry.hash.clone(), entry.hash.clone());
    h_flex()
        .w_full()
        .h(px(44.))
        .px(px(12.))
        .gap(px(14.))
        .border_b_1()
        .border_color(p.border_subtle)
        .child(
            code(short_hash(&entry.hash).to_owned(), cx)
                .flex_none()
                .w(px(70.))
                .text_color(p.text_link),
        )
        .child(
            code(entry.selector.clone(), cx)
                .flex_none()
                .w(px(110.))
                .truncate()
                .text_color(p.text_secondary),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(entry.message.clone()),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(p.text_tertiary)
                .child(date_time(entry.date)),
        )
        .child(
            small_icon_button(
                ("reflog-branch", index),
                "git-branch",
                t("reflog.createBranch"),
            )
            .on_click(move |_, window, cx| menus::branch_at_commit(branch.clone(), window, cx)),
        )
        .child(
            small_icon_button(("reflog-copy", index), "copy", t("reflog.copyHash")).on_click(
                move |_, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    toast(Tone::Success, t("reflog.hashCopied"), window, cx);
                },
            ),
        )
}

impl Render for Reflog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.entries.show(cx, |entries| {
            if entries.is_empty() {
                let text = t("reflog.empty");
                return empty_state("clock-counter-clockwise", text, cx).into_any_element();
            }
            let list = uniform_list(
                "reflog",
                entries.len(),
                cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                    let Loaded::Ready(entries) = &this.entries else {
                        return Vec::new();
                    };
                    range
                        .map(|index| reflog_row(index, &entries[index], cx))
                        .collect::<Vec<_>>()
                }),
            );
            div()
                .id("reflog-area")
                .size_full()
                .p(px(8.))
                .child(list.track_scroll(&self.scroll).size_full())
                .vertical_scrollbar(&self.scroll)
                .into_any_element()
        });
        let title = title_block(t("reflog.eyebrow").to_uppercase(), t("reflog.title"), cx);
        page(title, t("common.close"), body, cx)
    }
}
