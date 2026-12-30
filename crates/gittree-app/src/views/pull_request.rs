//! A pull request in the inspector: changes, discussions and the review.

use gittree_core::git::{PullRequestSource, Repository};
use gittree_services::hosting::{
    Checks, FileStatus, InlineComment, Mergeability, PullRequest, PullRequestDetail,
    PullRequestFile, ReviewDraft, ReviewEvent, ReviewReply, ReviewThread, Verdict,
};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, SharedString, Task, Window, div, px,
};
use gpui_component::input::{InputEvent, TextareaState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};
use std::time::Duration;

use super::diff_view::{DiffEvent, DiffView, line_counts};
use super::pull_requests::{Hosted, state_badge};
use crate::assets::icon;
use crate::diff::{DiffFile, FileState, parse_patch};
use crate::format::error_text;
use crate::i18n::t;
use crate::services::Services;
use crate::session::Session;
use crate::theme::{ActivePalette, RADIUS};
use crate::tr;
use crate::ui::{
    Disableable, Form, Question, Tone, Translated, badge, chip, code, corners, empty_state,
    field_dropdown, loading, primary, small_icon_button, small_pill, stretching, text_area, toast,
    toast_error,
};
use crate::work::Work;

pub struct PullRequestView {
    session: Entity<Session>,
    hosted: Hosted,
    summary: PullRequest,
    detail: Option<PullRequestDetail>,
    error: Option<SharedString>,
    /// Pages of files already read.
    file_pages: u32,
    file: usize,
    diff: Entity<DiffView>,
    draft: ReviewDraft,
    /// The pull request has new commits since the draft was started.
    stale: bool,
    body: Entity<TextareaState>,
    /// The draft has something that is not saved yet.
    unsaved: bool,
    saving: bool,
    typing: Option<Task<()>>,
    busy: bool,
}

impl PullRequestView {
    pub fn new(
        hosted: Hosted,
        summary: PullRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let body = cx.new(|cx| {
            TextareaState::new(window, cx).translated("pullRequests.reviewPlaceholder", window, cx)
        });
        cx.subscribe_in(&body, window, |this: &mut Self, body, event, window, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            this.draft.body = body.read(cx).value().to_string();
            this.unsaved = true;
            this.typing = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let _ = this.update_in(cx, |this, window, cx| this.save(window, cx));
            }));
        })
        .detach();
        let diff = cx.new(|cx| {
            let mut diff = DiffView::new(cx);
            diff.comments = true;
            diff.bare = true;
            diff
        });
        cx.subscribe_in(&diff, window, |this: &mut Self, _, event, window, cx| {
            if let DiffEvent::Comment { path, line, old } = event {
                this.comment(path.clone(), *line, *old, window, cx);
            }
        })
        .detach();
        // What was typed in the last moments is saved too.
        cx.on_release(|this, cx| {
            if this.unsaved && this.can_save() {
                let hosting = Services::get(cx).hosting.clone();
                let (hosted, draft) = (this.hosted.clone(), this.draft.clone());
                let number = this.summary.number;
                std::thread::spawn(move || hosting.save_draft(&hosted.repository, number, &draft));
            }
        })
        .detach();
        let mut this = Self {
            session: Session::global(cx),
            hosted,
            summary,
            detail: None,
            error: None,
            file_pages: 1,
            file: 0,
            diff,
            draft: ReviewDraft::default(),
            stale: false,
            body,
            unsaved: false,
            saving: false,
            typing: None,
            busy: false,
        };
        this.load(window, cx);
        this
    }

    pub fn title(&self) -> SharedString {
        format!("#{} {}", self.summary.number, self.summary.title).into()
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hosting = Services::get(cx).hosting.clone();
        let (repository, number) = (self.hosted.repository.clone(), self.summary.number);
        let job = move || {
            let detail = hosting.pull_request(&repository, number)?;
            let draft = hosting.draft(&repository, number, &detail.summary.head)?;
            Ok((detail, draft))
        };
        cx.work(
            window,
            job,
            |this, read: gittree_core::Result<_>, window, cx| {
                match read {
                    Ok((detail, saved)) => {
                        let head = detail.summary.head.clone();
                        let new = ReviewDraft {
                            head,
                            ..ReviewDraft::default()
                        };
                        let (draft, stale) =
                            saved.map_or((new, false), |saved| (saved.draft, saved.stale));
                        let text = draft.body.clone();
                        this.body
                            .update(cx, |body, cx| body.set_value(text, window, cx));
                        this.draft = draft;
                        this.stale = stale;
                        this.unsaved = false;
                        this.summary = detail.summary.clone();
                        this.detail = Some(detail);
                        this.file_pages = 1;
                        this.show_file(0, cx);
                    }
                    Err(error) => this.error = Some(error_text(&error).into()),
                }
                cx.notify();
            },
        );
    }

    fn show_file(&mut self, index: usize, cx: &mut Context<Self>) {
        self.file = index;
        let file = self
            .detail
            .as_ref()
            .and_then(|detail| detail.files.items.get(index));
        let shown = file.and_then(diff_file);
        self.diff.update(cx, |diff, cx| match shown {
            Some(file) => diff.show_files(vec![file], cx),
            None => diff.show_message("file", t("pullRequests.binaryOrLarge"), cx),
        });
        cx.notify();
    }

    fn more_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hosting = Services::get(cx).hosting.clone();
        let (repository, number) = (self.hosted.repository.clone(), self.summary.number);
        let page = self.file_pages + 1;
        self.busy = true;
        cx.notify();
        let job = move || hosting.pull_request_files(&repository, number, page);
        cx.work(window, job, move |this, files, window, cx| {
            this.busy = false;
            match (files, &mut this.detail) {
                (Ok(files), Some(detail)) => {
                    detail.files.items.extend(files.items);
                    detail.files.has_more = files.has_more;
                    this.file_pages = page;
                }
                (Err(error), _) => toast_error(&error, window, cx),
                _ => {}
            }
            cx.notify();
        });
    }

    // --- The draft of the review -------------------------------------------------

    fn can_save(&self) -> bool {
        self.detail.is_some() && !self.draft.head.is_empty()
    }

    /// Saves the draft. One at a time, so an older one never comes last.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unsaved = true;
        if self.saving || !self.can_save() {
            return;
        }
        self.saving = true;
        self.unsaved = false;
        let hosting = Services::get(cx).hosting.clone();
        let (repository, number) = (self.hosted.repository.clone(), self.summary.number);
        let draft = self.draft.clone();
        let job = move || hosting.save_draft(&repository, number, &draft);
        cx.work(window, job, |this, saved, window, cx| {
            this.saving = false;
            if let Err(error) = saved {
                toast_error(&error, window, cx);
            }
            if this.unsaved {
                this.save(window, cx);
            }
        });
    }

    fn ask_comment(
        &self,
        place: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        add: impl FnOnce(&mut Self, String) + 'static,
    ) {
        let this = cx.weak_entity();
        Form::new(t("pullRequests.inlineTitle"))
            .note(place)
            .area("body", t("pullRequests.comment"), "")
            .action(t("pullRequests.saveDraft"))
            .open(window, cx, move |values, window, cx| {
                let body = values.text("body");
                if body.is_empty() {
                    return;
                }
                let _ = this.update(cx, |this, cx| {
                    add(this, body);
                    this.save(window, cx);
                    toast(Tone::Success, t("pullRequests.draftSaved"), window, cx);
                    cx.notify();
                });
            });
    }

    fn comment(
        &mut self,
        path: String,
        line: u64,
        old: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_comment(format!("{path}:{line}"), window, cx, move |this, body| {
            let comment = InlineComment {
                path,
                line,
                on_old_version: old,
                body,
            };
            this.draft.inline_comments.push(comment);
        });
    }

    fn reply(&mut self, thread: &ReviewThread, window: &mut Window, cx: &mut Context<Self>) {
        let (thread_id, comment_id) = (thread.id.clone(), thread.comment_id);
        let place = place_of(thread).unwrap_or_else(|| t("pullRequests.reply").to_string());
        self.ask_comment(place, window, cx, move |this, body| {
            this.draft.replies.push(ReviewReply {
                thread_id,
                comment_id,
                body,
            });
        });
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hosting = Services::get(cx).hosting.clone();
        let (repository, number) = (self.hosted.repository.clone(), self.summary.number);
        let mut draft = self.draft.clone();
        self.busy = true;
        self.typing = None;
        self.unsaved = false;
        cx.notify();
        let job = move || {
            let sent = hosting.submit_review(&repository, number, &mut draft);
            (draft, sent)
        };
        cx.work(window, job, |this, (draft, sent), window, cx| {
            this.busy = false;
            match sent {
                Ok(()) => {
                    toast(Tone::Success, t("pullRequests.reviewSubmitted"), window, cx);
                    this.load(window, cx);
                }
                // Only what was not sent is left.
                Err(error) => {
                    toast_error(&error, window, cx);
                    let text = draft.body.clone();
                    this.draft = draft;
                    this.body
                        .update(cx, |body, cx| body.set_value(text, window, cx));
                }
            }
            cx.notify();
        });
    }

    fn resolve(&mut self, thread: &ReviewThread, window: &mut Window, cx: &mut Context<Self>) {
        let hosting = Services::get(cx).hosting.clone();
        let (repository, number) = (self.hosted.repository.clone(), self.summary.number);
        let (id, resolved) = (thread.id.clone(), !thread.resolved);
        let changed = id.clone();
        self.busy = true;
        cx.notify();
        let job = move || hosting.resolve_thread(&repository, number, &id, resolved);
        cx.work(window, job, move |this, done, window, cx| {
            this.busy = false;
            match (done, &mut this.detail) {
                (Ok(()), Some(detail)) => {
                    let thread = detail
                        .threads
                        .iter_mut()
                        .find(|thread| thread.id == changed);
                    if let Some(thread) = thread {
                        thread.resolved = resolved;
                    }
                }
                (Err(error), _) => toast_error(&error, window, cx),
                _ => {}
            }
            cx.notify();
        });
    }

    fn checkout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (provider, remote) = (self.hosted.repository.provider, self.hosted.remote.clone());
        let pull = self.summary.clone();
        let request =
            move |remote: &str, pull: &PullRequest, repository: &Repository, run: bool| {
                let source = PullRequestSource {
                    provider,
                    remote,
                    number: pull.number,
                    source_branch: &pull.source,
                    local_branch: None,
                    head: Some(&pull.head),
                };
                let plan = repository.preview_pull_request_checkout(&source)?;
                // When it is not possible, the checkout itself explains why.
                if run || !plan.allowed() {
                    return repository.checkout_pull_request(&source).map(|_| None);
                }
                Ok(Some(plan))
            };
        self.session.update(cx, |session, cx| {
            let preview = {
                let (remote, pull) = (remote.clone(), pull.clone());
                move |repository: &Repository| request(&remote, &pull, repository, false)
            };
            session.git(window, cx, preview, move |_, plan, window, cx| {
                let Some(plan) = plan else { return };
                let session = cx.entity();
                Question {
                    title: t("pullRequests.checkoutTitle"),
                    message: tr!(
                        "pullRequests.checkoutPreview",
                        source = pull.source,
                        branch = plan.local_branch
                    ),
                    action: t("common.continue"),
                    danger: true,
                }
                .ask(window, cx, move |window, cx| {
                    session.update(cx, |session, cx| {
                        let checkout = move |repository: &Repository| {
                            request(&remote, &pull, repository, true)
                        };
                        // Without a message: the name of the branch says enough.
                        session.git(window, cx, checkout, |session, _, window, cx| {
                            session.refresh(None, window, cx);
                        });
                    });
                });
            });
        });
    }

    // --- Drawing --------------------------------------------------------------------

    fn overview(&self, detail: &PullRequestDetail, cx: &mut Context<Self>) -> Div {
        let pull = &detail.summary;
        let conflicts = detail.mergeability == Mergeability::Conflicts;
        // Only what needs attention has a color.
        let checks = match pull.checks {
            Checks::Unknown | Checks::Passed => None,
            Checks::Running => Some(Tone::Info),
            Checks::Failed => Some(Tone::Error),
        };
        let count = detail.checks.len();
        let route = tr!(
            "pullRequests.branchRoute",
            source = pull.source,
            target = pull.target
        );
        let (mergeable, tone) = match detail.mergeability {
            Mergeability::Ready => ("pullRequests.mergeReady", None),
            Mergeability::Blocked | Mergeability::Conflicts => {
                ("pullRequests.mergeBlocked", Some(Tone::Warning))
            }
            Mergeability::Unknown => ("pullRequests.mergeUnknown", None),
        };
        let p = *cx.palette();
        let fact = |text: SharedString, tone: Option<Tone>| match tone {
            Some(tone) => badge(text, tone, cx),
            None => badge(text, Tone::Neutral, cx)
                .bg(gpui::transparent_black())
                .text_color(p.text_primary),
        };
        let reviewers = detail.reviewers.iter().map(|reviewer| {
            let (name, tone) = match reviewer.verdict {
                Verdict::Requested => ("clock", Tone::Neutral),
                Verdict::Commented => ("chat-circle", Tone::Info),
                Verdict::Approved => ("check-circle", Tone::Success),
                Verdict::ChangesRequested => ("x-circle", Tone::Error),
            };
            badge("", tone, cx)
                .flex()
                .items_center()
                .gap(px(4.))
                .child(icon(name).size(px(12.)))
                .child(reviewer.login.clone())
        });
        let url = self.hosted.repository.pull_request_url(pull.number);
        section(cx)
            .child(
                section_title(pull.title.clone())
                    .text_size(px(14.))
                    .line_height(px(20.3)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(state_badge(
                        self.hosted.repository.provider,
                        pull,
                        conflicts,
                        cx,
                    ))
                    .child(
                        badge(route, Tone::Neutral, cx)
                            .max_w_full()
                            .bg(p.primary_soft)
                            .text_color(p.text_link),
                    )
                    .child(fact(t(mergeable), tone))
                    .child(fact(tr!("pullRequests.checksCount", count = count), checks)),
            )
            .when(!detail.reviewers.is_empty(), |this| {
                this.child(h_flex().flex_wrap().gap(px(8.)).children(reviewers))
            })
            .child(
                v_flex()
                    .gap(px(8.))
                    .when(detail.capabilities.checkout, |this| {
                        this.child(
                            small_pill("checkout-source", t("pullRequests.checkoutSource"))
                                .w_full()
                                .icon(icon("git-branch"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.checkout(window, cx);
                                })),
                        )
                    })
                    .child(
                        small_pill("open-pull-request", t("pullRequests.openInBrowser"))
                            .w_full()
                            .icon(icon("arrow-square-out"))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
            )
    }

    fn files(&self, detail: &PullRequestDetail, cx: &mut Context<Self>) -> Div {
        let p = *cx.palette();
        let files = &detail.files;
        let count = match files.has_more {
            true => format!("{}+", files.items.len()),
            false => files.items.len().to_string(),
        };
        let chips = files.items.iter().enumerate().map(|(index, file)| {
            let active = index == self.file;
            let path = file.path.clone();
            chip(("pull-request-file", index), path.clone(), active, cx)
                .max_w_full()
                .tooltip(path)
                .on_click(cx.listener(move |this, _, _, cx| this.show_file(index, cx)))
        });
        let shown = self.diff.read(cx).files.first();
        #[expect(clippy::cast_precision_loss, reason = "a number of rows")]
        let height = shown.map_or(110., |file| (file.rows.len() as f32 * 22.).min(320.));
        let header = files.items.get(self.file).map(|file| {
            h_flex()
                .h(px(38.))
                .px(px(12.))
                .gap(px(8.))
                .border_b_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .child(
                    code(file.path.clone(), cx)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.)),
                )
                .children(shown.map(|file| line_counts(file.additions, file.deletions, cx)))
        });
        section(cx)
            .child(section_title(tr!("pullRequests.filesCount", count = count)))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(chips)
                    .when(files.has_more, |this| {
                        this.child(
                            chip("more-files", t("details.showMore"), false, cx)
                                .loading(self.busy)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.more_files(window, cx);
                                })),
                        )
                    }),
            )
            .when(!files.items.is_empty(), |this| {
                this.child(
                    v_flex()
                        .relative()
                        .rounded(RADIUS)
                        .border_1()
                        .border_color(p.border_subtle)
                        .bg(p.surface_primary)
                        .children(header)
                        .child(div().h(px(height)).child(self.diff.clone()))
                        .child(corners(RADIUS, p.surface_secondary)),
                )
            })
    }

    fn threads(&self, detail: &PullRequestDetail, cx: &mut Context<Self>) -> Div {
        let p = *cx.palette();
        let count = detail.threads.len();
        let threads = detail.threads.iter().enumerate().map(|(index, thread)| {
            let comments = thread.comments.iter().map(|comment| {
                v_flex()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .text_size(px(11.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(comment.author.clone()),
                            )
                            .child(
                                // Only the day of an ISO 8601 date.
                                div()
                                    .text_color(p.text_tertiary)
                                    .child(comment.created_at.chars().take(10).collect::<String>()),
                            ),
                    )
                    .child(div().line_height(px(18.85)).child(comment.body.clone()))
            });
            let (answered, settled) = (thread.clone(), thread.clone());
            v_flex()
                .p(px(12.))
                .gap(px(8.))
                .rounded(RADIUS)
                .border_1()
                .border_color(p.border_subtle)
                .bg(p.surface_primary)
                .children(place_of(thread).map(|place| {
                    code(place, cx)
                        .text_size(px(11.))
                        .truncate()
                        .text_color(p.text_link)
                }))
                .children(comments.collect::<Vec<_>>())
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(8.))
                        .when(!thread.system, |this| {
                            this.child(
                                small_pill(("reply", index), t("pullRequests.reply")).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.reply(&answered, window, cx);
                                    }),
                                ),
                            )
                        })
                        .when(thread.resolvable, |this| {
                            let key = match thread.resolved {
                                true => "pullRequests.reopen",
                                false => "pullRequests.resolve",
                            };
                            this.child(
                                small_pill(("resolve", index), t(key))
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.resolve(&settled, window, cx);
                                    })),
                            )
                        }),
                )
        });
        let title = tr!("pullRequests.discussionsCount", count = count);
        section(cx)
            .child(section_title(title))
            .children(threads.collect::<Vec<_>>())
    }

    fn composer(
        &self,
        detail: &PullRequestDetail,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = *cx.palette();
        let requests = detail.capabilities.request_changes;
        let in_browser = t("pullRequests.gitlabRequestChanges");
        let events = vec![
            (ReviewEvent::Comment, t("pullRequests.comment"), None),
            (ReviewEvent::Approve, t("pullRequests.approve"), None),
            (
                ReviewEvent::RequestChanges,
                t("pullRequests.requestChanges"),
                (!requests).then(|| in_browser.clone()),
            ),
        ];
        let event = match self.draft.event {
            ReviewEvent::RequestChanges if !requests => ReviewEvent::Comment,
            event => event,
        };
        let repository = &self.hosted.repository;
        let url = repository.pull_request_url(detail.summary.number);
        let this = cx.weak_entity();
        let chosen = move |event, window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                this.draft.event = event;
                this.save(window, cx);
                cx.notify();
            });
        };
        let shape = (38., RADIUS, 13.);
        let choose = field_dropdown("review-event", shape, events, &event, chosen, cx);
        let choose = choose.into_any_element();
        let pending = |id: (&'static str, usize), place: String, body: &str| {
            let (kind, index) = id;
            h_flex()
                .gap(px(8.))
                .text_size(px(11.))
                .child(
                    code(place, cx)
                        .flex_none()
                        .max_w(px(160.))
                        .truncate()
                        .text_size(px(11.)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(body.replace('\n', " ")),
                )
                .child(
                    small_icon_button(id, "x", t("common.remove")).on_click(cx.listener(
                        move |this, _, window, cx| {
                            if kind == "pending-reply" {
                                this.draft.replies.remove(index);
                            } else {
                                this.draft.inline_comments.remove(index);
                            }
                            this.save(window, cx);
                            cx.notify();
                        },
                    )),
                )
        };
        let comments = self
            .draft
            .inline_comments
            .iter()
            .enumerate()
            .map(|(index, comment)| {
                pending(
                    ("pending-comment", index),
                    format!("{}:{}", comment.path, comment.line),
                    &comment.body,
                )
            });
        let replies = self.draft.replies.iter().enumerate().map(|(index, reply)| {
            let thread = detail
                .threads
                .iter()
                .find(|thread| thread.id == reply.thread_id);
            let place = thread.and_then(place_of);
            let place = place.unwrap_or_else(|| t("pullRequests.reply").to_string());
            pending(("pending-reply", index), place, &reply.body)
        });
        let pending: Vec<_> = comments.chain(replies).collect();
        let count = self.draft.inline_comments.len();
        section(cx)
            .child(section_title(t("pullRequests.review")))
            .child(stretching(
                "stretch-review",
                90.,
                window,
                cx,
                |height, window, cx| {
                    let line = cx.palette().border_focus;
                    div().child(
                        text_area(&self.body, height, Some(line), window, cx)
                            .aria_label(t("pullRequests.reviewPlaceholder"))
                            .rounded(RADIUS)
                            .text_size(px(13.)),
                    )
                },
            ))
            .children(pending)
            .child(choose)
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .when(!requests, |this| {
                        this.child(
                            small_pill("review-in-browser", t("pullRequests.openInBrowser"))
                                .tooltip(in_browser)
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.text_secondary)
                            .child(tr!("pullRequests.inlineCount", count = count)),
                    )
                    .child(
                        primary("submit-review", t("pullRequests.submitReview"))
                            .loading(self.busy)
                            .disabled(self.busy || self.stale || self.draft.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }

    fn stale_notice(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        v_flex()
            .items_start()
            .p(px(12.))
            .rounded(RADIUS)
            .border_1()
            .border_color(p.warning)
            .bg(p.warning_soft)
            .text_color(p.warning_text)
            .child(t("pullRequests.staleDraft"))
            .child(
                small_pill("review-again", t("pullRequests.reviewAgain")).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.draft.head = this.summary.head.clone();
                        this.stale = false;
                        this.save(window, cx);
                        cx.notify();
                    },
                )),
            )
    }
}

/// One of the areas of a pull request.
fn section(cx: &App) -> Div {
    let p = cx.palette();
    v_flex()
        .p(px(12.))
        .gap(px(12.))
        .rounded(RADIUS)
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
}

fn section_title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(15.2))
        .line_height(px(22.))
        .font_weight(FontWeight::BOLD)
        .child(text.into())
}

/// `src/theme.js:12`, for a discussion about a line.
fn place_of(thread: &ReviewThread) -> Option<String> {
    let path = thread.path.as_ref()?;
    Some(match thread.line {
        Some(line) => format!("{path}:{line}"),
        None => path.clone(),
    })
}

/// The providers send the hunks without the header of the file.
fn diff_file(file: &PullRequestFile) -> Option<DiffFile> {
    let patch = file.patch.as_ref()?;
    let patch = match patch.starts_with("diff --git ") {
        true => patch.clone(),
        false => format!("diff --git a/file b/file\n--- a/file\n+++ b/file\n{patch}\n"),
    };
    let mut shown = parse_patch(patch.into()).into_iter().next()?;
    shown.path = file.path.clone();
    shown.old_path = file.old_path.clone();
    shown.state = match file.status {
        FileStatus::Added => FileState::Added,
        FileStatus::Modified => FileState::Modified,
        FileStatus::Removed => FileState::Removed,
        FileStatus::Renamed => FileState::Renamed,
    };
    Some(shown)
}

impl Render for PullRequestView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let content: AnyElement = match (&self.detail, &self.error) {
            (Some(detail), _) => {
                // Azure DevOps sends no patches, so there is nothing to draw.
                let area = v_flex()
                    .w_full()
                    .p(px(28.))
                    .gap(px(16.))
                    .child(self.overview(detail, cx))
                    .when(self.stale, |this| this.child(self.stale_notice(cx)))
                    .child(self.files(detail, cx))
                    .child(self.threads(detail, cx))
                    .child(self.composer(detail, window, cx));
                div()
                    .size_full()
                    .child(area)
                    .overflow_y_scrollbar()
                    .into_any_element()
            }
            (None, Some(error)) => empty_state("warning", error.clone(), cx)
                .p(px(16.))
                .into_any_element(),
            (None, None) => loading(t("common.loading"), cx).into_any_element(),
        };
        div().size_full().bg(p.surface_secondary).child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_without_header_becomes_a_file() {
        let file = PullRequestFile {
            path: "docs/new name.md".to_owned(),
            old_path: Some("docs/old.md".to_owned()),
            status: FileStatus::Renamed,
            changes: None,
            patch: Some("@@ -1,2 +1,2 @@\n-a\n+b\n c".to_owned()),
        };
        let shown = diff_file(&file).unwrap();
        assert_eq!(
            (shown.path.as_str(), shown.state),
            ("docs/new name.md", FileState::Renamed)
        );
        assert_eq!(
            (shown.additions, shown.deletions, shown.rows.len()),
            (1, 1, 4)
        );
        assert!(
            diff_file(&PullRequestFile {
                patch: None,
                ..file
            })
            .is_none()
        );
    }
}
