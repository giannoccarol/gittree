//! The dialog that creates a pull request.

use gittree_core::git::BranchKind;
use gittree_core::remote_url::Provider;
use gittree_services::ai::AiText;
use gittree_services::hosting::{
    NewPullRequest, compose_pull_request, split_names, split_work_items,
};
use gpui::prelude::*;
use gpui::{App, Context, Entity, Focusable, SharedString, Window, div, px};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{WindowExt, v_flex};
use std::collections::BTreeSet;

use super::agents;
use super::pull_requests::Hosted;
use crate::assets::icon;
use crate::format::split_remote;
use crate::i18n::{language, t};
use crate::preferences::WorkspaceMode;
use crate::services::Services;
use crate::session::{Session, SessionEvent, Target};
use crate::theme::{ActivePalette, RADIUS_SMALL};
use crate::tr;
use crate::ui::{
    Check, Disableable, Picker, Tone, branch_picker, buttons, field, framed, picker_field,
    picker_value, pill, primary, ringed, small_pill, stretching, text_area, text_field, toast,
    toast_error, window_title,
};
use crate::work::Work;

pub struct NewRequest {
    pub hosted: Hosted,
    pub source: Option<String>,
    pub target: Option<String>,
    pub text: Option<AiText>,
}

impl NewRequest {
    pub fn new(hosted: Hosted) -> Self {
        Self {
            hosted,
            source: None,
            target: None,
            text: None,
        }
    }
}

/// Names of the branches that can be merged, wherever they are.
fn branch_names(session: &Session) -> Vec<String> {
    let names = session
        .branches
        .branches
        .iter()
        .filter_map(|branch| match branch.kind {
            BranchKind::Local => Some(branch.name.clone()),
            BranchKind::Remote => {
                let (_, name) = split_remote(&branch.name);
                (!name.is_empty()).then(|| name.to_owned())
            }
        });
    names.collect::<BTreeSet<_>>().into_iter().collect()
}

/// The current branch into the default one.
pub fn usual_branches(session: &Session, source: Option<String>) -> (String, String) {
    let names = branch_names(session);
    let known = |name: &String| names.contains(name);
    let current = Some(session.current_branch().to_owned());
    let source = source.filter(known).or(current.filter(known));
    let source = source
        .or_else(|| names.first().cloned())
        .unwrap_or_default();
    let default = session.branches.default_branch.clone().filter(known);
    let other = || names.iter().find(|name| **name != source).cloned();
    let target = default.or_else(other).unwrap_or_default();
    (source, target)
}

pub fn open(request: NewRequest, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| NewPullRequestForm::new(request, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        // Only its buttons close it: what was written is not to be lost.
        framed(dialog, 560., view.clone(), cx)
            .overlay_closable(false)
            .keyboard(false)
    });
}

struct NewPullRequestForm {
    hosted: Hosted,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    source: Picker,
    target: Picker,
    reviewers: Entity<InputState>,
    assignees: Entity<InputState>,
    labels: Entity<InputState>,
    work_items: Entity<InputState>,
    draft: bool,
    push: bool,
    maintainers: bool,
    remove_source: bool,
    missing_title: bool,
    writing: bool,
    sending: bool,
}

impl NewPullRequestForm {
    fn new(request: NewRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        let session = session.read(cx);
        let NewRequest {
            hosted,
            source,
            target,
            text,
        } = request;
        let names = branch_names(session);
        let (source, usual) = usual_branches(session, source);
        let target = target.unwrap_or(usual);
        let repository = session.repository.clone();
        let mut input = |hint: &str| {
            let hint = if hint.is_empty() {
                SharedString::default()
            } else {
                t(hint)
            };
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let title = input("");
        let reviewers = input("pullRequests.createReviewersHint");
        let assignees = input("pullRequests.createAssigneesHint");
        let labels = input("pullRequests.createLabelsHint");
        let work_items = input("pullRequests.createWorkItemsHint");
        for input in [&title, &reviewers, &assignees, &labels, &work_items] {
            let entered = |this: &mut Self,
                           _: &Entity<InputState>,
                           event: &InputEvent,
                           window: &mut Window,
                           cx: &mut Context<Self>| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.send(window, cx);
                }
            };
            cx.subscribe_in(input, window, entered).detach();
        }
        let body = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(t("pullRequests.createBodyPlaceholder"))
        });
        let focused = title.clone();
        window.defer(cx, move |window, cx| {
            focused.update(cx, |title, cx| title.focus(window, cx));
        });
        // On Azure DevOps the commits already say most of it.
        let prefill = hosted.repository.provider == Provider::Azure && source != target;
        if let Some(repository) = repository.filter(|_| prefill) {
            let (from, to) = (source.clone(), target.clone());
            let job = move || {
                let comparison = repository.compare_branches(&to, &from, 100).ok()?;
                Some(compose_pull_request(&from, &to, &comparison.commits))
            };
            cx.work(window, job, |this, draft, window, cx| {
                let Some(draft) = draft else { return };
                this.fill(&draft.title, &draft.body, window, cx);
                let ids: Vec<_> = draft.work_items.iter().map(u64::to_string).collect();
                this.work_items.update(cx, |input, cx| {
                    if input.value().is_empty() {
                        input.set_value(ids.join(", "), window, cx);
                    }
                });
            });
        }
        let this = Self {
            hosted,
            title,
            body,
            source: branch_picker(names.clone(), &source, window, cx),
            target: branch_picker(names, &target, window, cx),
            reviewers,
            assignees,
            labels,
            work_items,
            draft: false,
            push: true,
            maintainers: true,
            remove_source: false,
            missing_title: false,
            writing: false,
            sending: false,
        };
        if let Some(text) = text {
            this.fill(&text.title, &text.body, window, cx);
        }
        this
    }

    /// Writes only where the user did not.
    fn fill(&self, title: &str, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.title.update(cx, |input, cx| {
            if input.value().trim().is_empty() {
                input.set_value(title.to_owned(), window, cx);
            }
        });
        self.body.update(cx, |input, cx| {
            if input.value().trim().is_empty() {
                input.set_value(body.to_owned(), window, cx);
            }
        });
    }

    fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = Session::global(cx).read(cx).repository.clone() else {
            return;
        };
        let (source, target) = (
            picker_value(&self.source, cx),
            picker_value(&self.target, cx),
        );
        let hint = self.title.read(cx).value().to_string();
        let ai = Services::get(cx).ai.clone();
        self.writing = true;
        cx.notify();
        let job =
            move || ai.pull_request_description(&repository, &source, &target, &hint, language());
        cx.work(window, job, |this, text, window, cx| {
            this.writing = false;
            cx.notify();
            match text {
                Ok(text) => {
                    this.fill(&text.title, &text.body, window, cx);
                    toast(Tone::Success, t("pullRequests.aiGenerated"), window, cx);
                }
                Err(error) => toast_error(&error, window, cx),
            }
        });
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        let title = self.title.read(cx).value().trim().to_owned();
        if title.is_empty() {
            self.missing_title = true;
            self.title.update(cx, |title, cx| title.focus(window, cx));
            return cx.notify();
        }
        let session = Session::global(cx);
        let Some(repository) = session.read(cx).repository.clone() else {
            return;
        };
        let names = |input: &Entity<InputState>| split_names(&input.read(cx).value());
        let new = NewPullRequest {
            title,
            body: self.body.read(cx).value().to_string(),
            source: picker_value(&self.source, cx),
            target: picker_value(&self.target, cx),
            draft: self.draft,
            reviewers: names(&self.reviewers),
            labels: names(&self.labels),
            assignees: names(&self.assignees),
            work_items: split_work_items(&self.work_items.read(cx).value()),
            maintainer_can_modify: self.maintainers,
            remove_source_branch: self.remove_source,
        };
        let hosted = self.hosted.clone();
        // A branch that is only on the remote has nothing to push.
        let local = session
            .read(cx)
            .branches
            .branches
            .iter()
            .any(|branch| branch.kind == BranchKind::Local && branch.name == new.source);
        let push = self.push && local;
        let hosting = Services::get(cx).hosting.clone();
        self.sending = true;
        cx.notify();
        let job = move || {
            if push {
                repository.push(&hosted.remote, Some(&new.source), true)?;
            }
            hosting.create_pull_request(&hosted.repository, &new)
        };
        cx.work(window, job, |this, created, window, cx| {
            this.sending = false;
            cx.notify();
            let created = match created {
                Ok(created) => created,
                // The dialog stays open with what was written.
                Err(error) => return toast_error(&error, window, cx),
            };
            window.close_dialog(cx);
            let number = created.summary.number;
            let text = tr!("pullRequests.createSuccess", number = number);
            toast(Tone::Success, text, window, cx);
            for warning in created.warnings {
                toast(Tone::Warning, warning, window, cx);
            }
            let hosted = this.hosted.clone();
            Session::global(cx).update(cx, |session, cx| {
                session.set_mode(WorkspaceMode::PullRequests, window, cx);
                cx.emit(SessionEvent::PullRequestCreated(hosted.clone()));
                let pull = Box::new(created.summary);
                session.inspect(Target::PullRequest(Box::new(hosted), pull), cx);
                session.refresh(None, window, cx);
            });
        });
    }
}

impl Render for NewPullRequestForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let provider = self.hosted.repository.provider;
        let error = cx.palette().error;
        let missing = self.missing_title && self.title.read(cx).value().trim().is_empty();
        let text = |key: &str, state: &Entity<InputState>, window: &mut Window, cx: &App| {
            let input = text_field(state, 38., None, window, cx).aria_label(t(key));
            let focus = state.focus_handle(cx);
            field(t(key), ringed(input, RADIUS_SMALL, &focus, window, cx), cx)
        };
        let title = text_field(&self.title, 38., None, window, cx)
            .aria_label(t("pullRequests.createTitleField"))
            .when(missing, |this| this.border_color(error));
        let title = ringed(
            title,
            RADIUS_SMALL,
            &self.title.focus_handle(cx),
            window,
            cx,
        );
        let body = stretching("stretch-body", 113., window, cx, |height, window, cx| {
            let body = text_area(&self.body, height, None, window, cx)
                .aria_label(t("pullRequests.createBodyField"));
            ringed(body, RADIUS_SMALL, &self.body.focus_handle(cx), window, cx)
        });
        let view = cx.weak_entity();
        let check = |id: &'static str, key: &str, on: bool, set: fn(&mut Self, bool)| {
            let view = view.clone();
            Check::new(id, t(key), on, move |on, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    set(this, on);
                    cx.notify();
                });
            })
            .gap(px(8.))
        };
        let flags = v_flex()
            .items_start()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(cx.palette().text_secondary)
            .child(check(
                "new-draft",
                "pullRequests.createDraft",
                self.draft,
                |this, on| this.draft = on,
            ))
            .child(check(
                "new-push",
                "pullRequests.createPush",
                self.push,
                |this, on| this.push = on,
            ))
            .when(provider == Provider::GitHub, |this| {
                this.child(check(
                    "new-maintainers",
                    "pullRequests.createMaintainer",
                    self.maintainers,
                    |this, on| this.maintainers = on,
                ))
            })
            .when(provider == Provider::GitLab, |this| {
                this.child(check(
                    "new-remove",
                    "pullRequests.createRemoveSource",
                    self.remove_source,
                    |this, on| this.remove_source = on,
                ))
            });
        let select = |state: &Picker, key: &str, cx: &App| {
            field(
                t(key),
                picker_field(state, t(key), RADIUS_SMALL, window, cx),
                cx,
            )
        };
        let source = select(&self.source, "pullRequests.createSource", cx);
        let target = select(&self.target, "pullRequests.createTarget", cx);
        let area = v_flex()
            // Room for the line around the field with the keyboard.
            .p(px(4.))
            .gap(px(16.))
            .child(field(t("pullRequests.createTitleField"), title, cx))
            .child(field(t("pullRequests.createBodyField"), body, cx))
            .when(agents::enabled(cx), |this| {
                let label = match self.writing {
                    true => "pullRequests.aiGenerating",
                    false => "pullRequests.aiGenerate",
                };
                this.child(
                    div().flex().mb(px(12.)).child(
                        small_pill("pull-request-write", t(label))
                            .icon(icon("sparkle"))
                            .loading(self.writing)
                            .disabled(self.writing)
                            .on_click(cx.listener(|this, _, window, cx| this.write(window, cx))),
                    ),
                )
            })
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(12.))
                    .child(source)
                    .child(target),
            )
            .child(text(
                "pullRequests.createReviewers",
                &self.reviewers,
                window,
                cx,
            ))
            .when(provider != Provider::Azure, |this| {
                this.child(text(
                    "pullRequests.createAssignees",
                    &self.assignees,
                    window,
                    cx,
                ))
            })
            .child(text("pullRequests.createLabels", &self.labels, window, cx))
            .when(provider == Provider::Azure, |this| {
                this.child(text(
                    "pullRequests.createWorkItems",
                    &self.work_items,
                    window,
                    cx,
                ))
            })
            .child(flags);
        // The window minus the margins, the title and the buttons.
        let height = (window.viewport_size().height - px(182.)).max(px(240.));
        v_flex()
            .child(
                window_title(t("pullRequests.createTitle"))
                    .text_size(px(15.21))
                    .line_height(px(22.05)),
            )
            .child(
                // The margins outside of what scrolls, which cuts its content.
                div()
                    .mx(px(-4.))
                    .my(px(12.))
                    .child(div().max_h(height).child(area).overflow_y_scrollbar()),
            )
            .child(
                buttons()
                    .child(
                        pill("new-cancel", t("common.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        primary("new-send", t("pullRequests.createSubmit"))
                            .loading(self.sending)
                            .disabled(self.sending)
                            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                    ),
            )
    }
}
