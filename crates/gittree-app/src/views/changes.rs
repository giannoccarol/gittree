//! Changes of the working tree and the commit composer.

use gittree_core::Result;
use gittree_core::git::{
    ChangedFile, CommitOptions, Identity, IdentityScope, Repository, WorkingTree,
};
use gittree_services::ai::AiText;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, DragMoveEvent, Entity, Focusable, FontWeight, SharedString,
    UniformListScrollHandle, Window, div, px, relative, uniform_list,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};
use std::path::PathBuf;

use crate::assets::icon;
use crate::i18n::{language, t};
use crate::preferences::{CommitChoices, Preferences, WorkspaceMode};
use crate::services::Services;
use crate::session::{Session, SessionEvent, Target};
use crate::theme::{ActivePalette, FONT_BUTTON, Height, Palette, RADIUS, mono};
use crate::tr;
use crate::ui::{
    Check, Disableable, Form, GRIP_CENTER, Grip, Question, Tone, Translated, badge, eyebrow, grip,
    hint, icon_button, list_row, outline, panel, pill, primary, selectable, small_icon_button,
    small_pill, toast, toast_error, with_height,
};
use crate::work::Work;

const ROW: f32 = 38.;

/// The longest values that Git identities and summaries may have.
const MAX_SUMMARY: usize = 200;
const MAX_NAME: usize = 200;
const MAX_EMAIL: usize = 254;

/// What the AI can be asked for, both at once if one wants.
#[derive(Clone, Copy, PartialEq)]
enum Request {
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
    /// The height somebody gave to the description by dragging its corner.
    body_height: Option<f32>,
    choices: CommitChoices,
    identity: Option<Identity>,
    identity_error: Option<String>,
    explanation: Option<AiText>,
    writing: bool,
    explaining: bool,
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
        let input = |key: &'static str, max: usize, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .translated(key, window, cx)
                    .validate(move |text, _| text.chars().count() <= max)
            })
        };
        let summary = input("changes.summaryPlaceholder", MAX_SUMMARY, window, cx);
        let author_name = input("changes.authorName", MAX_NAME, window, cx);
        let author_email = input("changes.authorEmail", MAX_EMAIL, window, cx);
        for state in [&author_name, &author_email] {
            cx.subscribe(state, |this: &mut Self, _, event, cx| {
                if let InputEvent::Change = event {
                    this.save_draft(cx);
                }
            })
            .detach();
        }
        let body = cx.new(|cx| {
            TextareaState::new(window, cx).translated("changes.bodyPlaceholder", window, cx)
        });
        cx.subscribe_in(
            &summary,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                InputEvent::Change => this.save_draft(cx),
                InputEvent::PressEnter { .. } => this.commit(window, cx),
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
            author_name,
            author_email,
            body_height: None,
            choices: CommitChoices::default(),
            identity: None,
            identity_error: None,
            explanation: None,
            writing: false,
            explaining: false,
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
        (self.writing, self.explaining, self.committing) = (false, false, false);
        self.draft_of = self.session.read(cx).path().map(ToOwned::to_owned);
        let draft = self.draft_of.as_ref();
        let draft = draft.map(|path| Preferences::get(cx).repository(path));
        let draft = draft.unwrap_or_default();
        self.choices = draft.commit_choices;
        for (state, value) in [
            (&self.author_name, &self.choices.author_name),
            (&self.author_email, &self.choices.author_email),
        ] {
            let value = value.clone();
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        let (summary, body) = draft.commit_draft.unwrap_or_default();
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
        self.choices.author_name = self.author_name.read(cx).value().to_string();
        self.choices.author_email = self.author_email.read(cx).value().to_string();
        if let Some(path) = self.draft_of.clone() {
            let saved = Preferences::get(cx).repository(&path);
            if saved.commit_draft != draft || saved.commit_choices != self.choices {
                let choices = self.choices.clone();
                Preferences::update_repository(&path, cx, |repository| {
                    repository.commit_draft = draft;
                    repository.commit_choices = choices;
                });
            }
        }
        cx.notify();
    }

    /// The commit is signed as Git is set up, until somebody chooses.
    fn signs(&self) -> bool {
        let by_default = self.identity.as_ref();
        let by_default = by_default.is_some_and(|it| it.signing.enabled_by_default);
        self.choices.sign.unwrap_or(by_default)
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
                        this.identity = Some(identity);
                        this.identity_error = None;
                    }
                    Err(error) => this.identity_error = Some(crate::format::error_text(&error)),
                }
                cx.notify();
            },
        );
    }

    /// Asks who writes the commits, and goes on with the one it was asked for.
    fn edit_identity(&mut self, then_commit: bool, window: &mut Window, cx: &mut Context<Self>) {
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
                        let (name, email) = (values.text("name"), values.text("email"));
                        repository.set_identity(&name, &email, scope)?;
                        repository.identity()
                    };
                    session.git(window, cx, job, move |_, identity, window, cx| {
                        // After the session, which the commit reads.
                        window.defer(cx, move |window, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.identity = Some(identity);
                                this.identity_error = None;
                                if then_commit {
                                    this.commit(window, cx);
                                }
                                cx.notify();
                            });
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
        let this = cx.weak_entity();
        self.session.update(cx, |session, cx| {
            let Some(snapshot) = session.worktree.as_ref().map(|tree| tree.snapshot.clone()) else {
                return;
            };
            let job = move |repository: &Repository| job(repository, &snapshot);
            session.git(window, cx, job, move |session, tree, window, cx| {
                // The open file shows what will be committed of it, if anything.
                let selected = this.read_with(cx, |this, _| this.selected.clone());
                if let Ok(Some((path, _))) = selected {
                    let file = tree.files.iter().find(|file| file.path == path);
                    let target = match file.map(ChangedFile::staged) {
                        Some(staged) => Target::WorkingFile { path, staged },
                        None => Target::Nothing,
                    };
                    session.inspect(target, cx);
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

    fn submodule_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        h_flex()
            .flex_none()
            .gap(px(8.))
            .px(px(16.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.border_subtle)
            .bg(p.surface_secondary)
            .text_size(px(11.))
            .text_color(p.text_secondary)
            .child(icon("package").size(px(14.)).text_color(p.text_link))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(t("changes.submodulesDetected")),
            )
            .child(
                small_pill("init-submodules", t("changes.submodulesInit"))
                    .on_click(cx.listener(|this, _, window, cx| this.submodules(true, window, cx))),
            )
            .child(
                small_pill("update-submodules", t("changes.submodulesUpdate")).on_click(
                    cx.listener(|this, _, window, cx| this.submodules(false, window, cx)),
                ),
            )
    }

    /// Nothing to commit, or not known yet.
    fn nothing_changed(&self, cx: &App) -> bool {
        let tree = self.session.read(cx).worktree.as_ref();
        tree.is_none_or(|tree| tree.files.is_empty())
    }

    fn can_commit(&self, cx: &App) -> bool {
        let session = self.session.read(cx);
        let staged = session
            .worktree
            .as_ref()
            .is_some_and(|tree| tree.staged().next().is_some());
        !self.committing && (staged || self.choices.amend)
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_commit(cx) {
            return;
        }
        if self.summary.read(cx).value().trim().is_empty() {
            let summary = self.summary.clone();
            return summary.update(cx, |state, cx| state.focus(window, cx));
        }
        // One that is not known yet is checked by the commit itself.
        if (self.identity.as_ref()).is_some_and(|identity| !identity.is_configured()) {
            return self.edit_identity(true, window, cx);
        }
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        let (summary, body) = self.message(cx);
        let author = self.choices.other_author.then(|| {
            let value = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
            (value(&self.author_name), value(&self.author_email))
        });
        let (amend, signoff) = (self.choices.amend, self.choices.signoff);
        // Only a choice of the user overrides the configuration.
        let by_default = (self.identity.as_ref()).is_some_and(|it| it.signing.enabled_by_default);
        let sign = self.choices.sign.filter(|sign| *sign != by_default);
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
                    Preferences::update_repository(&path, cx, |it| {
                        it.commit_draft = None;
                        it.commit_choices.amend = false;
                    });
                    Preferences::update(cx, |preferences| preferences.onboarding.commit = true);
                    toast(Tone::Success, t("changes.commitCreated"), window, cx);
                    if same {
                        this.choices.amend = false;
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
        self.ask_ai(Request::Message, window, cx, |this, text, window, cx| {
            this.set_message(text.title, text.body, window, cx);
            this.save_draft(cx);
            toast(Tone::Success, t("changes.aiGenerated"), window, cx);
        });
    }

    fn explain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_ai(
            Request::Explanation,
            window,
            cx,
            |this, text, window, cx| {
                this.explanation = Some(text);
                toast(Tone::Success, t("changes.aiExplained"), window, cx);
            },
        );
    }

    fn asking(&mut self, request: Request) -> &mut bool {
        match request {
            Request::Message => &mut self.writing,
            Request::Explanation => &mut self.explaining,
        }
    }

    fn ask_ai(
        &mut self,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, AiText, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        if std::mem::replace(self.asking(request), true) {
            return;
        }
        cx.notify();
        let ai = Services::get(cx).ai.clone();
        let path = repository.path().to_path_buf();
        let job = move || match request {
            Request::Message => ai.commit_message(&repository, "", language()),
            Request::Explanation => ai.explain_changes(&repository, language()),
        };
        cx.work(window, job, move |this, result, window, cx| {
            if this.draft_of.as_ref() != Some(&path) {
                return;
            }
            *this.asking(request) = false;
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
            h_flex()
                .size_full()
                .min_h(px(80.))
                .justify_center()
                .text_size(px(12.))
                .text_color(cx.palette().text_tertiary)
                .child(t(empty))
                .into_any_element()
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
                    .bg(p.surface_secondary)
                    .text_color(p.text_link)
                    .font_family(mono(cx))
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(file_status(file, staged).to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(FONT_BUTTON)
                    .font_weight(FontWeight::SEMIBOLD)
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
                let button = row_button(("discard", index), "trash", t("changes.discardFile"))
                    .size(px(26.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.discard(vec![discarded.clone()], window, cx);
                    }));
                this.child(throwing_away(button, true, cx))
            })
            .child(
                row_button(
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
                .child(if count == 0 {
                    small_pill("discard-all", t("changes.discardAll"))
                        .icon(icon("trash"))
                        .disabled(true)
                        .into_any_element()
                } else {
                    let button = small_pill("discard-all", t("changes.discardAll"))
                        .icon(icon("trash"))
                        .h(px(26.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.discard(this.paths(false, cx), window, cx);
                        }));
                    throwing_away(button, false, cx).into_any_element()
                })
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
    ) -> Check {
        let this = cx.weak_entity();
        Check::new(id, t(key), checked, move |checked, _, cx| {
            let _ = this.update(cx, |this, cx| {
                set(this, checked);
                this.save_draft(cx);
            });
        })
        .disabled(disabled)
    }

    fn explanation(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = *cx.palette();
        let text = self.explanation.clone()?;
        let title: SharedString = text.title.into();
        Some(
            v_flex()
                .p(px(12.))
                .gap(px(8.))
                .rounded(RADIUS)
                .border_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(
                            icon("sparkle")
                                .size(px(13.))
                                .flex_none()
                                .text_color(p.text_link),
                        )
                        .child(
                            div()
                                .id("explanation-title")
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .tooltip(hint(title.clone()))
                                .child(title),
                        )
                        .child(
                            icon_button("close-explanation", "x", t("changes.aiExplainClose"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.explanation = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .id("explanation")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .child(
                            selectable(text.body)
                                .text_size(px(12.))
                                .line_height(relative(1.55))
                                .text_color(p.text_secondary),
                        ),
                ),
        )
    }

    fn description(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let room = window.viewport_size().height.as_f32();
        let focused = self.body.focus_handle(cx).is_focused(window);
        div()
            .relative()
            .font_family(FONT_BUTTON)
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Grip>, _, cx| {
                    if event.drag(cx).0 == "stretch-description" {
                        let height = event.event.position.y - event.bounds.top();
                        let height = body_height(Some(height.as_f32() + GRIP_CENTER), room);
                        this.body_height = Some(height);
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .px(px(2.))
                    .rounded(RADIUS)
                    .border_1()
                    .border_color(field_border(focused, &p))
                    .bg(p.surface_input)
                    .child(
                        Textarea::new(&self.body)
                            .appearance(false)
                            .h(px(body_height(self.body_height, room) - 2.))
                            .text_size(px(13.)),
                    ),
            )
            .when(focused, |this| this.child(outline(RADIUS, cx)))
            .child(grip("stretch-description", false, cx))
    }

    fn composer(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let agents = agents_enabled(cx);
        let nothing = self.nothing_changed(cx);
        let signing = self.identity.as_ref().map(|identity| &identity.signing);
        let can_sign = signing.is_some_and(gittree_core::git::Signing::available);
        let by_default = signing.is_some_and(|signing| signing.enabled_by_default);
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
            let focused = state.focus_handle(cx).is_focused(window);
            div()
                .relative()
                .font_family(FONT_BUTTON)
                .child(
                    with_height(Input::new(state), 35.)
                        .px(px(12.))
                        .text_size(px(13.))
                        .rounded(RADIUS)
                        .focus_bordered(false)
                        .border_color(field_border(focused, &p))
                        .bg(p.surface_input),
                )
                .when(focused, |this| this.child(outline(RADIUS, cx)))
        };
        let summary = input(&self.summary);
        let authors = self.choices.other_author.then(|| {
            h_flex()
                .gap(px(16.))
                .child(input(&self.author_name).flex_1())
                .child(input(&self.author_email).flex_1())
        });
        v_flex()
            .flex_none()
            .px(px(16.))
            .py(px(12.))
            .gap(px(8.))
            .border_t_1()
            .border_color(p.border_default)
            .bg(p.surface_primary)
            .shadow(p.shadow(Height::Low))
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
                                    .line_height(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t("changes.composerTitle")),
                            ),
                    )
                    .when(agents, |this| {
                        let write = t(match self.writing {
                            true => "changes.aiGenerating",
                            false => "changes.aiGenerate",
                        });
                        let explain = t(match self.explaining {
                            true => "changes.aiExplaining",
                            false => "changes.aiExplain",
                        });
                        this.child(
                            quiet_pill("ai-commit", write)
                                .icon(icon("sparkle"))
                                .loading(self.writing)
                                .disabled(nothing || self.writing)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.generate(window, cx)),
                                ),
                        )
                        .child(
                            quiet_pill("ai-explain", explain)
                                .icon(icon("sparkle"))
                                .loading(self.explaining)
                                .disabled(nothing || self.explaining)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.explain(window, cx)),
                                ),
                        )
                    })
                    .child(
                        quiet_pill("identity", t("changes.identity"))
                            .icon(icon("identification-card"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit_identity(false, window, cx);
                            })),
                    ),
            )
            .children(self.explanation(cx))
            .child(summary)
            .child(self.description(window, cx))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x(px(16.))
                    .gap_y(px(4.))
                    .line_height(px(16.))
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .child(self.check(
                        "amend",
                        "changes.amend",
                        self.choices.amend,
                        false,
                        cx,
                        |this, on| {
                            this.choices.amend = on;
                        },
                    ))
                    .child(self.check(
                        "signoff",
                        "changes.signoff",
                        self.choices.signoff,
                        false,
                        cx,
                        |this, on| {
                            this.choices.signoff = on;
                        },
                    ))
                    .child(
                        self.check(
                            "sign",
                            "changes.signing",
                            self.signs(),
                            !can_sign && !self.signs() && !by_default,
                            cx,
                            |this, on| {
                                this.choices.sign = Some(on);
                            },
                        )
                        .help(sign_help),
                    )
                    .child(self.check(
                        "other-author",
                        "changes.overrideAuthor",
                        self.choices.other_author,
                        false,
                        cx,
                        |this, on| this.choices.other_author = on,
                    )),
            )
            .children(authors)
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(relative(1.45))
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

fn field_border(focused: bool, p: &Palette) -> gpui::Hsla {
    match focused {
        true => p.border_focus,
        false => p.border_default,
    }
}

/// Lower than the others, on the color of the panels around the lists.
fn quiet_pill(id: &'static str, label: SharedString) -> Button {
    pill(id, label).secondary().h(px(30.)).px(px(12.))
}

/// Round button at the end of the row of a file.
fn row_button(id: (&'static str, usize), name: &'static str, label: SharedString) -> Button {
    small_icon_button(id, name, label).size(px(28.))
}

fn agents_enabled(cx: &App) -> bool {
    Services::get(cx).agents.settings().agents_enabled
}

/// The height of the description: what somebody gave it, within the limits of
/// a window this high.
fn body_height(wanted: Option<f32>, window: f32) -> f32 {
    let (low, high) = if window <= 720. {
        (36., 60.)
    } else {
        (58., 130.)
    };
    wanted.unwrap_or(50.).clamp(low, high)
}

/// Turns red under the pointer, border included, which a button cannot do.
fn throwing_away(button: Button, in_row: bool, cx: &App) -> impl IntoElement {
    let p = *cx.palette();
    let (color, back, border, hovered) = if in_row {
        (
            p.text_tertiary,
            p.surface_secondary,
            p.border_subtle,
            p.error_soft,
        )
    } else {
        (
            p.text_secondary,
            p.surface_primary,
            p.border_default,
            p.surface_hover,
        )
    };
    let style = ButtonCustomVariant::new(cx)
        .foreground(color)
        .hover_foreground(p.error_text)
        .hover(hovered)
        .active(hovered);
    div()
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(back)
        .hover(move |style| style.border_color(p.error))
        .child(button.custom(style).border_0())
}

/// Letter of the change of a file.
fn file_status(file: &ChangedFile, staged: bool) -> char {
    if file.conflicted {
        return '!';
    }
    if file.untracked() {
        return '?';
    }
    match if staged { file.index } else { file.worktree } {
        ' ' | '.' => 'M',
        code => code,
    }
}

impl Render for Changes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // It was about changes that are gone.
        if self.nothing_changed(cx) || !agents_enabled(cx) {
            self.explanation = None;
        }
        let session = self.session.read(cx);
        let submodules = session
            .worktree
            .as_ref()
            .is_some_and(|tree| !tree.submodules.is_empty());
        let p = *cx.palette();
        let lists = v_flex()
            .flex_1()
            .min_h_0()
            .p(px(12.))
            .gap(px(12.))
            .bg(p.surface_secondary)
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(120.))
                    .items_stretch()
                    .gap(px(12.))
                    .child(self.section(false, cx))
                    .child(self.section(true, cx)),
            );
        v_flex()
            .size_full()
            .when(submodules, |this| this.child(self.submodule_bar(cx)))
            .child(lists)
            .child(self.composer(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::body_height;

    #[test]
    fn the_description_stretches_within_its_window() {
        assert_eq!(body_height(None, 900.), 58.);
        assert_eq!(body_height(Some(20.), 900.), 58.);
        assert_eq!(body_height(Some(99.), 900.), 99.);
        assert_eq!(body_height(Some(400.), 900.), 130.);
        assert_eq!(body_height(None, 700.), 50.);
        assert_eq!(body_height(Some(99.), 720.), 60.);
    }
}
