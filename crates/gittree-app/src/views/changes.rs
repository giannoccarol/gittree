//! Changes of the working tree and the commit composer.

use gittree_core::Result;
use gittree_core::git::{
    ChangedFile, CommitOptions, Identity, IdentityScope, Repository, WorkingTree,
};
use gittree_services::ai::AiText;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, SharedString, UniformListScrollHandle, Window,
    div, px, relative, uniform_list,
};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};
use std::path::PathBuf;

use crate::assets::icon;
use crate::i18n::{language, t};
use crate::preferences::{Preferences, WorkspaceMode};
use crate::services::Services;
use crate::session::{Session, SessionEvent, Target};
use crate::theme::{ActivePalette, RADIUS, mono};
use crate::tr;
use crate::ui::{
    Disableable, Form, Question, Tone, badge, checkbox, empty_state, eyebrow, list_row, notice,
    panel, pill, primary, small_icon_button, small_pill, toast, toast_error, with_height,
};
use crate::work::Work;

const ROW: f32 = 39.;

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    Message,
    Explanation,
}

pub struct Changes {
    session: Entity<Session>,
    selected: Option<(String, bool)>,
    summary: Entity<InputState>,
    body: Entity<TextareaState>,
    author_name: Entity<InputState>,
    author_email: Entity<InputState>,
    amend: bool,
    signoff: bool,
    sign: bool,
    other_author: bool,
    identity: Option<Identity>,
    identity_error: Option<String>,
    explanation: Option<AiText>,
    busy: Option<Busy>,
    committing: bool,
    /// Repository of the text in the composer.
    draft_of: Option<PathBuf>,
    unstaged_scroll: UniformListScrollHandle,
    staged_scroll: UniformListScrollHandle,
}

impl Changes {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe_in(&session, window, |this, session, window, cx| {
            if session.read(cx).mode == WorkspaceMode::Changes && this.identity.is_none() {
                this.read_identity(window, cx);
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(
            &session,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                SessionEvent::Opened => this.reset(window, cx),
                SessionEvent::Identity => this.read_identity(window, cx),
                SessionEvent::Inspect(target) => {
                    this.selected = match target {
                        Target::WorkingFile { path, staged } => Some((path.clone(), *staged)),
                        _ => None,
                    };
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        let input = |key: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(t(key)))
        };
        let summary = input("changes.summaryPlaceholder", window, cx);
        let body =
            cx.new(|cx| TextareaState::new(window, cx).placeholder(t("changes.bodyPlaceholder")));
        cx.subscribe_in(
            &summary,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                InputEvent::Change => this.save_draft(cx),
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.commit(window, cx),
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &body,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                InputEvent::Change => this.save_draft(cx),
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.commit(window, cx),
                _ => {}
            },
        )
        .detach();
        Self {
            session,
            selected: None,
            summary,
            body,
            author_name: input("changes.authorName", window, cx),
            author_email: input("changes.authorEmail", window, cx),
            amend: false,
            signoff: false,
            sign: false,
            other_author: false,
            identity: None,
            identity_error: None,
            explanation: None,
            busy: None,
            committing: false,
            draft_of: None,
            unstaged_scroll: UniformListScrollHandle::new(),
            staged_scroll: UniformListScrollHandle::new(),
        }
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = None;
        self.identity = None;
        self.identity_error = None;
        self.explanation = None;
        self.busy = None;
        self.committing = false;
        (self.amend, self.signoff, self.sign, self.other_author) = (false, false, false, false);
        self.draft_of = self.session.read(cx).path().map(ToOwned::to_owned);
        let draft = self.draft_of.as_ref();
        let draft = draft.and_then(|path| Preferences::get(cx).repository(path).commit_draft);
        let (summary, body) = draft.unwrap_or_default();
        self.set_message(summary, body, window, cx);
    }

    fn set_message(
        &mut self,
        summary: String,
        body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.summary
            .update(cx, |state, cx| state.set_value(summary, window, cx));
        self.body
            .update(cx, |state, cx| state.set_value(body, window, cx));
        cx.notify();
    }

    fn message(&self, cx: &App) -> (String, String) {
        (
            self.summary.read(cx).value().to_string(),
            self.body.read(cx).value().to_string(),
        )
    }

    /// Kept for the next start of the program.
    fn save_draft(&mut self, cx: &mut Context<Self>) {
        let (summary, body) = self.message(cx);
        let draft = (!summary.is_empty() || !body.is_empty()).then_some((summary, body));
        if let Some(path) = self.draft_of.clone()
            && Preferences::get(cx).repository(&path).commit_draft != draft
        {
            Preferences::update_repository(&path, cx, |repository| repository.commit_draft = draft);
        }
        cx.notify();
    }

    fn read_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        let path = repository.path().to_path_buf();
        cx.work(
            window,
            move || repository.identity(),
            move |this, identity, _, cx| {
                if this.draft_of.as_ref() != Some(&path) {
                    return;
                }
                match identity {
                    Ok(identity) => {
                        this.sign =
                            identity.signing.enabled_by_default && identity.signing.available();
                        this.identity = Some(identity);
                        this.identity_error = None;
                    }
                    Err(error) => this.identity_error = Some(crate::format::error_text(&error)),
                }
                cx.notify();
            },
        );
    }

    fn edit_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = |value: Option<&(String, IdentityScope)>| {
            value.map(|(text, _)| text.clone()).unwrap_or_default()
        };
        let identity = self.identity.as_ref();
        let name = value(identity.and_then(|identity| identity.name.as_ref()));
        let email = value(identity.and_then(|identity| identity.email.as_ref()));
        let this = cx.weak_entity();
        Form::new(t("changes.identityTitle"))
            .note(t("changes.identityHelp"))
            .text("name", t("changes.authorName"), name)
            .text("email", t("changes.authorEmail"), email)
            .choice(
                "scope",
                t("changes.identityScope"),
                vec![
                    ("local", t("changes.scopeLocal")),
                    ("global", t("changes.scopeGlobal")),
                ],
                "local",
            )
            .open(window, cx, move |values, window, cx| {
                let scope = match values.text("scope").as_str() {
                    "global" => IdentityScope::Global,
                    _ => IdentityScope::Local,
                };
                Session::global(cx).update(cx, |session, cx| {
                    let job = move |repository: &Repository| {
                        repository.set_identity(&values.text("name"), &values.text("email"), scope)
                    };
                    session.git(window, cx, job, move |_, (), window, cx| {
                        // It reads the session, which is still busy here.
                        window.defer(cx, move |window, cx| {
                            let _ = this.update(cx, |this, cx| this.read_identity(window, cx));
                        });
                    });
                });
            });
    }

    fn paths(&self, staged: bool, cx: &App) -> Vec<String> {
        let tree = self.session.read(cx).worktree.as_ref();
        let files = tree.into_iter().flat_map(|tree| tree.files.iter());
        let side = files.filter(|file| {
            if staged {
                file.staged()
            } else {
                file.unstaged()
            }
        });
        side.map(|file| file.path.clone()).collect()
    }

    /// Runs an operation that gives back the new state of the working tree.
    fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: Option<SharedString>,
        job: impl FnOnce(&Repository, &str) -> Result<WorkingTree> + Send + 'static,
    ) {
        let selected = self.selected.clone();
        self.session.update(cx, |session, cx| {
            let Some(snapshot) = session.worktree.as_ref().map(|tree| tree.snapshot.clone()) else {
                return;
            };
            let job = move |repository: &Repository| job(repository, &snapshot);
            session.git(window, cx, job, move |session, tree, window, cx| {
                // The open file follows its change to the other list.
                if let Some((path, staged)) = selected {
                    let file = tree.files.iter().find(|file| file.path == path);
                    session.inspect(
                        match file {
                            Some(file)
                                if if staged {
                                    file.staged()
                                } else {
                                    file.unstaged()
                                } =>
                            {
                                Target::WorkingFile { path, staged }
                            }
                            Some(_) => Target::WorkingFile {
                                path,
                                staged: !staged,
                            },
                            None => Target::Nothing,
                        },
                        cx,
                    );
                }
                session.set_worktree(tree, window, cx);
                if let Some(done) = done {
                    toast(Tone::Success, done, window, cx);
                }
            });
        });
    }

    fn move_paths(
        &mut self,
        staged: bool,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !paths.is_empty() {
            self.change(window, cx, None, move |repository, snapshot| match staged {
                true => repository.unstage(snapshot, &paths),
                false => repository.stage(snapshot, &paths),
            });
        }
    }

    fn discard(&mut self, paths: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let this = cx.weak_entity();
        Question {
            title: t("changes.discardTitle"),
            message: tr!("changes.discardConfirm", count = paths.len()),
            action: t("changes.discardAction"),
            danger: true,
        }
        .ask(window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| {
                this.change(
                    window,
                    cx,
                    Some(t("changes.discarded")),
                    move |repository, snapshot| repository.discard(snapshot, &paths),
                );
            });
        });
    }

    fn submodules(&mut self, init: bool, window: &mut Window, cx: &mut Context<Self>) {
        let key = if init {
            "changes.submodulesInitialized"
        } else {
            "changes.submodulesUpdated"
        };
        self.session.update(cx, |session, cx| {
            session.git_done(t(key), window, cx, move |repository| {
                repository.update_submodules(init)
            });
        });
    }

    fn can_commit(&self, cx: &App) -> bool {
        let session = self.session.read(cx);
        let staged = session
            .worktree
            .as_ref()
            .is_some_and(|tree| tree.staged().next().is_some());
        !self.committing
            && (staged || self.amend)
            && !self.summary.read(cx).value().trim().is_empty()
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_commit(cx) {
            return;
        }
        let configured = self.identity.as_ref().is_some_and(Identity::is_configured);
        if !configured && !self.other_author {
            return self.edit_identity(window, cx);
        }
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        let (summary, body) = self.message(cx);
        let author = self.other_author.then(|| {
            let value = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
            (value(&self.author_name), value(&self.author_email))
        });
        let (amend, signoff) = (self.amend, self.signoff);
        // Only a choice of the user overrides the configuration.
        let by_default = self
            .identity
            .as_ref()
            .is_some_and(|it| it.signing.enabled_by_default);
        let sign = (self.sign != by_default).then_some(self.sign);
        self.committing = true;
        cx.notify();
        let path = repository.path().to_path_buf();
        let job = move || {
            repository.commit(&CommitOptions {
                summary: summary.trim(),
                body: &body,
                amend,
                signoff,
                sign,
                author: author
                    .as_ref()
                    .map(|(name, email)| (name.as_str(), email.as_str())),
            })
        };
        cx.work(window, job, move |this, result, window, cx| {
            let same = this.draft_of.as_ref() == Some(&path);
            if same {
                this.committing = false;
            }
            match result {
                Ok(hash) => {
                    Preferences::update_repository(&path, cx, |it| it.commit_draft = None);
                    Preferences::update(cx, |preferences| preferences.onboarding.commit = true);
                    toast(Tone::Success, t("changes.commitCreated"), window, cx);
                    if same {
                        this.amend = false;
                        this.explanation = None;
                        this.set_message(String::new(), String::new(), window, cx);
                        this.session.update(cx, |session, cx| {
                            session.refresh(Some(hash), window, cx);
                        });
                    }
                }
                Err(error) => toast_error(&error, window, cx),
            }
            cx.notify();
        });
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (summary, body) = self.message(cx);
        if summary.trim().is_empty() && body.trim().is_empty() {
            return self.write_message(window, cx);
        }
        let this = cx.weak_entity();
        Question {
            title: t("changes.aiReplaceTitle"),
            message: t("changes.aiReplaceConfirm"),
            action: t("common.continue"),
            danger: false,
        }
        .ask(window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.write_message(window, cx));
        });
    }

    fn write_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_ai(Busy::Message, window, cx, |this, text, window, cx| {
            this.set_message(text.title, text.body, window, cx);
            this.save_draft(cx);
            toast(Tone::Success, t("changes.aiGenerated"), window, cx);
        });
    }

    fn explain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_ai(Busy::Explanation, window, cx, |this, text, window, cx| {
            this.explanation = Some(text);
            toast(Tone::Success, t("changes.aiExplained"), window, cx);
        });
    }

    fn ask_ai(
        &mut self,
        busy: Busy,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, AiText, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(busy);
        cx.notify();
        let ai = Services::get(cx).ai.clone();
        let path = repository.path().to_path_buf();
        let job = move || match busy {
            Busy::Message => ai.commit_message(&repository, "", language()),
            Busy::Explanation => ai.explain_changes(&repository, language()),
        };
        cx.work(window, job, move |this, result, window, cx| {
            if this.draft_of.as_ref() != Some(&path) {
                return;
            }
            this.busy = None;
            match result {
                Ok(text) => then(this, text, window, cx),
                Err(error) => toast_error(&error, window, cx),
            }
            cx.notify();
        });
    }

    fn list(&self, staged: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.paths(staged, cx).len();
        let (id, empty, scroll) = match staged {
            true => ("staged", "changes.noStaged", &self.staged_scroll),
            false => ("unstaged", "changes.noUnstaged", &self.unstaged_scroll),
        };
        let content = if count == 0 {
            empty_state("check-circle", t(empty), cx).into_any_element()
        } else {
            uniform_list(
                id,
                count,
                cx.processor(
                    move |this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                        let tree = this.session.read(cx).worktree.as_ref();
                        let files = tree.into_iter().flat_map(|tree| tree.files.iter());
                        let side =
                            files.filter(|it| if staged { it.staged() } else { it.unstaged() });
                        let files: Vec<ChangedFile> =
                            side.skip(range.start).take(range.len()).cloned().collect();
                        let rows = files.iter().enumerate();
                        rows.map(|(index, file)| this.row(range.start + index, file, staged, cx))
                            .collect::<Vec<_>>()
                    },
                ),
            )
            .track_scroll(scroll)
            .size_full()
            .into_any_element()
        };
        div()
            .id((id, 1_usize))
            .flex_1()
            .min_h_0()
            .child(content)
            .vertical_scrollbar(scroll)
    }

    fn row(
        &self,
        index: usize,
        file: &ChangedFile,
        staged: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = *cx.palette();
        let selected = self.selected.as_ref() == Some(&(file.path.clone(), staged));
        let (code, tone) = file_status(file, staged);
        let (background, color) = match tone {
            Tone::Neutral => (p.surface_secondary, p.text_link),
            tone => tone.colors(cx),
        };
        let (open, moved, discarded) = (file.path.clone(), file.path.clone(), file.path.clone());
        let tooltip = match &file.old_path {
            Some(old) => format!("{old} → {}", file.path),
            None => file.path.clone(),
        };
        let (name, key) = if staged {
            ("minus", "changes.unstageFile")
        } else {
            ("plus", "changes.stageFile")
        };
        let list = if staged { "staged-row" } else { "unstaged-row" };
        list_row((list, index), selected, cx)
            .h(px(ROW))
            .px(px(12.))
            .gap(px(8.))
            .rounded_none()
            .border_b_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .flex_none()
                    .w(px(26.))
                    .h(px(22.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(background)
                    .text_color(color)
                    .font_family(mono(cx))
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .child(code.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if selected {
                        p.text_primary
                    } else {
                        p.text_secondary
                    })
                    .child(file.path.clone()),
            )
            .when(file.submodule, |this| {
                this.child(badge(t("changes.submodule"), Tone::Info, cx))
            })
            .when(!staged, |this| {
                this.child(
                    small_icon_button(("discard", index), "trash", t("changes.discardFile"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.discard(vec![discarded.clone()], window, cx);
                        })),
                )
            })
            .child(
                small_icon_button(
                    (if staged { "unstage" } else { "stage" }, index),
                    name,
                    t(key),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.move_paths(staged, vec![moved.clone()], window, cx);
                })),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let path = open.clone();
                this.session.update(cx, |session, cx| {
                    session.inspect(Target::WorkingFile { path, staged }, cx);
                });
            }))
            .into_any_element()
    }

    fn section(&self, staged: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let count = self.paths(staged, cx).len();
        let title = if staged {
            "changes.staged"
        } else {
            "changes.unstaged"
        };
        let header = h_flex()
            .flex_none()
            .h(px(48.))
            .px(px(12.))
            .gap(px(8.))
            .border_b_1()
            .border_color(p.border_subtle)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(title)))
            .child(
                div()
                    .px(px(8.))
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(count.to_string()),
            )
            .child(div().flex_1());
        let header = if staged {
            header.child(
                small_pill("unstage-all", t("changes.unstageAll"))
                    .icon(icon("minus-circle"))
                    .disabled(count == 0)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.move_paths(true, this.paths(true, cx), window, cx);
                    })),
            )
        } else {
            header
                .child(
                    small_pill("discard-all", t("changes.discardAll"))
                        .icon(icon("trash"))
                        .disabled(count == 0)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.discard(this.paths(false, cx), window, cx);
                        })),
                )
                .child(
                    small_pill("stage-all", t("changes.stageAll"))
                        .icon(icon("plus-circle"))
                        .disabled(count == 0)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.move_paths(false, this.paths(false, cx), window, cx);
                        })),
                )
        };
        panel(cx)
            .flex_1()
            .rounded(RADIUS)
            .child(header)
            .child(self.list(staged, cx))
    }

    fn check(
        &self,
        id: &'static str,
        key: &str,
        checked: bool,
        disabled: bool,
        cx: &mut Context<Self>,
        set: impl Fn(&mut Self, bool) + 'static,
    ) -> Checkbox {
        let color = cx.palette().text_secondary;
        checkbox(id)
            .label(t(key))
            .text_color(color)
            .checked(checked)
            .disabled(disabled)
            .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                set(this, *checked);
                cx.notify();
            }))
    }

    fn composer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let agents = Services::get(cx).agents.settings().agents_enabled;
        let nothing = self
            .session
            .read(cx)
            .worktree
            .as_ref()
            .is_none_or(|it| it.files.is_empty());
        let signing = self.identity.as_ref().map(|identity| &identity.signing);
        let can_sign = signing.is_some_and(gittree_core::git::Signing::available);
        let sign_help = match signing {
            Some(signing) if can_sign => tr!("changes.signingReady", format = signing.format),
            _ => t("changes.signingUnavailable"),
        };
        let identity: SharedString = match (&self.identity_error, &self.identity) {
            (Some(error), _) => error.clone().into(),
            (None, Some(identity)) => match (&identity.name, &identity.email) {
                (Some((name, _)), Some((email, _))) => format!("{name} <{email}>").into(),
                _ => t("changes.identityMissing"),
            },
            (None, None) => SharedString::default(),
        };
        let input = |state: &Entity<InputState>| {
            with_height(Input::new(state), 35.)
                .text_size(px(13.))
                .rounded(RADIUS)
                .bg(p.surface_input)
        };
        v_flex()
            .flex_none()
            .px(px(16.))
            .py(px(12.))
            .gap(px(8.))
            .border_t_1()
            .border_color(p.border_default)
            .bg(p.surface_primary)
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(eyebrow(t("changes.composerEyebrow").to_uppercase(), cx))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t("changes.composerTitle")),
                            ),
                    )
                    .when(agents, |this| {
                        let label = |busy, active: &str, idle: &str| {
                            t(if self.busy == Some(busy) {
                                active
                            } else {
                                idle
                            })
                        };
                        let write =
                            label(Busy::Message, "changes.aiGenerating", "changes.aiGenerate");
                        let explain = label(
                            Busy::Explanation,
                            "changes.aiExplaining",
                            "changes.aiExplain",
                        );
                        this.child(
                            pill("ai-commit", write)
                                .h(px(30.))
                                .icon(icon("sparkle"))
                                .loading(self.busy == Some(Busy::Message))
                                .disabled(nothing || self.busy.is_some())
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.generate(window, cx)),
                                ),
                        )
                        .child(
                            pill("ai-explain", explain)
                                .h(px(30.))
                                .icon(icon("sparkle"))
                                .loading(self.busy == Some(Busy::Explanation))
                                .disabled(nothing || self.busy.is_some())
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.explain(window, cx)),
                                ),
                        )
                    })
                    .child(
                        pill("identity", t("changes.identity"))
                            .h(px(30.))
                            .icon(icon("identification-card"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.edit_identity(window, cx)),
                            ),
                    ),
            )
            .when_some(self.explanation.clone(), |this, text| {
                this.child(
                    div()
                        .relative()
                        .child(
                            div()
                                .id("explanation")
                                .max_h(px(200.))
                                .overflow_y_scroll()
                                .child(notice(Tone::Info, "sparkle", text.title, text.body, cx)),
                        )
                        .child(
                            div().absolute().top(px(6.)).right(px(6.)).child(
                                small_icon_button(
                                    "close-explanation",
                                    "x",
                                    t("changes.aiExplainClose"),
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.explanation = None;
                                        cx.notify();
                                    },
                                )),
                            ),
                        ),
                )
            })
            .child(input(&self.summary))
            .child(
                Textarea::new(&self.body)
                    .h(px(58.))
                    .text_size(px(13.))
                    .rounded(RADIUS)
                    .bg(p.surface_input),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(16.))
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .child(self.check(
                        "amend",
                        "changes.amend",
                        self.amend,
                        false,
                        cx,
                        |this, on| {
                            this.amend = on;
                        },
                    ))
                    .child(self.check(
                        "signoff",
                        "changes.signoff",
                        self.signoff,
                        false,
                        cx,
                        |this, on| {
                            this.signoff = on;
                        },
                    ))
                    .child(
                        self.check(
                            "sign",
                            "changes.signing",
                            self.sign,
                            !can_sign,
                            cx,
                            |this, on| {
                                this.sign = on;
                            },
                        )
                        .tooltip(sign_help),
                    )
                    .child(self.check(
                        "other-author",
                        "changes.overrideAuthor",
                        self.other_author,
                        false,
                        cx,
                        |this, on| this.other_author = on,
                    )),
            )
            .when(self.other_author, |this| {
                this.child(
                    h_flex()
                        .gap(px(8.))
                        .child(input(&self.author_name).flex_1())
                        .child(input(&self.author_email).flex_1()),
                )
            })
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .line_height(relative(1.4))
                            .text_color(p.text_secondary)
                            .child(identity),
                    )
                    .child(
                        primary("commit", t("changes.commit"))
                            .icon(icon("check-circle"))
                            .loading(self.committing)
                            .disabled(!self.can_commit(cx))
                            .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx))),
                    ),
            )
    }
}

/// Letter and color of the change of a file.
fn file_status(file: &ChangedFile, staged: bool) -> (char, Tone) {
    if file.conflicted {
        return ('!', Tone::Error);
    }
    if file.untracked() {
        return ('?', Tone::Neutral);
    }
    let code = if staged { file.index } else { file.worktree };
    match code {
        ' ' | '.' => ('M', Tone::Neutral),
        code => (code, Tone::Neutral),
    }
}

impl Render for Changes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.session.read(cx);
        let submodules = session
            .worktree
            .as_ref()
            .is_some_and(|tree| !tree.submodules.is_empty());
        let p = *cx.palette();
        let lists =
            v_flex()
                .flex_1()
                .min_h_0()
                .p(px(12.))
                .gap(px(12.))
                .bg(p.surface_secondary)
                .when(submodules, |this| {
                    this.child(
                        notice(
                            Tone::Info,
                            "package",
                            t("changes.submodulesDetected"),
                            "",
                            cx,
                        )
                        .items_center()
                        .child(
                            pill("init-submodules", t("changes.submodulesInit"))
                                .h(px(28.))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submodules(true, window, cx)
                                })),
                        )
                        .child(
                            pill("update-submodules", t("changes.submodulesUpdate"))
                                .h(px(28.))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submodules(false, window, cx)
                                })),
                        ),
                    )
                })
                .child(
                    h_flex()
                        .flex_1()
                        .min_h(px(120.))
                        .items_stretch()
                        .gap(px(12.))
                        .child(self.section(false, cx))
                        .child(self.section(true, cx)),
                );
        v_flex().size_full().child(lists).child(self.composer(cx))
    }
}
