//! Details of a commit or of a changed file.

use gittree_core::git::{CommitDetail, Side, WorkingFileDiff};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, FontWeight, KeyDownEvent,
    SharedString, UniformListScrollHandle, Window, div, point, px, relative, uniform_list,
};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};

use std::time::Duration;

use super::diff_view::{DiffEvent, DiffView, Entrance, come_in, line_counts, state_icon};
use super::history::History;
use super::menus;
use super::pull_request::PullRequestView;
use super::shell::Shell;
use super::sidebar::ref_badge;
use crate::assets::icon;
use crate::diff::{DiffFile, parse_patch};
use crate::format::{error_text, file_name, long_date_time, short_hash};
use crate::i18n::t;
use crate::preferences::{InspectorState, Preferences};
use crate::session::{Session, SessionEvent, Target};
use crate::theme::{ActivePalette, FONT_TITLE, RADIUS_PANEL, mono};
use crate::tr;
use crate::ui::motion::{self, Curve, follow};
use crate::ui::{
    Align, Button, Disableable, Segment, Tone, badge, empty_state, enter, eyebrow, hint,
    icon_button, icon_pill, list_row, small_pill, small_segmented, spinner, toast,
};
use crate::work::Work;

/// What there is to see of a changed file.
enum WorkingFile {
    Text(DiffFile),
    Binary,
    NoText,
    MatchesIndex,
}

pub struct Inspector {
    session: Entity<Session>,
    history: Entity<History>,
    diff: Entity<DiffView>,
    target: Target,
    commit: Option<CommitDetail>,
    /// How many lines are shown of a diff that is too long.
    cut: Option<usize>,
    pull_request: Option<Entity<PullRequestView>>,
    expanded_body: bool,
    /// The file that was chosen in the list.
    file: Option<String>,
    strip: UniformListScrollHandle,
    strip_focus: FocusHandle,
    /// The commit the strip has already moved to.
    revealed: Option<String>,
    /// Drops answers of earlier requests.
    request: u64,
    /// Counts the commits that were shown: each of them comes in.
    shown: u64,
    files_entrance: Entrance,
    /// It has a window of its own.
    detached: bool,
    pub maximized: bool,
}

impl Inspector {
    pub fn new(history: Entity<History>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.subscribe_in(
            &session,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                SessionEvent::Inspect(target) => this.show(target.clone(), window, cx),
                SessionEvent::Opened | SessionEvent::Switched => {
                    this.show(Target::Nothing, window, cx);
                }
                _ => {}
            },
        )
        .detach();
        cx.observe(&history, |this: &mut Self, history, cx| {
            let history = history.read(cx);
            // Only for another commit: the user may have scrolled since.
            if history.current() != this.revealed.as_deref() {
                this.revealed = history.current().map(ToOwned::to_owned);
                if let Some(place) = history.current_row() {
                    this.strip
                        .scroll_to_item(place, gpui::ScrollStrategy::Nearest);
                }
            }
            cx.notify();
        })
        .detach();
        cx.observe_global::<Preferences>(|this: &mut Self, cx| {
            if !this.detached {
                this.sync_maximized(cx);
            }
        })
        .detach();
        let diff = cx.new(DiffView::new);
        cx.subscribe_in(
            &diff,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                DiffEvent::Hunk(id) => this.move_hunk(id.clone(), window, cx),
                DiffEvent::Explain(path) => {
                    if let Target::Commit(hash) = &this.target {
                        menus::explain_file(path.clone(), hash.clone(), window, cx);
                    }
                }
                DiffEvent::Comment { .. } => {}
            },
        )
        .detach();
        let mut this = Self {
            session,
            history,
            diff,
            target: Target::Nothing,
            commit: None,
            cut: None,
            pull_request: None,
            expanded_body: false,
            file: None,
            strip: UniformListScrollHandle::new(),
            strip_focus: cx.focus_handle(),
            revealed: None,
            request: 0,
            shown: 0,
            files_entrance: Entrance::new(motion::FAST, Duration::from_millis(22), 8),
            detached: false,
            maximized: false,
        };
        this.sync_maximized(cx);
        this
    }

    fn sync_maximized(&mut self, cx: &mut Context<Self>) {
        let maximized = Preferences::get(cx).inspector() == InspectorState::Maximized;
        if self.maximized != maximized {
            self.maximized = maximized;
            self.diff.update(cx, |diff, cx| {
                diff.set_wide(maximized, cx);
                diff.arrive(cx);
            });
            cx.notify();
        }
    }

    pub fn detached(mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) -> Self {
        self.detached = true;
        self.maximized = true;
        self.show(target, window, cx);
        self
    }

    pub fn show(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        // Reading the same commit again would lose the scroll position.
        if matches!(target, Target::Commit(_)) && target == self.target && self.commit.is_some() {
            return;
        }
        let same = target == self.target;
        self.target = target.clone();
        self.request += 1;
        self.pull_request = None;
        if !same {
            self.commit = None;
            self.cut = None;
            self.expanded_body = false;
            self.file = None;
        }
        let Some(repository) = self.session.read(cx).repository.clone() else {
            self.target = Target::Nothing;
            self.diff.update(cx, |diff, cx| {
                diff.show_message("cursor-click", t("details.placeholder"), cx);
            });
            return cx.notify();
        };
        let request = self.request;
        let agents = crate::services::Services::get(cx)
            .agents
            .settings()
            .agents_enabled;
        self.diff.update(cx, |diff, cx| {
            diff.explain = agents && matches!(target, Target::Commit(_));
            diff.headers = !matches!(target, Target::WorkingFile { .. });
            diff.hunk_action = match &target {
                Target::WorkingFile { staged: true, .. } => Some(t("changes.unstageHunk")),
                Target::WorkingFile { staged: false, .. } => Some(t("changes.stageHunk")),
                _ => None,
            };
            match target {
                Target::Nothing => diff.show_message("cursor-click", t("details.placeholder"), cx),
                Target::PullRequest(..) => {}
                _ if !same => diff.show_loading(cx),
                _ => {}
            }
        });
        cx.notify();
        match target {
            Target::Nothing => {}
            Target::PullRequest(hosted, pull) => {
                let view = cx.new(|cx| PullRequestView::new(*hosted, *pull, window, cx));
                // Its title is the title of the panel.
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                self.pull_request = Some(view);
            }
            Target::Commit(hash) => cx.work(
                window,
                move || {
                    let detail = repository.commit_detail(&hash)?;
                    let files = parse_patch(detail.diff.text.clone());
                    let cut = detail.diff.truncated;
                    let cut = cut.then(|| detail.diff.text.lines().count());
                    Ok::<_, gittree_core::Error>((detail, files, cut))
                },
                move |this, read, _, cx| {
                    if this.request != request {
                        return;
                    }
                    match read {
                        Ok((detail, files, cut)) => {
                            this.diff.update(cx, |diff, cx| {
                                diff.show_files(files, cx);
                                diff.arrive(cx);
                            });
                            (this.commit, this.cut) = (Some(detail), cut);
                        }
                        Err(error) => {
                            this.diff.update(cx, |diff, cx| {
                                diff.show_message("warning", error_text(&error).into(), cx);
                            });
                            (this.commit, this.cut) = (None, None);
                        }
                    }
                    this.shown += 1;
                    this.files_entrance.start(cx);
                    cx.notify();
                },
            ),
            Target::WorkingFile { path, staged } => {
                let side = if staged { Side::Staged } else { Side::Unstaged };
                cx.work(
                    window,
                    move || {
                        let diff = repository.working_diff(&path, side)?;
                        Ok::<_, gittree_core::Error>(match diff {
                            WorkingFileDiff::Patch(patch) if patch.binary => WorkingFile::Binary,
                            WorkingFileDiff::Patch(patch) if patch.hunks.is_empty() => {
                                WorkingFile::NoText
                            }
                            WorkingFileDiff::Patch(patch) => {
                                WorkingFile::Text(DiffFile::of_patch(&patch))
                            }
                            WorkingFileDiff::MatchesIndex => WorkingFile::MatchesIndex,
                        })
                    },
                    move |this, read, _, cx| {
                        if this.request != request {
                            return;
                        }
                        this.diff.update(cx, |diff, cx| match read {
                            Ok(WorkingFile::Binary) => {
                                diff.show_message("file-lock", t("changes.binaryWholeFile"), cx);
                            }
                            Ok(WorkingFile::NoText) => {
                                diff.show_message("file-dashed", t("changes.noTextDiff"), cx);
                            }
                            Ok(WorkingFile::Text(file)) => diff.show_files(vec![file], cx),
                            Ok(WorkingFile::MatchesIndex) => {
                                diff.show_message("check-circle", t("changes.noUnstagedDiff"), cx);
                            }
                            Err(error) => {
                                diff.show_message("warning", error_text(&error).into(), cx);
                            }
                        });
                    },
                );
            }
        }
    }

    fn move_hunk(&mut self, hunk: String, window: &mut Window, cx: &mut Context<Self>) {
        let Target::WorkingFile { path, staged } = self.target.clone() else {
            return;
        };
        self.session.update(cx, |session, cx| {
            let Some(snapshot) = session.worktree.as_ref().map(|tree| tree.snapshot.clone()) else {
                return;
            };
            let file = path.clone();
            let job = move |repository: &gittree_core::git::Repository| {
                if staged {
                    repository.unstage_hunks(&snapshot, &file, &[hunk])
                } else {
                    repository.stage_hunks(&snapshot, &file, &[hunk])
                }
            };
            session.git(window, cx, job, move |session, tree, window, cx| {
                // Shows where the hunk went.
                let staged = !staged;
                let there = tree.files.iter().any(|file| {
                    file.path == path
                        && if staged {
                            file.staged()
                        } else {
                            file.unstaged()
                        }
                });
                let target = match there {
                    true => Target::WorkingFile { path, staged },
                    false => Target::Nothing,
                };
                session.set_worktree(tree, window, cx);
                session.inspect(target, cx);
            });
        });
    }

    pub fn title(&self, cx: &App) -> SharedString {
        match (&self.target, &self.commit) {
            (Target::Commit(_), Some(commit)) if !commit.subject.is_empty() => {
                commit.subject.clone().into()
            }
            (Target::Commit(hash), _) => tr!("details.changesIn", hash = short_hash(hash)),
            (Target::WorkingFile { path, .. }, _) => file_name(path).to_owned().into(),
            (Target::PullRequest(_, pull), _) => match &self.pull_request {
                Some(view) => view.read(cx).title(),
                None => pull.title.clone().into(),
            },
            (Target::Nothing, _) => t("details.title"),
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let wide = self.maximized;
        let other = match wide {
            true => InspectorState::Open,
            false => InspectorState::Maximized,
        };
        let detached = self.detached;
        let title = self.title(cx);
        let whole: SharedString = match &self.target {
            Target::WorkingFile { path, .. } => path.clone().into(),
            _ => title.clone(),
        };
        let session = self.session.read(cx);
        let opening = session.repository.is_some() && !session.loaded;
        let buttons = h_flex()
            .flex_none()
            .gap(px(4.))
            .when(!self.detached, |this| {
                let popped = self.target.clone();
                let name = if wide {
                    "arrows-in-simple"
                } else {
                    "arrows-out-simple"
                };
                let label = if wide {
                    "details.restore"
                } else {
                    "details.maximize"
                };
                this.child(
                    icon_button("pop-out", "arrow-square-out", t("details.popout")).on_click(
                        cx.listener(move |this, _, _, cx| {
                            menus::open_inspector_window(this.history.clone(), popped.clone(), cx);
                        }),
                    ),
                )
                .child(
                    icon_button("maximize", name, t(label))
                        .on_click(move |_, _, cx| Shell::set_inspector(other, cx)),
                )
                .child(
                    icon_button("close-inspector", "x", t("details.close"))
                        .on_click(|_, _, cx| Shell::set_inspector(InspectorState::Closed, cx)),
                )
            });
        let title = div()
            .id("inspector-title")
            .tooltip(hint(whole))
            .font_family(FONT_TITLE)
            .text_size(px(if wide { 20. } else { 13. }))
            .line_height(relative(1.45))
            .font_weight(FontWeight::SEMIBOLD)
            .when(wide, |this| this.max_w(px(900.)))
            .line_clamp(if wide { 1 } else { 2 })
            .text_ellipsis()
            .child(title);
        v_flex()
            .id("inspector-header")
            .on_click(move |event, _, cx| {
                if event.click_count() == 2 && !detached {
                    Shell::set_inspector(other, cx);
                }
            })
            .flex_none()
            .child(
                h_flex()
                    .gap(px(12.))
                    .map(|this| match wide {
                        true => this.min_h(px(88.)).px(px(24.)).py(px(20.)),
                        false => this.items_start().min_h(px(76.)).p(px(16.)),
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .child(eyebrow(t("details.eyebrow").to_uppercase(), cx))
                                    .when(opening, |this| {
                                        this.child(spinner(cx)).child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(p.text_tertiary)
                                                .child(t("common.loading")),
                                        )
                                    }),
                            )
                            .child(title)
                            .children(self.commit_meta(cx)),
                    )
                    .child(buttons),
            )
            .children(self.commit_summary(cx))
            .border_b_1()
            .border_color(p.border_subtle)
    }

    /// Hash, author, date and number of files.
    fn commit_meta(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = *cx.palette();
        let commit = self.commit.as_ref()?;
        let files = self.diff.read(cx).files.len();
        // The point stays on the line of what is before it.
        let part = |text: AnyElement, last: bool| {
            h_flex().gap(px(8.)).child(text).when(!last, |this| {
                this.child(div().text_color(p.border_strong).child("·"))
            })
        };
        let hash = div()
            .text_color(p.text_secondary)
            .child(short_hash(&commit.hash).to_owned());
        let author = div()
            .id("author")
            .child(commit.author_name.clone())
            .tooltip(hint(commit.author_email.clone()));
        let date = div().child(long_date_time(commit.date));
        Some(
            h_flex()
                .flex_wrap()
                .gap_x(px(8.))
                .gap_y(px(4.))
                .pt(px(4.))
                .text_size(px(11.))
                .line_height(relative(1.45))
                .text_color(p.text_tertiary)
                .child(part(hash.into_any_element(), false).font_family(mono(cx)))
                .child(part(author.into_any_element(), false))
                .child(part(date.into_any_element(), files == 0))
                .when(files > 0, |this| {
                    this.child(badge(tr!("details.files", count = files), Tone::Info, cx))
                }),
        )
    }

    fn commit_summary(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = *cx.palette();
        let wide = self.maximized;
        let commit = self.commit.as_ref()?;
        let hash = commit.hash.clone();
        let history = self.history.read(cx);
        let refs: Vec<_> = history
            .refs_of(&hash)
            .iter()
            .map(|it| (it.name.clone(), it.kind))
            .collect();
        let (newer, older) = history.neighbors(&hash);
        let body = reflow(&commit.body);
        let lines = if wide { 4 } else { 2 };
        let long = body.lines().count() > lines || body.chars().count() > lines * 70;
        let badges = refs.iter().enumerate().map(|(index, (name, kind))| {
            ref_badge(name, *kind, cx)
                .id(("ref", index))
                .tooltip(hint(name.clone()))
        });
        let badges: Vec<_> = badges.collect();
        let parents = commit.parents.iter().enumerate().map(|(index, parent)| {
            let target = parent.clone();
            let short = short_hash(parent).to_owned();
            Button::new(("parent", index))
                .secondary()
                .flat()
                .h(px(20.))
                .px(px(8.))
                .text_color(p.text_link)
                .font_family(mono(cx))
                .text_size(px(11.))
                .accessibility_label(short.clone())
                .child(short)
                .tooltip(tr!("details.openParent", hash = short_hash(parent)))
                .on_click(move |_, window, cx| menus::show_commit(target.clone(), window, cx))
        });
        let parents: Vec<_> = parents.collect();
        let label = if parents.len() == 1 {
            "details.parent"
        } else {
            "details.parents"
        };
        let (copied, branch, menu) = (hash.clone(), hash.clone(), hash);
        // Only the icons fit in the narrow panel.
        let action = |id: &'static str, name: &'static str, key: &str| {
            if wide {
                return small_pill(id, t(key)).icon(icon(name));
            }
            icon_pill(id, name, t(key))
        };
        let step = |id: &'static str, name: &'static str, key: &str| icon_button(id, name, t(key));
        let after_badges = !badges.is_empty();
        Some(
            v_flex()
                .mt(px(-8.))
                .map(|this| match wide {
                    true => this.px(px(24.)).pb(px(16.)),
                    false => this.px(px(16.)).pb(px(12.)),
                })
                .gap(px(8.))
                .when(!badges.is_empty() || !parents.is_empty(), |this| {
                    this.child(h_flex().flex_wrap().gap(px(4.)).children(badges).when(
                        !parents.is_empty(),
                        |this| {
                            this.child(
                                div()
                                    .when(after_badges, |this| this.ml(px(8.)))
                                    .text_size(px(11.))
                                    .text_color(p.text_tertiary)
                                    .child(t(label)),
                            )
                            .children(parents)
                        },
                    ))
                })
                .when(!body.is_empty(), |this| {
                    let text = div()
                        .text_size(px(12.))
                        .line_height(relative(1.5))
                        .text_color(p.text_secondary)
                        .child(body.clone());
                    this.child(match long && !self.expanded_body {
                        true => text.line_clamp(lines).text_ellipsis().into_any_element(),
                        false => div()
                            .id("commit-body")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(text)
                            .into_any_element(),
                    })
                    .when(long, |this| {
                        let label = if self.expanded_body {
                            "details.showLess"
                        } else {
                            "details.showMore"
                        };
                        this.child(
                            div().flex().child(
                                div()
                                    .id("more-body")
                                    .tab_index(0)
                                    .cursor_pointer()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_link)
                                    .hover(|style| style.underline())
                                    .focus_visible(|style| style.underline())
                                    .child(t(label))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.expanded_body = !this.expanded_body;
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                })
                .child(
                    h_flex()
                        .gap(px(4.))
                        .child(action("copy-hash", "copy", "details.copyHash").on_click(
                            move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                                toast(Tone::Success, t("details.hashCopied"), window, cx);
                            },
                        ))
                        .child(
                            action("branch-here", "git-branch", "details.createBranch").on_click(
                                move |_, window, cx| {
                                    menus::branch_at_commit(branch.clone(), window, cx);
                                },
                            ),
                        )
                        .child(
                            icon_pill("commit-more", "dots-three", t("details.moreActions"))
                                .when(wide, |this| this.w(px(42.)))
                                .opens(Align::Left, move |popup, window, cx| {
                                    menus::commit_menu(popup, vec![menu.clone()], None, window, cx)
                                }),
                        )
                        .child(div().flex_1())
                        .child(
                            step("newer", "arrow-up", "details.newerCommit")
                                .disabled(!newer)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.step(false, window, cx)),
                                ),
                        )
                        .child(
                            step("older", "arrow-down", "details.olderCommit")
                                .disabled(!older)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.step(true, window, cx)),
                                ),
                        ),
                ),
        )
    }

    /// Layout of the diff and marks on the changed words.
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let preferences = Preferences::get(cx);
        let (split, words) = (self.diff.read(cx).is_split(), preferences.word_diff);
        let diff = self.diff.clone();
        let modes = small_segmented(
            "diff-mode",
            [
                Segment::new(false, t("details.unified")),
                Segment::new(true, t("details.split")),
            ],
            split,
            move |split, _, cx| {
                Preferences::update(cx, |preferences| preferences.split_diff = split);
                diff.update(cx, |diff, cx| {
                    diff.use_preference(cx);
                    diff.arrive(cx);
                });
            },
            cx,
        );
        h_flex()
            .flex_none()
            .px(px(if self.maximized { 24. } else { 12. }))
            .py(px(8.))
            .gap(px(12.))
            .when(!self.maximized, |this| this.justify_between())
            .border_b_1()
            .border_color(p.border_subtle)
            .bg(p.surface_secondary)
            .child(modes)
            .child(
                small_pill("diff-words", t("details.wordDiffShort"))
                    .icon(icon("text-t"))
                    .tooltip(t("details.wordDiff"))
                    .aria_selected(words)
                    .when(!words, |this| {
                        this.bg(p.surface_secondary).text_color(p.text_tertiary)
                    })
                    .on_click(|_, _, cx| {
                        Preferences::update(cx, |preferences| {
                            preferences.word_diff = !preferences.word_diff;
                        });
                        cx.refresh_windows();
                    }),
            )
    }

    fn step(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.history
            .update(cx, |history, cx| history.step(older, window, cx));
    }

    /// Next to the diff when there is room for it, over the diff otherwise.
    fn file_list(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let (open, wide) = (Preferences::get(cx).inspector_files, self.maximized);
        // At the side the content comes from the edge. The panel is at its width
        // at once, as in 1.x.
        let to = if open { 1. } else { 0. };
        let part = follow("files", to, motion::FAST, Curve::Smooth, window, cx);
        let part = if wide { part } else { 1. };
        let from_edge = move |element: gpui::Div| {
            element.when(part < 1., |this| {
                this.relative().left(px(8. * (1. - part))).opacity(part)
            })
        };
        let key = if open {
            "details.filesClose"
        } else {
            "details.filesOpen"
        };
        let arrow = match (wide, open) {
            (true, true) => "caret-right",
            (true, false) => "caret-left",
            (false, true) => "caret-down",
            (false, false) => "caret-right",
        };
        let toggle = icon_button("toggle-files", arrow, t(key)).on_click(cx.listener(
            move |this, _, _, cx| {
                Preferences::update(cx, |preferences| preferences.inspector_files = !open);
                if !open && !wide {
                    this.files_entrance.start(cx);
                }
                cx.notify();
            },
        ));
        let files = &self.diff.read(cx).files;
        let count = files.len();
        let rows = files.iter().enumerate().map(|(index, file)| {
            let path = file.path.clone();
            let chosen = self.file.as_ref() == Some(&path);
            let folder = path
                .rsplit_once('/')
                .map(|(folder, _)| format!("{folder}/"));
            let row = list_row(("changed-file", index), chosen, cx);
            come_in(row, self.files_entrance.part(index, cx))
                .tab_index(0)
                .flex_none()
                .h(px(39.))
                .px(px(12.))
                .gap(px(8.))
                .rounded_none()
                .border_b_1()
                .border_color(p.border_subtle)
                .when(chosen, |this| this.bg(p.surface_selected))
                .child(state_icon(file.state, 22., cx))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .font_family(mono(cx))
                        .text_size(px(11.))
                        .children(folder.map(|folder| {
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(p.text_tertiary)
                                .child(folder)
                        }))
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .child(file_name(&file.path).to_owned()),
                        ),
                )
                .child(
                    line_counts(file.additions, file.deletions, cx)
                        .gap(px(4.))
                        .text_size(px(10.)),
                )
                .tooltip(hint(path.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.file = Some(path.clone());
                    cx.notify();
                    this.diff
                        .update(cx, |diff, cx| diff.scroll_to_file(&path, cx));
                }))
        });
        let rows: Vec<_> = rows.collect();
        let header = h_flex()
            .flex_none()
            .h(px(if wide { 51. } else { 42. }))
            .when(open || !wide, |this| this.px(px(12.)))
            .when(!open && wide, |this| this.justify_center())
            .gap(px(8.))
            .when(wide, |this| this.border_b_1().border_color(p.border_subtle))
            .when(open || !wide, |this| {
                this.child(from_edge(side_title(
                    t("details.fileListTitle"),
                    tr!("details.files", count = count),
                    cx,
                )))
            })
            .child(toggle);
        v_flex()
            .flex_none()
            .bg(p.surface_primary)
            .border_color(p.border_subtle)
            .when(wide, |this| {
                this.h_full()
                    .overflow_hidden()
                    .w(px(if open { 272. } else { 44. }))
                    .border_l_1()
            })
            .when(!wide, |this| {
                this.max_h(relative(0.28))
                    .min_h(px(43.))
                    .overflow_hidden()
                    .border_l_1()
                    .border_b_1()
            })
            .child(header)
            .when(open || (wide && part > 0.), |this| {
                let list = from_edge(v_flex())
                    .id("changed-files")
                    .min_h_0()
                    .overflow_y_scroll()
                    // The room of a scrollbar.
                    .pr(px(14.))
                    .when(!wide, |this| {
                        this.border_t_1().border_color(p.border_subtle)
                    })
                    .when(rows.is_empty(), |this| {
                        this.child(
                            div()
                                .px(px(12.))
                                .py(px(10.))
                                .text_size(px(11.))
                                .text_color(p.text_tertiary)
                                .child(t("details.fileListEmpty")),
                        )
                    })
                    .children(rows);
                this.child(if wide { list.flex_1() } else { list })
            })
    }

    /// The history next to a maximized diff.
    fn strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let history = self.history.clone();
        let count = history.read(cx).count();
        let rows = uniform_list("strip", count, move |range, window, cx| {
            history.update(cx, |history, cx| {
                history.shown_until(range.end, window, cx);
            });
            let state = history.read(cx);
            range
                .filter_map(|place| state.compact_row(place, &history, cx))
                .collect::<Vec<_>>()
        });
        v_flex()
            .track_focus(&self.strip_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "down" => this.step(true, window, cx),
                    "up" => this.step(false, window, cx),
                    _ => return cx.propagate(),
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| this.strip_focus.focus(window, cx)),
            )
            .flex_none()
            .w(px(260.))
            .h_full()
            .border_r_1()
            .border_color(p.border_subtle)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(49.4))
                    .px(px(12.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(side_title(
                        t("details.graphTitle"),
                        t("details.graphHint"),
                        cx,
                    )),
            )
            .child(div().id("strip-area").flex_1().min_h_0().map(|this| {
                match count {
                    0 => this.child(empty_state("git-commit", t("details.graphEmpty"), cx)),
                    _ => this
                        // On the right the room of the scrollbar.
                        .child(rows.track_scroll(&self.strip).size_full().pr(px(14.)))
                        .vertical_scrollbar(&self.strip),
                }
            }))
    }
}

/// Name of a panel next to the diff, over a line that says more.
fn side_title(title: SharedString, more: SharedString, cx: &App) -> gpui::Div {
    let p = cx.palette();
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .line_height(relative(1.45))
        .child(
            div()
                .truncate()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .truncate()
                .text_size(px(10.))
                .text_color(p.text_tertiary)
                .child(more),
        )
}

/// Joins the lines of a paragraph, which are cut at 72 columns in most
/// messages, but keeps lists and indented lines.
fn reflow(body: &str) -> String {
    let body = body.replace("\r\n", "\n");
    let is_item = |line: &str| {
        let number = line.trim_start_matches(|character: char| character.is_ascii_digit());
        let numbered =
            number.len() < line.len() && (number.starts_with(". ") || number.starts_with(") "));
        numbered || line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ")
    };
    let paragraphs = body
        .trim()
        .split("\n\n")
        .filter(|text| !text.trim().is_empty());
    let join = |paragraph: &str| {
        let mut text = String::new();
        for line in paragraph.trim_matches('\n').lines() {
            if !text.is_empty() {
                let keeps = line.starts_with([' ', '\t']) || is_item(line);
                text.push(if keeps { '\n' } else { ' ' });
            }
            text.push_str(line);
        }
        text
    };
    paragraphs.map(join).collect::<Vec<_>>().join("\n\n")
}

impl Render for Inspector {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.files_entrance.go_on(window, cx);
        let p = *cx.palette();
        let wide = self.maximized;
        let files = self.commit.is_some();
        let diff = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(p.surface_secondary)
            .when(!wide, |this| this.rounded_b(RADIUS_PANEL))
            .child(enter(
                ("inspector", self.shown),
                point(px(0.), px(6.)),
                div().size_full().child(self.diff.clone()),
            ));
        let cut = self.cut.filter(|_| self.commit.is_some());
        let cut = cut.map(|shown| {
            div()
                .flex_none()
                .px(px(14.))
                .py(px(8.))
                .bg(p.warning_soft)
                .text_size(px(12.))
                .text_color(p.warning_text)
                .child(tr!("details.diffTruncated", shown = shown))
        });
        let commit = matches!(self.target, Target::Commit(_));
        let strip = wide && !self.detached;
        if let Some(view) = &self.pull_request {
            let view = h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .when(strip, |this| this.child(self.strip(cx)))
                .child(div().flex_1().min_w_0().h_full().child(view.clone()));
            let frame = v_flex()
                .size_full()
                .rounded(RADIUS_PANEL)
                .bg(p.surface_primary);
            return frame.child(self.header(cx)).child(view);
        }
        v_flex()
            .size_full()
            .rounded(RADIUS_PANEL)
            .bg(p.surface_primary)
            .child(self.header(cx))
            .when(commit, |this| this.child(self.toolbar(cx)))
            .children(cut)
            .map(|this| {
                if !wide {
                    return this
                        .when(files, |this| this.child(self.file_list(window, cx)))
                        .child(diff);
                }
                this.child(
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .items_stretch()
                        .when(strip, |this| this.child(self.strip(cx)))
                        .child(diff.h_full())
                        .when(files, |this| this.child(self.file_list(window, cx))),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_lines_are_joined() {
        let body = "First line\nof a paragraph.\n\n- one\n- two\n  more\n\n\n1. a\n2. b\n";
        assert_eq!(
            reflow(body),
            "First line of a paragraph.\n\n- one\n- two\n  more\n\n1. a\n2. b"
        );
    }
}
