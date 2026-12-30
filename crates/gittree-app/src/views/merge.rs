//! The merge window: what a merge would bring, and the ways to do it.

use gittree_core::git::status::Status;
use gittree_core::git::{BranchComparison, MergePreview, MergeStrategy};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, DragMoveEvent, Entity, FocusHandle, Focusable, FontWeight,
    SharedString, WeakEntity, Window, div, point, px,
};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};
use std::collections::BTreeSet;

use super::compare::appearing;
use super::diff_view::DiffView;
use super::shell::RestoreInspector;
use crate::assets::icon;
use crate::diff::{DiffFile, parse_patch};
use crate::format::{day, short_hash};
use crate::i18n::t;
use crate::preferences::WorkspaceMode;
use crate::session::{Screen, Session};
use crate::theme::{ActivePalette, FONT_BUTTON, Height, RADIUS, RADIUS_COVER, RADIUS_PANEL};
use crate::tr;
use crate::ui::{
    Disableable, GRIP_CENTER, Grip, Tone, badge, code, enter, eyebrow, grip, loading, pill,
    primary, small_pill, toast, toast_error,
};
use crate::work::Work;

/// Commits listed in the window, and those read to count them.
const SHOWN_COMMITS: usize = 40;

struct Loaded {
    comparison: BranchComparison,
    /// How many lines are shown of a diff that is too long.
    cut: Option<usize>,
    files: Vec<DiffFile>,
    preview: MergePreview,
    status: Status,
}

#[derive(Clone, Copy, PartialEq)]
enum Running {
    /// `push` when a push follows.
    Merge {
        push: bool,
    },
    Push,
}

pub struct Merge {
    session: Entity<Session>,
    source: String,
    target: String,
    strategy: MergeStrategy,
    loaded: Option<Loaded>,
    refreshing: bool,
    running: Option<Running>,
    stashing: bool,
    /// The size somebody gave to the window by dragging its corner.
    size: Option<(f32, f32)>,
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
            stashing: false,
            size: None,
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

    fn is_busy(&self) -> bool {
        self.is_running() || self.stashing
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
            let comparison = repository.compare_branches(&target, &source, SHOWN_COMMITS)?;
            let diff = &comparison.diff;
            Ok(Loaded {
                cut: diff.truncated.then(|| diff.text.lines().count()),
                files: parse_patch(diff.text.clone()),
                comparison,
                preview: repository.preview_merge(&source)?,
                status: repository.status()?,
            })
        };
        cx.work(window, job, move |this, loaded, window, cx| {
            this.refreshing = false;
            match loaded {
                Ok(mut loaded) => {
                    let files = std::mem::take(&mut loaded.files);
                    this.diff.update(cx, |diff, cx| {
                        match loaded.comparison.diff.text.is_empty() {
                            true => {
                                diff.show_message(
                                    "git-diff",
                                    t("mergeWorkspace.noDiffPreview"),
                                    cx,
                                );
                            }
                            false => diff.show_files(files, cx),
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
        if self.is_busy() || !self.blocking_files().is_empty() {
            return;
        }
        let session = self.session.read(cx);
        let Some(repository) = session.repository.clone() else {
            return;
        };
        let (source, strategy) = (self.source.clone(), self.strategy);
        let destination = (push_remote(session, &self.target), self.target.clone());
        self.running = Some(Running::Merge { push });
        toast(Tone::Info, t("mergeWorkspace.mergeStarted"), window, cx);
        cx.notify();
        let merging = repository.clone();
        let job = move || {
            let merged = merging.merge(&source, strategy);
            let stopped = merged.is_err() && matches!(merging.operation_state(), Ok(Some(_)));
            (merged, stopped)
        };
        let this = cx.weak_entity();
        let then = move |session: &mut Session,
                         (merged, stopped): (gittree_core::Result<()>, bool),
                         window: &mut Window,
                         cx: &mut Context<Session>| {
            match merged {
                Err(error) => {
                    toast_error(&error, window, cx);
                    set_running(&this, None, cx);
                    if session.path() == Some(repository.path()) {
                        // The resolver finishes what this merge started.
                        session.push_after_merge = push && stopped;
                        session.refresh(None, window, cx);
                    }
                }
                Ok(()) if push => {
                    set_running(&this, Some(Running::Push), cx);
                    session.push_merged(repository, destination, window, cx, move |session, cx| {
                        finish(&this, session, cx);
                    });
                }
                Ok(()) => {
                    let done = t("mergeWorkspace.mergeCompleted");
                    toast(Tone::Success, done, window, cx);
                    finish(&this, session, cx);
                    session.refresh(None, window, cx);
                }
            }
        };
        // The session outlives this window, and a push may have to follow.
        self.session.update(cx, |_, cx| cx.work(window, job, then));
    }

    fn stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        if self.is_busy() {
            return;
        }
        self.stashing = true;
        cx.notify();
        let message = format!(
            "GitTree: before merging {} into {}",
            self.source, self.target
        );
        cx.work(
            window,
            move || repository.stash(Some(&message)),
            |this, stashed, window, cx| {
                this.stashing = false;
                match stashed {
                    Ok(_) => {
                        let done = t("mergeWorkspace.changesStashed");
                        toast(Tone::Success, done, window, cx);
                        this.session
                            .update(cx, |session, cx| session.refresh(None, window, cx));
                        // From the start, as if the window had just been opened.
                        this.strategy = MergeStrategy::NoFastForward;
                        this.loaded = None;
                        this.load(false, window, cx);
                    }
                    Err(error) => toast_error(&error, window, cx),
                }
                cx.notify();
            },
        );
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let chip = |name: &str, soft| {
            code(name.to_owned(), cx)
                .px(px(8.))
                .py(px(4.))
                .rounded_full()
                .max_w(px(220.))
                .truncate()
                .line_height(px(17.4))
                .font_weight(FontWeight::MEDIUM)
                .map(|this| match soft {
                    true => this.bg(p.primary_soft).text_color(p.primary),
                    false => this.bg(p.surface_hover),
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
            .gap(px(8.))
            .border_b_1()
            .border_color(p.border_subtle)
            .child(eyebrow(t("mergeWorkspace.mergeAction").to_uppercase(), cx).mr(px(4.)))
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
                    .icon(icon("arrows-clockwise"))
                    .loading(self.refreshing)
                    .disabled(self.refreshing || self.is_busy() || self.loaded.is_none())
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
                        // The letters of 1.x were further apart: it is the
                        // room they took, for the same words on each line.
                        .max_w(gpui::relative(0.94))
                        .font_family(FONT_BUTTON)
                        .text_size(px(10.))
                        .line_height(px(14.5))
                        .text_color(p.text_tertiary)
                        .child(t(label).to_uppercase()),
                )
                .child(
                    div()
                        .text_size(px(20.))
                        .line_height(px(29.))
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
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .text_size(px(11.))
                    .child(
                        code(short_hash(&commit.hash).to_owned(), cx)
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
                            .max_w(px(90.))
                            .truncate()
                            .text_color(p.text_secondary)
                            .child(commit.author_name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.5))
                            .text_color(p.text_tertiary)
                            .child(day(commit.date)),
                    )
            });
        let commits: Vec<_> = commits.collect();
        let title = format!("{} ({total})", t("mergeWorkspace.commits"));
        v_flex()
            .id("merge-side")
            .flex_none()
            .w(px(340.))
            .min_h_0()
            .overflow_y_scroll()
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
                                let key = "mergeWorkspace.conflictPredictionMore";
                                this.child(overflow_note(tr!(key, count = more), cx))
                            })
                            .overflow_y_scrollbar(),
                    ),
            )
            .child(
                section(t("mergeWorkspace.riskAssessment"), None, cx)
                    .flex_none()
                    .child(v_flex().p(px(8.)).children(self.risks(loaded, cx))),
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
                .gap(px(8.))
                .child(
                    small_pill("merge-view", t("mergeWorkspace.viewChanges"))
                        .disabled(self.is_busy())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.session.update(cx, |session, cx| {
                                session.set_mode(WorkspaceMode::Changes, window, cx);
                            });
                        })),
                )
                .child(
                    small_pill("merge-stash", t("mergeWorkspace.stashAndContinue"))
                        .icon(icon("archive"))
                        .loading(self.stashing)
                        .disabled(self.is_running())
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
                    p.primary
                };
                h_flex()
                    .items_start()
                    .p(px(8.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .when(index > 0, |this| {
                        this.border_t_1().border_color(p.border_subtle)
                    })
                    .child(icon(name).size(px(14.)).mt(px(1.)).text_color(color))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(17.4))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .mt(px(1.))
                                    .text_size(px(10.5))
                                    .line_height(px(15.2))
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
                .line_height(px(16.))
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
                        .relative()
                        .p(px(12.))
                        .pl(px(15.))
                        .rounded(RADIUS_PANEL)
                        .border_1()
                        .border_l_0()
                        .border_color(p.border_subtle)
                        .child(
                            div()
                                .absolute()
                                .inset(px(-1.))
                                .left_0()
                                .rounded(RADIUS_PANEL)
                                .border_l_3()
                                .border_color(p.warning),
                        )
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .line_height(px(19.))
                                .text_color(p.warning_text)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(icon("warning").size(px(14.)).text_color(p.warning))
                                .child(t("mergeWorkspace.conflictPredictionTitle")),
                        )
                        .child(note("mergeWorkspace.conflictPredictionDetail").mt(px(4.)))
                        .child(
                            code(names, cx)
                                .mt(px(8.))
                                .px(px(12.))
                                .py(px(8.))
                                .rounded(RADIUS)
                                .text_size(px(11.))
                                .line_height(px(17.6))
                                .bg(p.surface_secondary),
                        )
                        .child(note("mergeWorkspace.conflictWillOpenResolver").mt(px(8.))),
                )
            })
            .child(
                section(t("mergeWorkspace.incomingChanges"), Some(count), cx)
                    .flex_1()
                    .min_h_0()
                    .child(div().flex_1().min_h_0().child(self.diff.clone()))
                    .when_some(loaded.cut, |this, shown| {
                        let text = tr!("mergeWorkspace.diffPreviewTruncated", shown = shown);
                        this.child(overflow_note(text, cx))
                    }),
            )
    }

    fn footer(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let busy = self.is_busy();
        let blocked = self.loaded.is_none() || !self.blocking_files().is_empty();
        let strategies = [
            (MergeStrategy::FastForward, "ff", "ffDesc"),
            (MergeStrategy::NoFastForward, "noff", "noffDesc"),
            (MergeStrategy::Squash, "squash", "squashDesc"),
        ]
        .map(|(strategy, label, hint)| {
            let active = self.strategy == strategy;
            small_pill(label, t(&format!("mergeWorkspace.{label}")))
                .tooltip(t(&format!("mergeWorkspace.{hint}")))
                .aria_selected(active)
                .raised(active)
                .when(active, |this| this.text_color(p.text_primary))
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.strategy = strategy;
                    cx.notify();
                }))
        });
        let strategies = h_flex()
            .id("merge-strategy")
            .flex_none()
            .p(px(3.))
            .gap(px(4.))
            .rounded_full()
            .bg(p.surface_secondary)
            .children(strategies);
        let summary = tr!(
            "mergeWorkspace.mergeSummary",
            source = self.source,
            target = self.target
        );
        // The pressed button tells how far it is.
        let label = |pressed: bool, idle: &str| {
            t(match self.running {
                Some(Running::Merge { .. }) if pressed => "mergeWorkspace.mergeStarted",
                Some(Running::Push) if pressed => "mergeWorkspace.pushing",
                _ => idle,
            })
        };
        let merging = self.running == Some(Running::Merge { push: false });
        let pushing = self.is_running() && !merging;
        h_flex()
            .flex_none()
            .h(px(60.))
            .px(px(16.))
            .gap(px(12.))
            .border_t_1()
            .border_color(p.border_subtle)
            .child(strategies)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .when(window.viewport_size().width > px(1100.), |this| {
                        this.child(summary)
                    }),
            )
            .child(
                primary("merge-run", label(merging, "mergeWorkspace.mergeAction"))
                    .icon(icon("git-merge"))
                    .loading(merging)
                    .disabled(blocked || busy)
                    .when(blocked, |this| {
                        this.tooltip(t("mergeWorkspace.mergeBlocked"))
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.run(false, window, cx))),
            )
            .child(
                pill("merge-push", label(pushing, "mergeWorkspace.mergeAndPush"))
                    .icon(icon("upload-simple"))
                    .loading(pushing)
                    .disabled(blocked || busy)
                    .when(blocked, |this| {
                        this.tooltip(t("mergeWorkspace.mergeBlocked"))
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.run(true, window, cx))),
            )
    }
}

/// `false` when the window is gone.
fn set_running(merge: &WeakEntity<Merge>, running: Option<Running>, cx: &mut App) -> bool {
    let set = merge.update(cx, |this, cx| {
        this.running = running;
        cx.notify();
    });
    set.is_ok()
}

/// Closes the window of a merge that is done.
fn finish(merge: &WeakEntity<Merge>, session: &mut Session, cx: &mut Context<Session>) {
    let open = set_running(merge, None, cx);
    if open && matches!(session.screen, Screen::Merge { .. }) {
        session.show_screen(Screen::Workspace, cx);
    }
}

/// The size of the window: what somebody gave it, within what there is.
fn card_size(wanted: Option<(f32, f32)>, room: (f32, f32)) -> (f32, f32) {
    let fit = |wanted: f32, low: f32, room: f32| {
        let high = room - 48.;
        wanted.clamp(low.min(high), high)
    };
    let (width, height) = wanted.unwrap_or((1120., 760.));
    (fit(width, 640., room.0), fit(height, 420., room.1))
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
        .rounded(RADIUS_PANEL)
        .border_1()
        .border_color(p.border_subtle)
        .overflow_hidden()
        .child(
            h_flex()
                .flex_none()
                .h(px(36.))
                .px(px(12.))
                .gap(px(8.))
                .rounded_t(RADIUS_PANEL - px(1.))
                .border_b_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .font_family(FONT_BUTTON)
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child(div().flex_1().child(title))
                .children(count.map(|count| {
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_tertiary)
                        .child(count.to_string())
                })),
        )
}

/// Says that a list goes on.
fn overflow_note(text: SharedString, cx: &App) -> Div {
    div()
        .p(px(12.))
        .text_center()
        .text_size(px(11.))
        .text_color(cx.palette().text_tertiary)
        .child(text)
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
        .border_b_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .text_size(px(11.));
    let mut done = false;
    for (index, (label, step)) in steps.into_iter().enumerate() {
        if index > 0 {
            let color = match done {
                true => p.success,
                false => p.border_default,
            };
            row = row.child(div().w(px(28.)).h(px(1.)).bg(color));
        }
        done = step == Step::Done;
        let (background, color) = match step {
            Step::Done => (p.success_soft, p.success_text),
            Step::Active | Step::Warning => (p.primary, p.text_inverse),
            Step::Next => (p.surface_primary, p.text_tertiary),
        };
        let mark = match step {
            Step::Done => icon("check").size(px(10.)).into_any_element(),
            Step::Warning => icon("warning").size(px(10.)).into_any_element(),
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
            None => {
                let wait = loading(t("common.loading"), cx).flex_1();
                appearing("merge-loading", wait).into_any_element()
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
        let room = window.viewport_size();
        let room = (room.width.as_f32(), room.height.as_f32());
        let (width, height) = card_size(self.size, room);
        let card = v_flex()
            .relative()
            .track_focus(&self.focus)
            .occlude()
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Grip>, _, cx| {
                    if event.drag(cx).0 == "stretch-merge" {
                        // It stays in the middle, so it grows on both sides.
                        let half = event.event.position - event.bounds.center();
                        let side = |half: gpui::Pixels| 2. * (half.as_f32() + GRIP_CENTER);
                        this.size = Some(card_size(Some((side(half.x), side(half.y))), room));
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &RestoreInspector, _, cx| this.close(cx)))
            .w(px(width))
            .h(px(height))
            .rounded(RADIUS_COVER)
            .border_1()
            .border_color(p.border_default)
            .bg(p.surface_primary)
            .shadow(p.shadow(Height::High))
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
            .child(self.footer(window, cx))
            // On the border, like the corner of a field.
            .child(
                grip("stretch-merge", true, cx)
                    .right(px(-1.))
                    .bottom(px(-1.)),
            );
        enter("merge-window", point(px(0.), px(12.)), card)
    }
}

#[cfg(test)]
mod tests {
    use super::card_size;

    #[test]
    fn the_window_of_a_merge_fits() {
        assert_eq!(card_size(None, (1440., 900.)), (1120., 760.));
        assert_eq!(card_size(None, (1000., 700.)), (952., 652.));
        assert_eq!(card_size(Some((10., 10.)), (1440., 900.)), (640., 420.));
        assert_eq!(
            card_size(Some((5000., 5000.)), (1440., 900.)),
            (1392., 852.)
        );
        assert_eq!(card_size(None, (500., 300.)), (452., 252.));
    }
}
