//! The merge window: what a merge would bring, and the ways to do it.

use gittree_core::git::status::Status;
use gittree_core::git::{BranchComparison, MergePreview, MergeStrategy, OperationState};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, SharedString,
    Window, div, px,
};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{Disableable, h_flex, v_flex};
use std::collections::BTreeSet;

use super::diff_view::DiffView;
use super::shell::RestoreInspector;
use crate::assets::icon;
use crate::format::{date, short_hash};
use crate::i18n::t;
use crate::preferences::WorkspaceMode;
use crate::session::{Screen, Session};
use crate::theme::ActivePalette;
use crate::tr;
use crate::ui::{
    Segment, Tone, badge, code, empty_state, eyebrow, loading, pill, primary, secondary_text,
    segmented, small_pill, toast, toast_error,
};
use crate::work::Work;

/// Commits listed in the window, and those read to count them.
const SHOWN_COMMITS: usize = 40;

struct Loaded {
    comparison: BranchComparison,
    preview: MergePreview,
    status: Status,
}

pub struct Merge {
    session: Entity<Session>,
    source: String,
    target: String,
    strategy: MergeStrategy,
    loaded: Option<Loaded>,
    refreshing: bool,
    /// A merge is running; `true` when a push follows.
    running: Option<bool>,
    diff: Entity<DiffView>,
    focus: FocusHandle,
}

impl Focusable for Merge {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Merge {
    pub fn new(
        source: String,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            session: Session::global(cx),
            source,
            target,
            strategy: MergeStrategy::NoFastForward,
            loaded: None,
            refreshing: false,
            running: None,
            diff: cx.new(DiffView::new),
            focus: cx.focus_handle(),
        };
        this.focus.focus(window, cx);
        this.load(false, window, cx);
        this
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if !self.is_running() {
            self.session
                .update(cx, |session, cx| session.show_screen(Screen::Workspace, cx));
        }
    }

    fn load(&mut self, again: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        let (source, target) = (self.source.clone(), self.target.clone());
        self.refreshing = again;
        cx.notify();
        let job = move || -> gittree_core::Result<Loaded> {
            Ok(Loaded {
                comparison: repository.compare_branches(&target, &source, SHOWN_COMMITS)?,
                preview: repository.preview_merge(&source)?,
                status: repository.status()?,
            })
        };
        cx.work(window, job, move |this, loaded, window, cx| {
            this.refreshing = false;
            match loaded {
                Ok(loaded) => {
                    this.diff.update(cx, |diff, cx| {
                        match loaded.comparison.diff.text.is_empty() {
                            true => {
                                diff.show_message(
                                    "git-diff",
                                    t("mergeWorkspace.noDiffPreview"),
                                    cx,
                                );
                            }
                            false => diff.show_patch(&loaded.comparison.diff.text, cx),
                        }
                    });
                    this.loaded = Some(loaded);
                    if again {
                        toast(
                            Tone::Success,
                            t("mergeWorkspace.previewRefreshed"),
                            window,
                            cx,
                        );
                    }
                }
                Err(error) => {
                    toast_error(&error, window, cx);
                    if !again {
                        this.close(cx);
                    }
                }
            }
            cx.notify();
        });
    }

    fn run(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let Some(repository) = session.repository.clone() else {
            return;
        };
        if self.is_running() || !self.blocking_files().is_empty() {
            return;
        }
        let (source, target, strategy) = (self.source.clone(), self.target.clone(), self.strategy);
        let remote = push_remote(session, &target);
        self.running = Some(push);
        cx.notify();
        let job = move || {
            let merged = repository.merge(&source, strategy);
            let pushed = match (&merged, push) {
                (Ok(()), true) => Some(repository.push(&remote, Some(&target), true)),
                _ => None,
            };
            let stopped = merged
                .is_err()
                .then(|| repository.operation_state().ok().flatten());
            (merged, pushed, stopped.flatten())
        };
        cx.work(
            window,
            job,
            move |this, (merged, pushed, stopped), window, cx| {
                this.running = None;
                let done = merged.is_ok();
                let conflicts =
                    stopped.is_some_and(|state: OperationState| !state.conflicts.is_empty());
                match (merged, pushed) {
                    (Err(error), _) => toast_error(&error, window, cx),
                    (Ok(()), None) => {
                        toast(
                            Tone::Success,
                            t("mergeWorkspace.mergeCompleted"),
                            window,
                            cx,
                        );
                    }
                    (Ok(()), Some(Ok(()))) => {
                        toast(
                            Tone::Success,
                            t("mergeWorkspace.mergeAndPushCompleted"),
                            window,
                            cx,
                        );
                    }
                    (Ok(()), Some(Err(error))) => {
                        let error = crate::format::error_text(&error);
                        toast(
                            Tone::Error,
                            tr!("mergeWorkspace.pushFailed", error = error),
                            window,
                            cx,
                        );
                    }
                }
                this.session.update(cx, |session, cx| {
                    // The resolver finishes what this merge started.
                    session.push_after_merge = push && conflicts;
                    if done {
                        session.show_screen(Screen::Workspace, cx);
                    }
                    session.refresh(None, window, cx);
                });
                cx.notify();
            },
        );
    }

    fn stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        let message = format!(
            "GitTree: before merging {} into {}",
            self.source, self.target
        );
        cx.work(
            window,
            move || repository.stash(Some(&message)),
            |this, stashed, window, cx| match stashed {
                Ok(_) => {
                    toast(
                        Tone::Success,
                        t("mergeWorkspace.changesStashed"),
                        window,
                        cx,
                    );
                    this.session
                        .update(cx, |session, cx| session.refresh(None, window, cx));
                    this.load(false, window, cx);
                }
                Err(error) => toast_error(&error, window, cx),
            },
        );
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let chip = |name: &str, soft| {
            code(name.to_owned(), cx)
                .px(px(9.))
                .py(px(3.))
                .rounded(px(12.))
                .max_w(px(280.))
                .truncate()
                .bg(if soft {
                    p.primary_soft
                } else {
                    p.surface_tertiary
                })
        };
        let conflicts = self
            .loaded
            .as_ref()
            .map(|loaded| loaded.preview.conflicts.len());
        h_flex()
            .flex_none()
            .h(px(60.))
            .px(px(16.))
            .gap(px(12.))
            .child(eyebrow(t("mergeWorkspace.mergeAction").to_uppercase(), cx))
            .child(chip(&self.source, true))
            .child(
                icon("arrow-right")
                    .size(px(14.))
                    .text_color(p.text_tertiary),
            )
            .child(chip(&self.target, false))
            .child(div().flex_1())
            .child(
                small_pill("merge-refresh", t("mergeWorkspace.refreshPreview"))
                    .h(px(28.))
                    .icon(icon("arrows-clockwise"))
                    .loading(self.refreshing)
                    .disabled(self.refreshing || self.is_running() || self.loaded.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.load(true, window, cx))),
            )
            .children(conflicts.map(|count| match count {
                0 => badge(t("mergeWorkspace.noConflictsBadge"), Tone::Success, cx),
                _ => badge(
                    tr!("mergeWorkspace.conflictsBadge", count = count),
                    Tone::Error,
                    cx,
                ),
            }))
            .child(
                pill("merge-close", t("common.close"))
                    .icon(icon("x"))
                    .disabled(self.is_running())
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
    }

    fn summary(&self, loaded: &Loaded, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let preview = &loaded.preview;
        let total = loaded.comparison.total_commits;
        let stat = |label: &str, value: usize, warn: bool| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(p.text_tertiary)
                        .truncate()
                        .child(t(label).to_uppercase()),
                )
                .child(
                    div()
                        .text_size(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(warn, |this| this.text_color(p.warning_text))
                        .child(value.to_string()),
                )
        };
        let commits = loaded
            .comparison
            .commits
            .iter()
            .take(SHOWN_COMMITS)
            .map(|commit| {
                h_flex()
                    .h(px(30.))
                    .flex_none()
                    .px(px(16.))
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .text_size(px(11.))
                    .child(
                        code(short_hash(&commit.hash).to_owned(), cx)
                            .flex_none()
                            .text_color(p.text_tertiary),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(commit.subject.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(90.))
                            .truncate()
                            .text_color(p.text_secondary)
                            .child(commit.author_name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(p.text_tertiary)
                            .child(date(commit.date)),
                    )
            });
        let commits: Vec<_> = commits.collect();
        let title = format!("{} ({total})", t("mergeWorkspace.commits"));
        v_flex()
            .flex_none()
            .w(px(340.))
            .min_h_0()
            .gap(px(16.))
            .child(
                section(t("mergeWorkspace.summary"), None, cx)
                    .flex_none()
                    .child(
                        h_flex()
                            .p(px(12.))
                            .gap(px(12.))
                            .items_start()
                            .child(stat("mergeWorkspace.commitsToMerge", total, false))
                            .child(stat(
                                "mergeWorkspace.filesChanged",
                                preview.changed_files.len(),
                                false,
                            ))
                            .child(stat(
                                "mergeWorkspace.conflictsShort",
                                preview.conflicts.len(),
                                !preview.conflicts.is_empty(),
                            )),
                    ),
            )
            .child(
                section(title.into(), None, cx)
                    .flex_1()
                    .min_h(px(110.))
                    .child(
                        v_flex()
                            .id("merge-commits")
                            .flex_1()
                            .min_h_0()
                            .children(commits)
                            .when(total > SHOWN_COMMITS, |this| {
                                let more = total - SHOWN_COMMITS;
                                this.child(
                                    secondary_text(
                                        tr!("mergeWorkspace.conflictPredictionMore", count = more),
                                        cx,
                                    )
                                    .p(px(10.)),
                                )
                            })
                            .overflow_y_scrollbar(),
                    ),
            )
            .child(
                section(t("mergeWorkspace.riskAssessment"), None, cx)
                    .flex_none()
                    .child(
                        v_flex()
                            .px(px(16.))
                            .py(px(4.))
                            .children(self.risks(loaded, cx)),
                    ),
            )
    }

    /// Files with local changes that stop the merge.
    fn blocking_files(&self) -> Vec<String> {
        let Some(loaded) = &self.loaded else {
            return Vec::new();
        };
        let merge_commit = self.strategy == MergeStrategy::NoFastForward
            || loaded.preview.can_fast_forward != Some(true);
        loaded
            .status
            .blocking_merge(&loaded.preview.changed_files, merge_commit)
    }

    fn risks(&self, loaded: &Loaded, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = *cx.palette();
        let blocking = self.blocking_files();
        let local = loaded.status.files.len();
        let total = loaded.comparison.total_commits;
        let authors: BTreeSet<_> = loaded
            .comparison
            .commits
            .iter()
            .map(|commit| commit.author_name.clone())
            .collect();
        let authors = authors.into_iter().take(3).collect::<Vec<_>>().join(", ");
        let mut risks = Vec::new();
        if !blocking.is_empty() {
            let mut files = blocking
                .iter()
                .take(4)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            if blocking.len() > 4 {
                files.push('…');
            }
            let actions = h_flex()
                .mt(px(6.))
                .gap(px(6.))
                .child(
                    small_pill("merge-view", t("mergeWorkspace.viewChanges")).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.session.update(cx, |session, cx| {
                                session.set_mode(WorkspaceMode::Changes, window, cx);
                            });
                        }),
                    ),
                )
                .child(
                    small_pill("merge-stash", t("mergeWorkspace.stashAndContinue"))
                        .icon(icon("archive"))
                        .on_click(cx.listener(|this, _, window, cx| this.stash(window, cx))),
                );
            risks.push((
                "warning",
                t("mergeWorkspace.localChangesTitle"),
                tr!("mergeWorkspace.localChangesDetail", files = files),
                Some(actions),
            ));
        } else if local > 0 {
            risks.push((
                "check-circle",
                t("mergeWorkspace.localChangesKeptTitle"),
                tr!("mergeWorkspace.localChangesKeptDetail", count = local),
                None,
            ));
        }
        if loaded.preview.can_fast_forward == Some(true) {
            risks.push((
                "lightning",
                t("mergeWorkspace.ff"),
                tr!("mergeWorkspace.ffAvailable", branch = self.source),
                None,
            ));
        }
        risks.push((
            "info",
            tr!(
                "mergeWorkspace.commitsFrom",
                count = total,
                source = self.source
            ),
            tr!("mergeWorkspace.commitsBy", authors = authors),
            None,
        ));
        if !loaded.preview.conflicts.is_empty() {
            risks.push((
                "arrows-clockwise",
                t("mergeWorkspace.externalFixHintTitle"),
                t("mergeWorkspace.externalFixHintDetail"),
                None,
            ));
        }
        let rows = risks
            .into_iter()
            .enumerate()
            .map(|(index, (name, title, detail, actions))| {
                let color = if name == "warning" {
                    p.warning
                } else {
                    p.text_link
                };
                h_flex()
                    .items_start()
                    .py(px(10.))
                    .gap(px(8.))
                    .when(index > 0, |this| {
                        this.border_t_1().border_color(p.border_subtle)
                    })
                    .child(icon(name).size(px(14.)).mt(px(3.)).text_color(color))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(p.text_tertiary)
                                    .child(detail),
                            )
                            .children(actions),
                    )
                    .into_any_element()
            });
        rows.collect()
    }

    fn incoming(&self, loaded: &Loaded, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let conflicts = &loaded.preview.conflicts;
        let count = loaded.preview.changed_files.len();
        let more = conflicts.len().saturating_sub(6);
        let mut names = conflicts
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if more > 0 {
            names += &format!(
                " {}",
                tr!("mergeWorkspace.conflictPredictionMore", count = more)
            );
        }
        let note = |key: &str| {
            div()
                .text_size(px(11.))
                .text_color(p.text_secondary)
                .child(t(key))
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap(px(16.))
            .when(!conflicts.is_empty(), |this| {
                this.child(
                    v_flex()
                        .flex_none()
                        .p(px(14.))
                        .gap(px(8.))
                        .rounded(px(16.))
                        .border_1()
                        .border_color(p.warning)
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .text_color(p.warning_text)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(icon("warning").size(px(15.)))
                                .child(t("mergeWorkspace.conflictPredictionTitle")),
                        )
                        .child(note("mergeWorkspace.conflictPredictionDetail"))
                        .child(
                            code(names, cx)
                                .px(px(12.))
                                .py(px(8.))
                                .rounded(px(10.))
                                .bg(p.surface_secondary),
                        )
                        .child(note("mergeWorkspace.conflictWillOpenResolver")),
                )
            })
            .child(
                section(t("mergeWorkspace.incomingChanges"), Some(count), cx)
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .pt(px(10.))
                            .child(self.diff.clone()),
                    )
                    .when(loaded.comparison.diff.truncated, |this| {
                        let shown = loaded.comparison.diff.text.lines().count();
                        let text = tr!("mergeWorkspace.diffPreviewTruncated", shown = shown);
                        this.child(secondary_text(text, cx).p(px(10.)))
                    }),
            )
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let blocked = self.loaded.is_none() || !self.blocking_files().is_empty();
        let this = cx.weak_entity();
        let strategies = segmented(
            "merge-strategy",
            28.,
            [
                Segment::new(MergeStrategy::FastForward, t("mergeWorkspace.ff")),
                Segment::new(MergeStrategy::NoFastForward, t("mergeWorkspace.noff")),
                Segment::new(MergeStrategy::Squash, t("mergeWorkspace.squash")),
            ],
            self.strategy,
            move |strategy, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    if !this.is_running() {
                        this.strategy = strategy;
                        cx.notify();
                    }
                });
            },
            cx,
        );
        let description = match self.strategy {
            MergeStrategy::FastForward => t("mergeWorkspace.ffDesc"),
            MergeStrategy::NoFastForward => t("mergeWorkspace.noffDesc"),
            MergeStrategy::Squash => t("mergeWorkspace.squashDesc"),
        };
        h_flex()
            .flex_none()
            .h(px(60.))
            .px(px(16.))
            .gap(px(12.))
            .border_t_1()
            .border_color(p.border_subtle)
            .child(div().flex_none().child(strategies))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .child(description),
            )
            .child(
                primary("merge-run", t("mergeWorkspace.mergeAction"))
                    .icon(icon("git-merge"))
                    .loading(self.running == Some(false))
                    .disabled(blocked || self.is_running())
                    .when(blocked, |this| {
                        this.tooltip(t("mergeWorkspace.mergeBlocked"))
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.run(false, window, cx))),
            )
            .child(
                pill("merge-push", t("mergeWorkspace.mergeAndPush"))
                    .icon(icon("upload-simple"))
                    .loading(self.running == Some(true))
                    .disabled(blocked || self.is_running())
                    .on_click(cx.listener(|this, _, window, cx| this.run(true, window, cx))),
            )
    }
}

/// The remote that already has the branch, or the usual one.
pub fn push_remote(session: &Session, branch: &str) -> String {
    let branch = session
        .branches
        .branches
        .iter()
        .find(|it| it.name == branch);
    let upstream = branch.and_then(|branch| branch.remote.clone());
    upstream
        .or_else(|| session.default_remote())
        .unwrap_or_else(|| "origin".to_owned())
}

fn section(title: SharedString, count: Option<usize>, cx: &App) -> Div {
    let p = *cx.palette();
    v_flex()
        .rounded(px(16.))
        .border_1()
        .border_color(p.border_subtle)
        .overflow_hidden()
        .child(
            h_flex()
                .flex_none()
                .h(px(36.))
                .px(px(12.))
                .rounded_t(px(15.))
                .border_b_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child(div().flex_1().child(title))
                .children(count.map(|count| count.to_string())),
        )
}

#[derive(Clone, Copy, PartialEq)]
pub enum Step {
    Done,
    Active,
    Warning,
    Next,
}

/// The progress of a merge.
pub fn stepper(steps: Vec<(SharedString, Step)>, cx: &App) -> Div {
    let p = *cx.palette();
    let mut row = h_flex()
        .flex_none()
        .h(px(37.))
        .px(px(16.))
        .gap(px(8.))
        .border_t_1()
        .border_b_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .text_size(px(11.));
    for (index, (label, step)) in steps.into_iter().enumerate() {
        if index > 0 {
            let color = if step == Step::Next {
                p.border_default
            } else {
                p.text_tertiary
            };
            row = row.child(div().w(px(28.)).h(px(1.)).bg(color));
        }
        let (background, color) = match step {
            Step::Done => (p.success_soft, p.success_text),
            Step::Active | Step::Warning => (p.primary, p.text_inverse),
            Step::Next => (p.surface_primary, p.text_tertiary),
        };
        let mark = match step {
            Step::Done => icon("check").size(px(11.)).into_any_element(),
            Step::Warning => icon("warning").size(px(11.)).into_any_element(),
            _ => (index + 1).to_string().into_any_element(),
        };
        row = row
            .child(
                h_flex()
                    .size(px(20.))
                    .justify_center()
                    .rounded_full()
                    .bg(background)
                    .when(step == Step::Next, |this| {
                        this.border_1().border_color(p.border_default)
                    })
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .child(mark),
            )
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(match step {
                        Step::Done => p.success_text,
                        Step::Next => p.text_tertiary,
                        _ => p.text_primary,
                    })
                    .child(label),
            );
    }
    row
}

impl Render for Merge {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let conflicts = self
            .loaded
            .as_ref()
            .is_some_and(|loaded| !loaded.preview.conflicts.is_empty());
        let body = match &self.loaded {
            None => loading(t("common.loading"), cx).flex_1().into_any_element(),
            Some(loaded) if loaded.comparison.total_commits == 0 => {
                empty_state("git-merge", t("mergeWorkspace.noDiffPreview"), cx)
                    .flex_1()
                    .into_any_element()
            }
            Some(loaded) => h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .p(px(16.))
                .gap(px(16.))
                .child(self.summary(loaded, cx))
                .child(self.incoming(loaded, cx))
                .into_any_element(),
        };
        let size = window.viewport_size();
        v_flex()
            .track_focus(&self.focus)
            .occlude()
            .on_action(cx.listener(|this, _: &RestoreInspector, _, cx| this.close(cx)))
            .w((size.width - px(48.)).min(px(1120.)))
            .h((size.height - px(48.)).min(px(760.)))
            .rounded(px(20.))
            .bg(p.surface_primary)
            .shadow_xl()
            .child(self.header(cx))
            .child(stepper(
                vec![
                    (t("mergeWorkspace.stepPreview"), Step::Active),
                    (
                        t("mergeWorkspace.stepConflicts"),
                        if conflicts { Step::Warning } else { Step::Next },
                    ),
                    (t("mergeWorkspace.stepPush"), Step::Next),
                ],
                cx,
            ))
            .child(body)
            .child(self.footer(cx))
    }
}
