//! Dialogs with more than a few fields.

use gittree_core::git::{
    ActionBlocker, BlameRow, BranchKind, CommitAction, CommitActionPreview, OperationKind,
    Repository,
};
use gittree_services::ai::AiText;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, Focusable, FontWeight, SharedString, Styled, UniformListScrollHandle,
    Window, div, px, uniform_list,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::spinner::Spinner;
use gpui_component::{Sizable, WindowExt, h_flex, v_flex};
use std::collections::BTreeSet;
use std::rc::Rc;

use crate::assets::icon;
use crate::format::{short_hash, title_hash};
use crate::i18n::t;
use crate::naming::{BranchType, Flow, finish_flow, slug};
use crate::session::Session;
use crate::theme::{ActivePalette, FONT_BUTTON, Height, RADIUS, RADIUS_SMALL, mono};
use crate::tr;
use crate::ui::attempt::{Attempt, Attempts, attempt, waiting};
use crate::ui::motion::mix;
use crate::ui::{
    Check, Disableable, FRAME, Reacting, Segment, Tone, badge, buttons, code, danger, empty_state,
    eyebrow, field, filter_field, first_focus, framed, loading, page_head, pill, primary, reacting,
    ringed, segmented, selectable, show_view, small_segmented, text_field, toast, toast_error,
    topic, window_title,
};
use crate::work::Work;

/// Buttons at the bottom of a dialog.
fn actions<A: IntoElement>(cancel: SharedString, action: A, cx: &App) -> impl IntoElement + use<A> {
    buttons()
        .child(
            pill("dialog-cancel", cancel)
                .disabled(waiting(cx))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(action)
}

/// What went wrong, or a word about it, on a line that is always there.
fn below(text: Option<SharedString>, cx: &App) -> gpui::Div {
    div()
        .min_h(px(18.))
        .text_size(px(11.))
        .text_color(cx.palette().error_text)
        .children(text)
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
    show_view(520., view, window, cx);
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let name = self.name(cx);
        let exists = Self::exists(&name, cx);
        let this = cx.weak_entity();
        let types = segmented(
            "branch-type",
            26.,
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
        let problem = if exists {
            Some(tr!("sidebar.branchAlreadyExists", branch = name))
        } else if name.is_empty() && written {
            Some(t("sidebar.invalidBranchDescription"))
        } else {
            self.attempt.error.clone()
        };
        let heading = v_flex()
            .child(eyebrow(t("sidebar.quickBranchEyebrow").to_uppercase(), cx))
            .child(
                window_title(t("sidebar.quickBranchTitle"))
                    .mt(px(4.))
                    .text_size(px(15.21))
                    .line_height(px(22.05)),
            )
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(12.))
                    .line_height(px(18.6))
                    .text_color(p.text_secondary)
                    .child(t("sidebar.quickBranchHelp")),
            );
        let preview = v_flex()
            .p(px(12.))
            .gap(px(4.))
            .rounded(RADIUS)
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_secondary)
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.text_tertiary)
                    .child(t("sidebar.branchPreview")),
            )
            .child(code(preview, cx).truncate());
        v_flex()
            .child(heading)
            .child(field(t("sidebar.branchType"), types, cx).mt(px(16.)))
            .child(
                field(
                    t("sidebar.branchDescription"),
                    ringed(
                        text_field(&self.description, 38., None, window, cx),
                        RADIUS_SMALL,
                        &self.description.focus_handle(cx),
                        window,
                        cx,
                    ),
                    cx,
                )
                .mt(px(16.)),
            )
            .child(preview.mt(px(16.)))
            .child(
                div()
                    .mt(px(4.))
                    .min_h(px(18.))
                    .text_size(px(11.))
                    .text_color(p.text_tertiary)
                    .child(convention),
            )
            .child(below(problem, cx).mt(px(4.)))
            .child(
                div().mt(px(16.)).child(actions(
                    t("common.cancel"),
                    primary("create-branch", t("sidebar.createBranch"))
                        .icon(icon("git-branch"))
                        .loading(self.attempt.running)
                        .disabled(blocked)
                        .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                    cx,
                )),
            )
    }
}

/// A large button to choose one of few options.
fn choice_card(
    id: impl Into<gpui::ElementId>,
    name: &'static str,
    label: SharedString,
    note: Option<SharedString>,
    selected: bool,
    cx: &App,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Reacting {
    let p = *cx.palette();
    let id = id.into();
    let card = v_flex()
        .id(id.clone())
        .flex_1()
        .min_w_0()
        .items_start()
        .gap(px(4.))
        .p(px(12.))
        .rounded(RADIUS)
        .border_1()
        .cursor_pointer()
        .font_family(FONT_BUTTON)
        .on_click(on_click)
        .child(icon(name).size(px(18.)).text_color(p.text_link))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .child(label),
        )
        .when_some(note, |this, note| {
            this.child(
                div()
                    .max_w_full()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(px(10.5))
                    .text_color(p.text_tertiary)
                    .child(note),
            )
        });
    reacting(id, card, move |card, touched| match selected {
        true => card
            .border_color(p.primary)
            .bg(p.primary_soft)
            .shadow(p.shadow(Height::Low)),
        false => card
            .border_color(mix(p.border_subtle, p.border_default, touched.color))
            .bg(mix(p.surface_primary, p.surface_hover, touched.color)),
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
    show_view(560., view, window, cx);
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

impl Render for GitFlow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let this = cx.weak_entity();
        let tabs = small_segmented(
            "gitflow-tabs",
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
                    let kind = badge(flow.name(), tone, cx);
                    let selected = self.finished.as_ref() == Some(&name);
                    let row = h_flex()
                        .id(("flow", index))
                        .w_full()
                        .cursor_pointer()
                        .flex_none()
                        .px(px(12.))
                        .py(px(8.))
                        .gap(px(12.))
                        .rounded(RADIUS)
                        .border_1()
                        .child(match flow {
                            Flow::Feature => kind.bg(p.primary_soft).text_color(p.text_link),
                            _ => kind,
                        })
                        .child(code(name.clone(), cx).flex_1().min_w_0().truncate())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.finished = Some(name.clone());
                            cx.notify();
                        }));
                    reacting(("flow", index), row, move |row, touched| match selected {
                        true => row.border_color(p.primary).bg(p.primary_soft),
                        false => row
                            .border_color(mix(p.border_subtle, p.border_default, touched.color))
                            .bg(mix(p.surface_primary, p.surface_hover, touched.color)),
                    })
                })
                .collect();
            let empty = rows.is_empty();
            v_flex()
                .gap(px(16.))
                .child(topic(
                    "git-merge",
                    t("gitflow.finishTab"),
                    div().child(t("gitflow.finishHelp")),
                    cx,
                ))
                .child(if empty {
                    empty_state("git-branch", t("gitflow.noBranches"), cx).into_any_element()
                } else {
                    v_flex()
                        .id("flows")
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .gap(px(8.))
                        .children(rows)
                        .into_any_element()
                })
                .children(self.attempt.problem(cx))
                .child(
                    h_flex().justify_end().child(
                        primary("gitflow-finish", t("gitflow.finishButton"))
                            .icon(icon("git-merge"))
                            .loading(self.attempt.running)
                            .disabled(self.finished.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.finish(window, cx))),
                    ),
                )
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
                    cx.listener(move |this, _, _, cx| {
                        this.flow = flow;
                        cx.notify();
                    }),
                )
            });
            let cards: Vec<_> = cards.collect();
            let name = self.name(cx);
            let field_focus = self.description.focus_handle(cx);
            let typing = field_focus.contains_focused(window, cx);
            v_flex()
                .gap(px(16.))
                .child(topic(
                    "git-branch",
                    t("gitflow.startTab"),
                    div().child(t("gitflow.startHelp")),
                    cx,
                ))
                .child(h_flex().gap(px(8.)).children(cards))
                .child(field(
                    t("gitflow.descriptionLabel"),
                    text_field(&self.description, 35.4, Some(p.primary), window, cx)
                        .rounded(RADIUS)
                        .bg(p.surface_primary)
                        .when(!typing, |this| this.border_color(p.border_subtle)),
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
                        .border_color(p.border_subtle)
                        .bg(p.surface_secondary)
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(p.text_tertiary)
                                .child(t("gitflow.preview")),
                        )
                        .child(
                            code(name.clone().unwrap_or("—".to_owned()), cx)
                                .text_color(p.primary)
                                .min_w_0()
                                .truncate(),
                        ),
                )
                .children(self.attempt.problem(cx))
                .child(
                    h_flex().justify_end().child(
                        primary("gitflow-start", t("gitflow.startButton"))
                            .icon(icon("plus"))
                            .loading(self.attempt.running)
                            .disabled(name.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
                )
        };
        v_flex()
            .child(page_head("GitFlow".into(), t("gitflow.title"), cx))
            .child(
                v_flex()
                    .p(px(32.))
                    .gap(px(16.))
                    .child(h_flex().child(tabs))
                    .child(body),
            )
    }
}

/// A row with its own edge, for what a commit has.
fn item<E: Styled>(row: E, cx: &App) -> E {
    let p = cx.palette();
    row.h(px(34.))
        .px(px(12.))
        .gap(px(8.))
        .rounded(RADIUS)
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .font_family(mono(cx))
        .text_size(px(11.))
        .text_color(p.text_primary)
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
    show_view(FRAME, view, window, cx);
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
            let (this, name) = (cx.weak_entity(), tag.clone());
            let checked = self.selected.contains(tag);
            let change = move |checked, _: &mut Window, cx: &mut App| {
                let name = name.clone();
                let _ = this.update(cx, |this, cx| {
                    if checked {
                        this.selected.insert(name);
                    } else {
                        this.selected.remove(&name);
                    }
                    cx.notify();
                });
            };
            let check = Check::new(("tag", index), tag.clone(), checked, change);
            item(check.icon("tag"), cx)
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .child(eyebrow(title_hash(&self.hash).to_uppercase(), cx))
            .child(window_title(t("commitMenu.deleteTagTitle")))
            .child(
                v_flex()
                    .id("tags")
                    .my(px(12.))
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .gap(px(4.))
                    .children(rows),
            )
            .child(below(self.attempt.error.clone(), cx).mb(px(20.)))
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

/// Between the files of the list.
const ITEM_GAP: f32 = 4.;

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
    show_view(FRAME, view, window, cx);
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
                            let p = *cx.palette();
                            let selected = this.selected.as_ref() == Some(&path);
                            let file = item(h_flex().id(("file", row)), cx)
                                .w_full()
                                .cursor_pointer()
                                .map(|this| match selected {
                                    true => this.border_color(p.primary).bg(p.primary_soft),
                                    false => {
                                        this.hover(move |style| style.border_color(p.border_strong))
                                    }
                                })
                                .child(icon("file-code").flex_none().size(px(11.)))
                                .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected = Some(path.clone());
                                    cx.notify();
                                }));
                            div().pb(px(ITEM_GAP)).child(file)
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        // As high as its rows, up to a limit; a message needs its own room.
        let rows = self.visible.len() as f32 * (34. + ITEM_GAP) - ITEM_GAP;
        let height = if rows > 0. { rows.min(280.) } else { 148. };
        v_flex()
            .child(eyebrow(title_hash(&self.hash).to_uppercase(), cx))
            .child(window_title(t("commitMenu.checkoutFileTitle")))
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(11.))
                    .line_height(px(16.5))
                    .text_color(cx.palette().text_secondary)
                    .child(t("commitMenu.checkoutFileHelp")),
            )
            .child(filter_field(&self.filter, 34., cx).mt(px(20.)))
            .child(
                div()
                    .id("file-area")
                    .my(px(12.))
                    .h(px(height))
                    .child(list)
                    .vertical_scrollbar(&self.scroll),
            )
            .child(below(self.attempt.error.clone(), cx).mb(px(20.)))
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

/// Shows what the action does, and starts it once confirmed.
pub fn preview(
    action: CommitAction,
    hashes: Vec<String>,
    preview: Rc<CommitActionPreview>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = match action {
        CommitAction::Rebase => t("commitMenu.rebaseTitle"),
        CommitAction::CherryPick => t("commitMenu.cherryPickTitle"),
    };
    let focus = first_focus(window, cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let confirm = {
            let hashes = hashes.clone();
            move |window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                run_action(action, hashes.clone(), window, cx);
            }
        };
        let ok = confirm.clone();
        let content = v_flex()
            .gap(px(16.))
            .child(eyebrow(t("commitMenu.previewEyebrow").to_uppercase(), cx))
            .child(window_title(title.clone()))
            .child(preview_body(&hashes[0], &preview, cx))
            .child(actions(
                t("common.cancel"),
                primary("confirm-preview", t("common.continue"))
                    .track_focus(&focus)
                    .on_click(move |_, window, cx| confirm(window, cx)),
                cx,
            ));
        framed(dialog, FRAME, content, cx).on_ok(move |_, window, cx| {
            ok(window, cx);
            false
        })
    });
}

fn run_action(action: CommitAction, hashes: Vec<String>, window: &mut Window, cx: &mut App) {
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

pub fn blocker_text(blocker: &ActionBlocker) -> SharedString {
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

fn preview_body(target: &str, preview: &CommitActionPreview, cx: &App) -> impl IntoElement + use<> {
    let p = *cx.palette();
    let target = target.get(..12).unwrap_or(target);
    let fact = |label: &str, value: String, code: bool| {
        v_flex()
            .flex_1()
            .min_w_0()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_secondary)
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.text_tertiary)
                    .child(t(label)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(12.))
                    .when(code, |this| this.font_family(mono(cx)))
                    .child(value),
            )
    };
    let clean = if preview.local_changes.is_empty() {
        "commitMenu.clean"
    } else {
        "commitMenu.dirty"
    };
    let last = preview.commits.len() + preview.files.len().min(100);
    let row = |index: usize| {
        h_flex()
            .flex_none()
            .h(px(36.))
            .px(px(12.))
            .gap(px(8.))
            .when(index + 1 < last, |this| this.border_b_1())
            .border_color(p.border_subtle)
    };
    let name = |text: &str| div().flex_1().min_w_0().truncate().child(text.to_owned());
    let commits = preview.commits.iter().enumerate().map(|(index, commit)| {
        let hash = commit.hash.get(..8).unwrap_or(&commit.hash).to_owned();
        row(index)
            .child(code(hash, cx).flex_none().w(px(78.)).text_size(px(11.)))
            .child(name(&commit.subject))
    });
    let files = preview.files.iter().take(100).enumerate();
    let files = files.map(|(index, path)| {
        row(preview.commits.len() + index)
            .text_color(p.text_secondary)
            .child(
                div()
                    .flex_none()
                    .w(px(18.))
                    .child(icon("file").size(px(13.))),
            )
            .child(name(path))
    });
    let (color, edge, sign, text) = match &preview.blocker {
        None => (
            p.success_text,
            p.success,
            "check-circle",
            t("commitMenu.ready"),
        ),
        Some(blocker) => (
            p.warning_text,
            p.warning,
            "warning-circle",
            blocker_text(blocker),
        ),
    };
    v_flex()
        .gap(px(16.))
        .child(
            h_flex()
                .min_h(px(40.))
                .px(px(12.))
                .py(px(8.))
                .gap(px(8.))
                .rounded(RADIUS)
                .border_1()
                .border_color(edge)
                .bg(p.surface_secondary)
                .text_color(color)
                .child(icon(sign).flex_none().size(px(13.)))
                .child(div().flex_1().min_w_0().child(text)),
        )
        .child(
            v_flex()
                .gap(px(8.))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(fact("commitMenu.target", target.to_owned(), true))
                        .child(fact(
                            "commitMenu.commits",
                            preview.commits.len().to_string(),
                            false,
                        )),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(fact(
                            "commitMenu.files",
                            preview.files.len().to_string(),
                            false,
                        ))
                        .child(fact("commitMenu.workingTree", t(clean).to_string(), false)),
                ),
        )
        .child(
            v_flex()
                .id("preview-list")
                .max_h(px(240.))
                .overflow_y_scroll()
                .rounded(RADIUS)
                .border_1()
                .border_color(p.border_subtle)
                .children(commits.collect::<Vec<_>>())
                .children(files.collect::<Vec<_>>()),
        )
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
    show_view(FRAME, view, window, cx);
}

impl Render for Explanation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let Some((text, blame)) = &self.answer else {
            return h_flex()
                .justify_center()
                .gap(px(8.))
                .p(px(16.))
                .text_color(p.text_secondary)
                .child(
                    Spinner::new()
                        .icon(icon("circle-notch"))
                        .with_size(px(16.))
                        .color(p.primary),
                )
                .child(self.wait.clone());
        };
        let authors = blame.iter().take(30).map(|row| {
            h_flex()
                .flex_none()
                .gap(px(8.))
                .text_size(px(11.))
                .text_color(p.text_secondary)
                .child(
                    div()
                        .flex_none()
                        .font_family(mono(cx))
                        .text_color(p.text_link)
                        .child(short_hash(&row.hash).to_owned()),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(px(160.))
                        .truncate()
                        .child(row.author.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(row.summary.clone()),
                )
        });
        let authors: Vec<_> = authors.collect();
        let sheet = || {
            v_flex()
                .rounded(RADIUS)
                .border_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
        };
        v_flex()
            .gap(px(12.))
            .child(eyebrow(self.caption.to_uppercase(), cx))
            .child(
                window_title(text.title.clone())
                    .text_size(px(15.21))
                    .line_height(px(22.05)),
            )
            .child(
                sheet()
                    .id("explanation")
                    .max_h(window.viewport_size().height * 0.55)
                    .overflow_y_scroll()
                    .p(px(12.))
                    .text_size(px(12.))
                    .child(
                        selectable(text.body.clone())
                            .line_height(px(18.6))
                            .text_color(p.text_secondary),
                    ),
            )
            .when(!authors.is_empty(), |this| {
                this.child(
                    sheet()
                        .id("authors")
                        .max_h(window.viewport_size().height * 0.3)
                        .overflow_y_scroll()
                        .p(px(8.))
                        .gap(px(4.))
                        .children(authors),
                )
            })
            .child(
                buttons().child(
                    primary("close-explanation", t("common.close"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    }
}
