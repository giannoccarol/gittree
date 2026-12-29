//! Dialogs with more than a few fields.

use gittree_core::git::{
    ActionBlocker, BlameRow, BranchKind, CommitAction, CommitActionPreview, OperationKind,
    Repository,
};
use gittree_services::ai::AiText;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, FontWeight, SharedString, UniformListScrollHandle, Window, div, px,
    relative, uniform_list,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{WindowExt, h_flex, v_flex};
use std::collections::BTreeSet;

use crate::assets::icon;
use crate::format::short_hash;
use crate::i18n::t;
use crate::naming::{BranchType, Flow, finish_flow, slug};
use crate::session::Session;
use crate::theme::{ActivePalette, RADIUS, mono};
use crate::tr;
use crate::ui::attempt::{Attempt, Attempts, attempt, waiting};
use crate::ui::{
    Disableable, Segment, Tone, badge, card, checkbox, code, danger, empty_state, eyebrow, field,
    list_row, loading, notice, pill, primary, secondary_text, segmented, selectable, show_view,
    title_block, toast, toast_error, with_height,
};
use crate::work::Work;

/// Buttons at the bottom of a dialog.
fn actions<A: IntoElement>(cancel: SharedString, action: A, cx: &App) -> impl IntoElement + use<A> {
    h_flex()
        .w_full()
        .justify_end()
        .gap(px(8.))
        .child(
            pill("dialog-cancel", cancel)
                .disabled(waiting(cx))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(action)
}

// --- New branch -----------------------------------------------------------

struct NewBranch {
    attempt: Attempt,
    kind: BranchType,
    description: Entity<InputState>,
}

pub fn new_branch(window: &mut Window, cx: &mut App) {
    if Session::global(cx).read(cx).repository.is_none() {
        return;
    }
    let view = cx.new(|cx| {
        let description = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("sidebar.branchDescriptionPlaceholder"))
        });
        cx.subscribe_in(
            &description,
            window,
            |this: &mut NewBranch, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.create(window, cx),
                InputEvent::Change => {
                    this.attempt.error = None;
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        NewBranch {
            attempt: Attempt::default(),
            kind: BranchType::Feature,
            description,
        }
    });
    let input = view.read(cx).description.clone();
    show_view(
        Some(t("sidebar.quickBranchEyebrow")),
        t("sidebar.quickBranchTitle"),
        520.,
        view,
        window,
        cx,
    );
    window.defer(cx, move |window, cx| {
        input.update(cx, |input, cx| input.focus(window, cx));
    });
}

impl Attempts for NewBranch {
    fn attempt(&mut self) -> &mut Attempt {
        &mut self.attempt
    }
}

impl NewBranch {
    fn name(&self, cx: &App) -> String {
        let branches = &Session::global(cx).read(cx).branches;
        let description: String = self
            .description
            .read(cx)
            .value()
            .chars()
            .take(160)
            .collect();
        self.kind.branch_name(&description, branches)
    }

    fn exists(name: &str, cx: &App) -> bool {
        Session::global(cx)
            .read(cx)
            .branches
            .branches
            .iter()
            .filter(|branch| branch.kind == BranchKind::Local)
            .any(|branch| branch.name.to_lowercase() == name.to_lowercase())
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name(cx);
        if name.is_empty() || Self::exists(&name, cx) {
            return;
        }
        let done = tr!("feedback.branchCreated", branch = name);
        attempt(self, done, None, window, cx, move |repository| {
            repository.create_branch(&name, None)
        });
    }
}

impl Render for NewBranch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let name = self.name(cx);
        let exists = Self::exists(&name, cx);
        let this = cx.weak_entity();
        let types = segmented(
            "branch-type",
            28.,
            [
                Segment::new(BranchType::Feature, t("sidebar.featureBranch")).icon("sparkle"),
                Segment::new(BranchType::Bugfix, t("sidebar.bugfixBranch")).icon("bug"),
                Segment::new(BranchType::Custom, t("sidebar.customBranch")).icon("pencil-simple"),
            ],
            self.kind,
            move |kind, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.kind = kind;
                    this.description.update(cx, |input, cx| {
                        let example = match kind {
                            BranchType::Custom => "sidebar.customBranchPlaceholder",
                            _ => "sidebar.branchDescriptionPlaceholder",
                        };
                        input.set_placeholder(t(example), window, cx);
                        input.focus(window, cx);
                    });
                    cx.notify();
                });
            },
            cx,
        );
        let prefix = self.kind.prefix(&Session::global(cx).read(cx).branches);
        let convention = match self.kind {
            BranchType::Custom => t("sidebar.customConvention"),
            _ => tr!("sidebar.detectedConvention", prefix = format!("{prefix}/")),
        };
        let blocked = name.is_empty() || exists;
        let written = !self.description.read(cx).value().trim().is_empty();
        let preview = match (name.is_empty(), self.kind) {
            (false, _) => name.clone(),
            (true, BranchType::Custom) => t("sidebar.customBranchPlaceholder").to_string(),
            (true, _) => format!("{prefix}/"),
        };
        v_flex()
            .gap(px(14.))
            .child(secondary_text(t("sidebar.quickBranchHelp"), cx))
            .child(field(t("sidebar.branchType"), types, cx))
            .child(field(
                t("sidebar.branchDescription"),
                with_height(Input::new(&self.description), 38.),
                cx,
            ))
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        v_flex()
                            .px(px(12.))
                            .py(px(10.))
                            .gap(px(2.))
                            .rounded(RADIUS)
                            .border_1()
                            .border_color(p.border_subtle)
                            .bg(p.surface_secondary)
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.text_secondary)
                                    .child(t("sidebar.branchPreview")),
                            )
                            .child(code(preview, cx)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.text_tertiary)
                            .child(convention),
                    ),
            )
            .when(exists, |this| {
                let text = tr!("sidebar.branchAlreadyExists", branch = name);
                this.child(div().text_color(p.error_text).child(text))
            })
            .when(name.is_empty() && written, |this| {
                let text = t("sidebar.invalidBranchDescription");
                this.child(div().text_color(p.error_text).child(text))
            })
            .children(self.attempt.problem(cx))
            .child(actions(
                t("common.cancel"),
                primary("create-branch", t("sidebar.createBranch"))
                    .icon(icon("git-branch"))
                    .loading(self.attempt.running)
                    .disabled(blocked)
                    .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                cx,
            ))
    }
}

/// A large button to choose one of few options.
pub fn choice_card(
    id: impl Into<gpui::ElementId>,
    name: &'static str,
    label: SharedString,
    note: Option<SharedString>,
    selected: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let p = *cx.palette();
    v_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .items_start()
        .gap(px(4.))
        .p(px(12.))
        .rounded(RADIUS)
        .border_1()
        .cursor_pointer()
        .border_color(if selected {
            p.primary
        } else {
            p.border_default
        })
        .when(selected, |this| this.bg(p.surface_selected))
        .when(!selected, |this| {
            this.hover(move |style| style.bg(p.surface_hover))
        })
        .child(icon(name).size(px(18.)))
        .child(div().font_weight(FontWeight::MEDIUM).child(label))
        .when_some(note, |this, note| {
            this.child(
                div()
                    .max_w_full()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(px(11.))
                    .text_color(p.text_tertiary)
                    .child(note),
            )
        })
}

// --- GitFlow --------------------------------------------------------------

struct GitFlow {
    attempt: Attempt,
    finishing: bool,
    flow: Flow,
    description: Entity<InputState>,
    finished: Option<String>,
}

pub fn open_gitflow(window: &mut Window, cx: &mut App) {
    if Session::global(cx).read(cx).repository.is_none() {
        return toast(Tone::Error, t("gitflow.openRepositoryFirst"), window, cx);
    }
    let view = cx.new(|cx| {
        let description = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("gitflow.descriptionPlaceholder")));
        cx.subscribe_in(
            &description,
            window,
            |this: &mut GitFlow, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.start(window, cx),
                InputEvent::Change => {
                    this.attempt.error = None;
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        GitFlow {
            attempt: Attempt::default(),
            finishing: false,
            flow: Flow::Feature,
            description,
            finished: None,
        }
    });
    let input = view.read(cx).description.clone();
    show_view(
        Some("GitFlow".into()),
        t("gitflow.title"),
        560.,
        view,
        window,
        cx,
    );
    window.defer(cx, move |window, cx| {
        input.update(cx, |input, cx| input.focus(window, cx));
    });
}

impl Attempts for GitFlow {
    fn attempt(&mut self) -> &mut Attempt {
        &mut self.attempt
    }
}

impl GitFlow {
    fn name(&self, cx: &App) -> Option<String> {
        let slug = slug(&self.description.read(cx).value());
        (!slug.is_empty()).then(|| format!("{}/{slug}", self.flow.name()))
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.name(cx) else { return };
        let base = self.flow.base(&Session::global(cx).read(cx).branches);
        let done = tr!("gitflow.started", branch = name);
        attempt(self, done, None, window, cx, move |repository| {
            repository.create_branch(&name, Some(&base))
        });
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.finished.clone() else {
            return;
        };
        let branches = Session::global(cx).read(cx).branches.clone();
        let done = tr!("gitflow.finished", branch = name);
        attempt(self, done, None, window, cx, move |repository| {
            finish_flow(repository, &name, &branches)
        });
    }
}

/// What the chosen half of the workflow does.
fn flow_heading(
    name: &'static str,
    title: SharedString,
    help: SharedString,
    cx: &App,
) -> impl IntoElement {
    let p = *cx.palette();
    h_flex()
        .gap(px(12.))
        .pb(px(14.))
        .border_b_1()
        .border_color(p.border_subtle)
        .child(
            div()
                .flex_none()
                .size(px(40.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(RADIUS)
                .bg(p.primary_soft)
                .text_color(p.primary)
                .child(icon(name).size(px(18.))),
        )
        .child(
            v_flex()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(secondary_text(help, cx).text_size(px(12.))),
        )
}

impl Render for GitFlow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let this = cx.weak_entity();
        let tabs = segmented(
            "gitflow-tabs",
            26.,
            [
                Segment::new(false, t("gitflow.startTab")),
                Segment::new(true, t("gitflow.finishTab")),
            ],
            self.finishing,
            move |finishing, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.finishing = finishing;
                    cx.notify();
                });
            },
            cx,
        );
        let branches = &Session::global(cx).read(cx).branches;
        let body = if self.finishing {
            let names = branches.branches.iter().filter_map(|branch| {
                let local = branch.kind == BranchKind::Local;
                Some((
                    branch.name.clone(),
                    Flow::of(&branch.name).filter(|_| local)?,
                ))
            });
            let rows: Vec<_> = names
                .enumerate()
                .map(|(index, (name, flow))| {
                    let tone = match flow {
                        Flow::Feature => Tone::Info,
                        Flow::Release => Tone::Warning,
                        Flow::Hotfix => Tone::Error,
                    };
                    let selected = self.finished.as_ref() == Some(&name);
                    list_row(("flow", index), selected, cx)
                        .h(px(38.))
                        .px(px(10.))
                        .gap(px(10.))
                        .child(badge(t(&format!("gitflow.type_{}", flow.name())), tone, cx))
                        .child(code(name.clone(), cx).flex_1().min_w_0().truncate())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.finished = Some(name.clone());
                            cx.notify();
                        }))
                })
                .collect();
            let empty = rows.is_empty();
            v_flex()
                .gap(px(14.))
                .child(flow_heading(
                    "git-merge",
                    t("gitflow.finishTab"),
                    t("gitflow.finishHelp"),
                    cx,
                ))
                .child(if empty {
                    empty_state("git-branch", t("gitflow.noBranches"), cx).into_any_element()
                } else {
                    v_flex()
                        .id("flows")
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .gap(px(2.))
                        .children(rows)
                        .into_any_element()
                })
                .children(self.attempt.problem(cx))
                .child(actions(
                    t("common.cancel"),
                    primary("gitflow-finish", t("gitflow.finishButton"))
                        .icon(icon("git-merge"))
                        .loading(self.attempt.running)
                        .disabled(self.finished.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.finish(window, cx))),
                    cx,
                ))
        } else {
            let cards = Flow::ALL.into_iter().enumerate().map(|(index, flow)| {
                let name = match flow {
                    Flow::Feature => "lightbulb",
                    Flow::Release => "package",
                    Flow::Hotfix => "first-aid",
                };
                let label = t(&format!("gitflow.type_{}", flow.name()));
                let base = Some(flow.base(branches).into());
                choice_card(
                    ("flow-type", index),
                    name,
                    label,
                    base,
                    flow == self.flow,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.flow = flow;
                    cx.notify();
                }))
            });
            let cards: Vec<_> = cards.collect();
            let name = self.name(cx);
            v_flex()
                .gap(px(14.))
                .child(flow_heading(
                    "git-branch",
                    t("gitflow.startTab"),
                    t("gitflow.startHelp"),
                    cx,
                ))
                .child(h_flex().gap(px(8.)).children(cards))
                .child(field(
                    t("gitflow.descriptionLabel"),
                    with_height(Input::new(&self.description), 38.),
                    cx,
                ))
                .child(
                    h_flex()
                        .justify_between()
                        .gap(px(12.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(RADIUS)
                        .border_1()
                        .border_dashed()
                        .border_color(p.border_default)
                        .bg(p.surface_secondary)
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(p.text_secondary)
                                .child(t("gitflow.preview")),
                        )
                        .child(
                            code(name.clone().unwrap_or("—".to_owned()), cx)
                                .min_w_0()
                                .truncate(),
                        ),
                )
                .children(self.attempt.problem(cx))
                .child(actions(
                    t("common.cancel"),
                    primary("gitflow-start", t("gitflow.startButton"))
                        .icon(icon("plus"))
                        .loading(self.attempt.running)
                        .disabled(name.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    cx,
                ))
        };
        v_flex()
            .gap(px(14.))
            .child(h_flex().child(tabs))
            .child(body)
    }
}

// --- Tags of a commit -----------------------------------------------------

struct DeleteTags {
    attempt: Attempt,
    hash: String,
    tags: Vec<String>,
    selected: BTreeSet<String>,
}

pub fn delete_tags(hash: String, window: &mut Window, cx: &mut App) {
    let tags = &Session::global(cx).read(cx).tags;
    let tags: Vec<String> = tags
        .iter()
        .filter(|tag| tag.commit == hash)
        .map(|tag| tag.name.clone())
        .collect();
    if tags.is_empty() {
        return toast(Tone::Warning, t("commitMenu.noTagsAtCommit"), window, cx);
    }
    let view = cx.new(|_| DeleteTags {
        attempt: Attempt::default(),
        hash,
        tags,
        selected: BTreeSet::new(),
    });
    show_view(None, t("commitMenu.deleteTagTitle"), 460., view, window, cx);
}

impl Attempts for DeleteTags {
    fn attempt(&mut self) -> &mut Attempt {
        &mut self.attempt
    }
}

impl DeleteTags {
    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tags = self.selected.clone();
        let done = tr!("commitMenu.tagsDeleted", count = tags.len());
        let select = Some(self.hash.clone());
        attempt(self, done, select, window, cx, move |repository| {
            tags.iter().try_for_each(|tag| repository.delete_tag(tag))
        });
    }
}

impl Render for DeleteTags {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.tags.iter().enumerate().map(|(index, tag)| {
            let name = tag.clone();
            checkbox(("tag", index))
                .label(tag.clone())
                .checked(self.selected.contains(tag))
                .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                    if *checked {
                        this.selected.insert(name.clone());
                    } else {
                        this.selected.remove(&name);
                    }
                    cx.notify();
                }))
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .gap(px(14.))
            .child(eyebrow(short_hash(&self.hash).to_owned(), cx))
            .child(
                v_flex()
                    .id("tags")
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .gap(px(10.))
                    .children(rows),
            )
            .children(self.attempt.problem(cx))
            .child(actions(
                t("common.cancel"),
                danger("delete-tags", t("commitMenu.deleteTagAction"))
                    .icon(icon("trash"))
                    .loading(self.attempt.running)
                    .disabled(self.selected.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
                cx,
            ))
    }
}

// --- A file of a commit ---------------------------------------------------

struct CheckoutFile {
    attempt: Attempt,
    hash: String,
    files: Option<Vec<String>>,
    visible: Vec<usize>,
    filter: Entity<InputState>,
    selected: Option<String>,
    scroll: UniformListScrollHandle,
}

pub fn checkout_file(hash: String, window: &mut Window, cx: &mut App) {
    let Some(repository) = Session::global(cx).read(cx).repository.clone() else {
        return;
    };
    let view = cx.new(|cx: &mut Context<CheckoutFile>| {
        let filter = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("commitMenu.checkoutFileFilter")));
        cx.subscribe(&filter, |this: &mut CheckoutFile, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter(cx);
            }
        })
        .detach();
        let revision = hash.clone();
        cx.work(
            window,
            move || repository.file_tree(&revision),
            |this, files, window, cx| match files {
                Ok(files) if files.is_empty() => {
                    window.close_dialog(cx);
                    toast(Tone::Warning, t("commitMenu.noFilesAtCommit"), window, cx);
                }
                Ok(files) => {
                    this.files = Some(files);
                    this.filter(cx);
                }
                Err(error) => {
                    window.close_dialog(cx);
                    toast_error(&error, window, cx);
                }
            },
        );
        CheckoutFile {
            attempt: Attempt::default(),
            hash,
            files: None,
            visible: Vec::new(),
            filter,
            selected: None,
            scroll: UniformListScrollHandle::new(),
        }
    });
    let filter = view.read(cx).filter.clone();
    show_view(
        None,
        t("commitMenu.checkoutFileTitle"),
        560.,
        view,
        window,
        cx,
    );
    window.defer(cx, move |window, cx| {
        filter.update(cx, |input, cx| input.focus(window, cx));
    });
}

impl Attempts for CheckoutFile {
    fn attempt(&mut self) -> &mut Attempt {
        &mut self.attempt
    }
}

impl CheckoutFile {
    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let files = self.files.as_deref().unwrap_or_default();
        let matches = |index: &usize| files[*index].to_lowercase().contains(&query);
        self.visible = (0..files.len()).filter(matches).collect();
        cx.notify();
    }

    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected.clone() else {
            return;
        };
        let hash = self.hash.clone();
        let (done, select) = (t("commitMenu.fileRestored"), Some(hash.clone()));
        attempt(self, done, select, window, cx, move |repository| {
            repository.restore_file(&hash, &path)
        });
    }
}

impl Render for CheckoutFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = if self.files.is_none() {
            loading(t("common.loading"), cx).into_any_element()
        } else if self.visible.is_empty() {
            empty_state("file", t("commitMenu.noFilesMatch"), cx).into_any_element()
        } else {
            uniform_list(
                "files",
                self.visible.len(),
                cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                    let files = this.files.as_deref().unwrap_or_default();
                    range
                        .filter_map(|row| Some((row, files.get(*this.visible.get(row)?)?.clone())))
                        .map(|(row, path)| {
                            let selected = this.selected.as_ref() == Some(&path);
                            list_row(("file", row), selected, cx)
                                .h(px(30.))
                                .px(px(8.))
                                .gap(px(8.))
                                .child(icon("file-code").size(px(14.)))
                                .child(code(path.clone(), cx).flex_1().min_w_0().truncate())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected = Some(path.clone());
                                    cx.notify();
                                }))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        v_flex()
            .gap(px(14.))
            .child(eyebrow(short_hash(&self.hash).to_owned(), cx))
            .child(secondary_text(t("commitMenu.checkoutFileHelp"), cx))
            .child(
                with_height(Input::new(&self.filter), 38.)
                    .prefix(icon("magnifying-glass").size(px(14.)))
                    .cleanable(true),
            )
            .child(
                div()
                    .id("file-area")
                    .h(px(300.))
                    .child(list)
                    .vertical_scrollbar(&self.scroll),
            )
            .children(self.attempt.problem(cx))
            .child(actions(
                t("common.cancel"),
                primary("restore-file", t("commitMenu.checkoutFileAction"))
                    .icon(icon("arrow-counter-clockwise"))
                    .loading(self.attempt.running)
                    .disabled(self.selected.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.restore(window, cx))),
                cx,
            ))
    }
}

// --- Rebase and cherry-pick -----------------------------------------------

struct Preview {
    action: CommitAction,
    hashes: Vec<String>,
    preview: Option<CommitActionPreview>,
}

pub fn preview(action: CommitAction, hashes: Vec<String>, window: &mut Window, cx: &mut App) {
    let Some(repository) = Session::global(cx).read(cx).repository.clone() else {
        return;
    };
    let title = match action {
        CommitAction::Rebase => t("commitMenu.rebaseTitle"),
        CommitAction::CherryPick => t("commitMenu.cherryPickTitle"),
    };
    let view = cx.new(|cx: &mut Context<Preview>| {
        let chosen = hashes.clone();
        let job = move || repository.preview_commit_action(action, &chosen);
        cx.work(window, job, |this, preview, window, cx| {
            match preview {
                Ok(preview) => this.preview = Some(preview),
                Err(error) => {
                    window.close_dialog(cx);
                    toast_error(&error, window, cx);
                }
            }
            cx.notify();
        });
        Preview {
            action,
            hashes,
            preview: None,
        }
    });
    show_view(None, title, 580., view, window, cx);
}

impl Preview {
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (action, hashes) = (self.action, std::mem::take(&mut self.hashes));
        window.close_dialog(cx);
        Session::global(cx).update(cx, |session, cx| {
            let job = move |repository: &Repository| match action {
                CommitAction::Rebase => repository.rebase_onto_commit(&hashes[0]),
                CommitAction::CherryPick => repository.cherry_pick(&hashes),
            };
            session.git(window, cx, job, |session, head, window, cx| {
                toast(Tone::Success, t("commitMenu.completed"), window, cx);
                session.refresh(Some(head), window, cx);
            });
        });
    }
}

fn blocker_text(blocker: &ActionBlocker) -> SharedString {
    match blocker {
        ActionBlocker::PendingOperation(kind) => {
            let name = match kind {
                OperationKind::Merge => "Merge",
                OperationKind::Rebase => "Rebase",
                OperationKind::CherryPick => "Cherry-pick",
            };
            tr!("branchMenu.pendingOperation", operation = name)
        }
        ActionBlocker::DirtyWorkingTree => t("branchMenu.cleanRequired"),
        ActionBlocker::NeedsOneTarget => t("commitMenu.singleRebase"),
        other => other.to_string().into(),
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let Some(preview) = &self.preview else {
            return v_flex().h(px(200.)).child(loading(t("common.loading"), cx));
        };
        let session = Session::global(cx).read(cx);
        let target = match self.action {
            CommitAction::Rebase => short_hash(&self.hashes[0]).to_owned(),
            CommitAction::CherryPick => session.current_branch().to_owned(),
        };
        let fact = |label: &str, value: String| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(eyebrow(t(label), cx))
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(value),
                )
        };
        let clean = preview.local_changes.is_empty();
        let state = t(if clean {
            "commitMenu.clean"
        } else {
            "commitMenu.dirty"
        })
        .to_string();
        let commits = preview.commits.iter().map(|commit| {
            h_flex()
                .gap(px(10.))
                .child(code(short_hash(&commit.hash).to_owned(), cx).text_color(p.text_link))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(commit.subject.clone()),
                )
        });
        let commits: Vec<_> = commits.collect();
        let files: Vec<_> = preview
            .files
            .iter()
            .take(200)
            .map(|path| {
                code(path.clone(), cx)
                    .truncate()
                    .text_color(p.text_secondary)
            })
            .collect();
        let status = match &preview.blocker {
            Some(blocker) => {
                let files = preview
                    .local_changes
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>();
                notice(
                    Tone::Warning,
                    "warning",
                    blocker_text(blocker),
                    files.join(", "),
                    cx,
                )
            }
            None => notice(Tone::Success, "check-circle", t("commitMenu.ready"), "", cx),
        };
        let list = |id: &'static str, rows: Vec<gpui::Div>| {
            v_flex()
                .id(id)
                .max_h(px(150.))
                .overflow_y_scroll()
                .p(px(10.))
                .gap(px(6.))
                .rounded(RADIUS)
                .bg(p.surface_secondary)
                .children(rows)
        };
        let action = self.action;
        v_flex()
            .gap(px(14.))
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(fact("commitMenu.target", target))
                    .child(fact(
                        "commitMenu.commits",
                        preview.commits.len().to_string(),
                    ))
                    .child(fact("commitMenu.files", preview.files.len().to_string()))
                    .child(fact("commitMenu.workingTree", state)),
            )
            .child(status)
            .when(!commits.is_empty(), |this| {
                this.child(field(t("commitMenu.commits"), list("commits", commits), cx))
            })
            .when(!files.is_empty(), |this| {
                this.child(field(t("commitMenu.files"), list("files", files), cx))
            })
            .child(actions(
                t("common.cancel"),
                primary("confirm-preview", t("common.continue"))
                    .icon(icon(if action == CommitAction::Rebase {
                        "git-branch"
                    } else {
                        "copy"
                    }))
                    .disabled(preview.blocker.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                cx,
            ))
    }
}

// --- Explanations ---------------------------------------------------------

struct Explanation {
    caption: SharedString,
    wait: SharedString,
    answer: Option<(AiText, Vec<BlameRow>)>,
}

/// Asks the AI and shows its answer, with the authors of the lines if any.
pub fn explain(
    caption: impl Into<SharedString>,
    wait: SharedString,
    window: &mut Window,
    cx: &mut App,
    job: impl FnOnce(&Repository) -> gittree_core::Result<(AiText, Vec<BlameRow>)> + Send + 'static,
) {
    let Some(repository) = Session::global(cx).read(cx).repository.clone() else {
        return;
    };
    let caption = caption.into();
    let view = cx.new(|cx: &mut Context<Explanation>| {
        cx.work(
            window,
            move || job(&repository),
            |this, answer, window, cx| {
                match answer {
                    Ok(answer) => this.answer = Some(answer),
                    Err(error) => {
                        window.close_dialog(cx);
                        toast_error(&error, window, cx);
                    }
                }
                cx.notify();
            },
        );
        Explanation {
            caption,
            wait,
            answer: None,
        }
    });
    show_view(None, t("commitMenu.aiExplain"), 640., view, window, cx);
}

impl Render for Explanation {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let Some((text, blame)) = &self.answer else {
            return v_flex().h(px(160.)).child(loading(self.wait.clone(), cx));
        };
        // One row for each run of lines of the same commit.
        let mut authors: Vec<(&BlameRow, usize)> = Vec::new();
        for row in blame {
            match authors.last_mut() {
                Some((last, count)) if last.hash == row.hash => *count += 1,
                _ => authors.push((row, 1)),
            }
        }
        let authors = authors.into_iter().take(30).map(|(row, count)| {
            let last = row.final_line as usize + count - 1;
            h_flex()
                .gap(px(10.))
                .text_size(px(12.))
                .child(
                    code(format!("{}–{last}", row.final_line), cx)
                        .flex_none()
                        .w(px(76.))
                        .text_color(p.text_tertiary),
                )
                .child(code(short_hash(&row.hash).to_owned(), cx).text_color(p.text_link))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(130.))
                        .truncate()
                        .child(row.author.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text_secondary)
                        .child(row.summary.clone()),
                )
        });
        let authors: Vec<_> = authors.collect();
        v_flex()
            .gap(px(14.))
            .child(title_block(self.caption.clone(), text.title.clone(), cx))
            .child(
                div()
                    .id("explanation")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .child(selectable(text.body.clone()).line_height(relative(1.55))),
            )
            .when(!authors.is_empty(), |this| {
                this.child(
                    card(cx).p(px(10.)).child(
                        v_flex()
                            .id("authors")
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .gap(px(6.))
                            .children(authors),
                    ),
                )
            })
            .child(
                h_flex().justify_end().child(
                    primary("close-explanation", t("common.close"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    }
}
