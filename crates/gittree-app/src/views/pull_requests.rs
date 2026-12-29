//! Pull requests of the open repository, and the accounts to read them.

use gittree_core::remote_url::Provider;
use gittree_services::hosting::{
    DeviceLogin, Filter, HostedRepository, HostingService, Page, ProviderStatus, PullRequest,
    PullRequestState, provider_name,
};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, FontWeight, SharedString, Task,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::agents;
use super::new_pull_request::{self, NewRequest};
use crate::assets::icon;
use crate::format::error_text;
use crate::i18n::{language, t};
use crate::preferences::{Preferences, WorkspaceMode};
use crate::services::Services;
use crate::session::{Session, SessionEvent, Target};
use crate::theme::{ActivePalette, RADIUS};
use crate::tr;
use crate::ui::{
    Disableable, Form, Question, Segment, Tone, Translated, badge, chip, empty_state, loading,
    pill, primary, reachable, segmented, small_pill, text_field, toast, toast_error,
};
use crate::work::Work;

/// Distance between two rows.
const ROW: f32 = 70.;
const PROVIDERS: [Provider; 3] = [Provider::GitHub, Provider::GitLab, Provider::Azure];

/// A remote whose pull requests GitTree can show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hosted {
    pub remote: String,
    pub repository: HostedRepository,
}

pub fn hosted_remotes(session: &Session) -> Vec<Hosted> {
    let hosted = session.branches.remotes.iter().filter_map(|remote| {
        let repository = HostedRepository::new(remote.hosted.as_ref()?).ok()?;
        Some(Hosted {
            remote: remote.name.clone(),
            repository,
        })
    });
    hosted.collect()
}

pub fn signed_in(hosting: &HostingService, provider: Provider) -> bool {
    hosting
        .status(provider)
        .is_ok_and(|status| status.user.is_some())
}

/// State of a pull request in the colors of its provider.
pub fn state_badge(provider: Provider, pull: &PullRequest, conflicts: bool, cx: &App) -> Div {
    let p = cx.palette();
    use Provider::{Azure, GitLab};
    let (key, (background, color)) = match (pull.state, pull.draft) {
        _ if conflicts => ("statusConflict", (p.warning_soft, p.warning_text)),
        (PullRequestState::Merged, _) => (
            "statusMerged",
            match provider {
                Azure => (p.pr_azure_merged_soft, p.pr_azure_merged_text),
                GitLab => (p.pr_gitlab_merged_soft, p.pr_gitlab_merged_text),
                _ => (p.pr_github_merged_soft, p.pr_github_merged_text),
            },
        ),
        (PullRequestState::Closed, _) => (
            if provider == Azure {
                "statusAbandoned"
            } else {
                "statusClosed"
            },
            match provider {
                Azure => (p.pr_azure_closed_soft, p.pr_azure_closed_text),
                GitLab => (p.pr_gitlab_closed_soft, p.pr_gitlab_closed_text),
                _ => (p.pr_github_closed_soft, p.pr_github_closed_text),
            },
        ),
        (PullRequestState::Open, true) => (
            "draft",
            match provider {
                Azure => (p.pr_azure_draft_soft, p.pr_azure_draft_text),
                GitLab => (p.pr_gitlab_draft_soft, p.pr_gitlab_draft_text),
                _ => (p.pr_github_draft_soft, p.pr_github_draft_text),
            },
        ),
        (PullRequestState::Open, false) => (
            "statusOpen",
            match provider {
                Azure => (p.pr_azure_open_soft, p.pr_azure_open_text),
                GitLab => (p.pr_gitlab_open_soft, p.pr_gitlab_open_text),
                _ => (p.pr_github_open_soft, p.pr_github_open_text),
            },
        ),
    };
    let text = t(&format!("pullRequests.{key}"));
    badge(text, Tone::Neutral, cx)
        .text_size(px(11.))
        .line_height(px(22.))
        .bg(background)
        .text_color(color)
}

pub struct PullRequests {
    session: Entity<Session>,
    provider: Provider,
    filter: Filter,
    search: Entity<InputState>,
    /// What the list was read for, while the view is on the screen.
    shown: Option<(Provider, Option<Hosted>)>,
    status: Option<ProviderStatus>,
    items: Vec<PullRequest>,
    page: u32,
    has_more: bool,
    loading: bool,
    error: Option<SharedString>,
    selected: Option<u64>,
    /// Drops answers of earlier requests.
    request: u64,
    login: Option<Login>,
    /// Why the last sign-in failed.
    login_error: Option<SharedString>,
    /// The AI is writing a new pull request.
    writing: bool,
    scroll: UniformListScrollHandle,
    typing: Option<Task<()>>,
}

/// A sign-in that waits for the browser.
struct Login {
    code: SharedString,
    cancel: Arc<AtomicBool>,
}

impl Drop for Login {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl PullRequests {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe_in(&session, window, |this, _, window, cx| {
            this.follow(window, cx)
        })
        .detach();
        cx.subscribe_in(
            &session,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                SessionEvent::Accounts => {
                    this.login_error = None;
                    this.refresh(window, cx);
                }
                SessionEvent::Inspect(target) => {
                    this.selected = match target {
                        Target::PullRequest(_, pull) => Some(pull.number),
                        _ => None,
                    };
                    cx.notify();
                }
                SessionEvent::PullRequestCreated(hosted) => {
                    this.provider = hosted.repository.provider;
                    this.filter = Filter::Authored;
                    this.shown = None;
                    this.follow(window, cx);
                }
                _ => {}
            },
        )
        .detach();
        let search =
            cx.new(|cx| InputState::new(window, cx).translated("pullRequests.search", window, cx));
        cx.subscribe_in(&search, window, |this: &mut Self, _, event, window, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            this.typing = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let _ = this.update_in(cx, |this, window, cx| this.refresh(window, cx));
            }));
        })
        .detach();
        let saved = Preferences::get(cx).pull_request_provider.clone();
        let provider = PROVIDERS
            .into_iter()
            .find(|it| Some(provider_name(*it)) == saved.as_deref());
        Self {
            session,
            provider: provider.unwrap_or(Provider::GitHub),
            filter: Filter::Open,
            search,
            shown: None,
            status: None,
            items: Vec::new(),
            page: 1,
            has_more: false,
            loading: false,
            error: None,
            selected: None,
            request: 0,
            login: None,
            login_error: None,
            writing: false,
            scroll: UniformListScrollHandle::new(),
            typing: None,
        }
    }

    fn hosted(&self, cx: &App) -> Option<Hosted> {
        let mut remotes = hosted_remotes(self.session.read(cx)).into_iter();
        remotes.find(|hosted| hosted.repository.provider == self.provider)
    }

    /// Reads the list when the view opens, and when it is about something else.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        if session.mode != WorkspaceMode::PullRequests || session.repository.is_none() {
            self.shown = None;
            return;
        }
        let remotes = hosted_remotes(session);
        let known = |provider| remotes.iter().any(|it| it.repository.provider == provider);
        if !known(self.provider)
            && let Some(first) = remotes.first()
        {
            self.provider = first.repository.provider;
        }
        let wanted = Some((self.provider, self.hosted(cx)));
        if self.shown != wanted {
            self.shown = wanted;
            self.refresh(window, cx);
        }
        cx.notify();
    }

    fn set_provider(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        self.provider = provider;
        self.login = None;
        self.login_error = None;
        Preferences::update(cx, |preferences| {
            preferences.pull_request_provider = Some(provider_name(provider).to_owned());
        });
        self.follow(window, cx);
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.items.clear();
        self.has_more = false;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        // Nothing is asked to the provider while nobody looks.
        if self.shown.is_some() {
            self.read(1, window, cx);
        }
    }

    fn read(&mut self, page: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.request += 1;
        self.loading = true;
        self.error = None;
        cx.notify();
        let (request, provider, filter) = (self.request, self.provider, self.filter);
        let hosted = self.hosted(cx);
        let search = self.search.read(cx).value().to_string();
        let hosting = Services::get(cx).hosting.clone();
        let job = move || {
            let status = hosting.status(provider)?;
            let list = match hosted.filter(|_| status.user.is_some()) {
                Some(hosted) => hosting.pull_requests(&hosted.repository, page, filter, &search),
                None => Ok(Page {
                    items: Vec::new(),
                    has_more: false,
                }),
            };
            Ok((status, list))
        };
        cx.work(
            window,
            job,
            move |this, answer: gittree_core::Result<_>, _, cx| {
                if this.request != request {
                    return;
                }
                this.loading = false;
                let list = answer.and_then(|(status, list)| {
                    this.status = Some(status);
                    list
                });
                match list {
                    Ok(list) => {
                        this.page = page;
                        this.has_more = list.has_more;
                        // A page can repeat rows when new requests push them down.
                        for pull in list.items {
                            if this.items.iter().all(|known| known.number != pull.number) {
                                this.items.push(pull);
                            }
                        }
                    }
                    Err(error) => {
                        this.has_more = false;
                        this.error = Some(error_text(&error).into());
                    }
                }
                cx.notify();
            },
        );
    }

    // --- Accounts ---------------------------------------------------------------

    fn not_connected(&mut self, error: &gittree_core::Error, cx: &mut Context<Self>) {
        self.login_error = Some(error_text(error).into());
        cx.notify();
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.login_error = None;
        cx.notify();
        let browser = self
            .status
            .as_ref()
            .is_some_and(|status| status.browser_sign_in);
        if !browser {
            return self.ask_token(window, cx);
        }
        let (hosting, provider) = (Services::get(cx).hosting.clone(), self.provider);
        cx.work(
            window,
            move || hosting.start_login(provider),
            |this, login, window, cx| match login {
                Ok(login) => this.wait_for_browser(login, window, cx),
                Err(error) => this.not_connected(&error, cx),
            },
        );
    }

    fn wait_for_browser(
        &mut self,
        login: DeviceLogin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.open_url(&login.verification_url);
        let cancel = Arc::new(AtomicBool::new(false));
        self.login = Some(Login {
            code: login.user_code.clone().into(),
            cancel: cancel.clone(),
        });
        cx.notify();
        let hosting = Services::get(cx).hosting.clone();
        cx.work(
            window,
            move || hosting.finish_login(&login, &cancel),
            |this, user, window, cx| {
                match user {
                    // Another sign-in may be waiting now.
                    Ok(None) => return,
                    Ok(Some(_)) => this.connected(window, cx),
                    Err(error) => this.not_connected(&error, cx),
                }
                this.login = None;
                cx.notify();
            },
        );
    }

    fn connected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        toast(Tone::Success, t("pullRequests.connected"), window, cx);
        self.session
            .update(cx, |_, cx| cx.emit(SessionEvent::Accounts));
    }

    fn ask_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = self.provider;
        let hint = match provider {
            Provider::GitHub => "pullRequests.githubTokenHint",
            Provider::GitLab => "pullRequests.gitlabTokenHint",
            _ => "pullRequests.azurePatHint",
        };
        let repository = self.hosted(cx).map(|hosted| hosted.repository);
        let this = cx.weak_entity();
        Form::new(tr!(
            "pullRequests.tokenTitle",
            provider = provider_name(provider)
        ))
        .note(t(hint))
        .text("token", t("pullRequests.tokenLabel"), "")
        .masked()
        .action(t("pullRequests.connect"))
        .open(window, cx, move |values, window, cx| {
            let token = values.text("token");
            let _ = this.update(cx, |_, cx| {
                let hosting = Services::get(cx).hosting.clone();
                let job = move || hosting.set_token(provider, &token, repository.as_ref());
                cx.work(window, job, |this, user, window, cx| match user {
                    Ok(_) => this.connected(window, cx),
                    Err(error) => this.not_connected(&error, cx),
                });
            });
        });
    }

    fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let provider = self.provider;
        let this = cx.weak_entity();
        Question {
            title: t("pullRequests.disconnectTitle"),
            message: t("pullRequests.disconnectConfirm"),
            action: t("common.continue"),
            danger: true,
        }
        .ask(window, cx, move |window, cx| {
            let _ = this.update(cx, |_, cx| {
                let hosting = Services::get(cx).hosting.clone();
                cx.work(
                    window,
                    move || hosting.sign_out(provider),
                    |this, done, window, cx| {
                        if let Err(error) = done {
                            toast_error(&error, window, cx);
                        }
                        this.session
                            .update(cx, |_, cx| cx.emit(SessionEvent::Accounts));
                    },
                );
            });
        });
    }

    // --- New pull requests -------------------------------------------------------

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(hosted) = self.hosted(cx) {
            new_pull_request::open(NewRequest::new(hosted), window, cx);
        }
    }

    /// The AI writes title and description before the dialog opens.
    fn create_with_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let (Some(hosted), Some(repository)) = (self.hosted(cx), session.repository.clone()) else {
            return;
        };
        let (source, target) = new_pull_request::usual_branches(session, None);
        let ai = Services::get(cx).ai.clone();
        self.writing = true;
        cx.notify();
        let branches = (source.clone(), target.clone());
        let job = move || {
            let (source, target) = &branches;
            ai.pull_request_description(&repository, source, target, "", language())
        };
        cx.work(window, job, move |this, text, window, cx| {
            this.writing = false;
            cx.notify();
            match text {
                Ok(text) => {
                    let request = NewRequest {
                        hosted,
                        source: Some(source),
                        target: Some(target),
                        text: Some(text),
                    };
                    new_pull_request::open(request, window, cx);
                }
                Err(error) => toast_error(&error, window, cx),
            }
        });
    }

    // --- Drawing ------------------------------------------------------------------

    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let this = cx.weak_entity();
        let remotes = hosted_remotes(self.session.read(cx));
        // Without a known remote every provider can still be connected.
        let usable = |provider: Provider| {
            remotes.is_empty() || remotes.iter().any(|it| it.repository.provider == provider)
        };
        let providers = PROVIDERS.map(|provider| {
            Segment::new(provider, provider_name(provider))
                .icon(match provider {
                    Provider::GitHub => "github-logo",
                    Provider::GitLab => "gitlab-logo",
                    _ => "cloud",
                })
                .disabled(!usable(provider))
        });
        let providers = segmented(
            "pull-request-provider",
            26.,
            providers,
            self.provider,
            move |provider, window, cx| {
                let _ = this.update(cx, |this, cx| this.set_provider(provider, window, cx));
            },
            cx,
        );
        let filters = [
            (Filter::Open, "pullRequests.open"),
            (Filter::ReviewRequested, "pullRequests.reviewRequested"),
            (Filter::Authored, "pullRequests.authored"),
            (Filter::All, "pullRequests.all"),
        ];
        let filters = filters.map(|(filter, key)| {
            let id = ("pull-request-filter", filter as usize);
            chip(id, t(key), filter == self.filter, cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.filter = filter;
                    this.refresh(window, cx);
                },
            ))
        });
        let user = self.status.as_ref().and_then(|status| status.user.as_ref());
        let ready = user.is_some() && self.hosted(cx).is_some();
        let account = match user {
            Some(user) => {
                let name = if user.login.is_empty() {
                    &user.name
                } else {
                    &user.login
                };
                pill("pull-request-account", name.clone())
                    .icon(icon("user-circle-check"))
                    .tooltip(t("pullRequests.disconnect"))
                    .on_click(cx.listener(|this, _, window, cx| this.disconnect(window, cx)))
            }
            None => pill("pull-request-account", t("pullRequests.connect"))
                .icon(icon("plugs-connected"))
                .disabled(self.status.is_none() || self.login.is_some())
                .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
        };
        h_flex()
            .flex_none()
            .flex_wrap()
            .min_h(px(65.))
            .px(px(12.))
            .py(px(8.))
            .gap_x(px(12.))
            .gap_y(px(8.))
            .border_b_1()
            .border_color(p.border_subtle)
            .child(providers)
            .child(h_flex().gap(px(8.)).children(filters))
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap(px(8.))
                    .when(agents::enabled(cx), |this| {
                        let label = match self.writing {
                            true => "pullRequests.aiSmartCreating",
                            false => "pullRequests.aiSmartCreate",
                        };
                        this.child(
                            pill("pull-request-ai", t(label))
                                .icon(icon("sparkle"))
                                .loading(self.writing)
                                .disabled(!ready || self.writing)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create_with_ai(window, cx);
                                })),
                        )
                    })
                    .child(
                        primary("pull-request-new", t("pullRequests.create"))
                            .icon(icon("plus"))
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                    )
                    .child(
                        div().flex_none().w(px(240.)).child(
                            text_field(&self.search, 34., Some(p.border_focus), window, cx)
                                .rounded_full()
                                .text_size(px(13.))
                                .cleanable(true),
                        ),
                    )
                    .child(
                        account
                            .h(px(30.))
                            .px(px(12.))
                            .bg(p.surface_secondary)
                            .border_color(p.border_subtle),
                    ),
            )
    }

    /// The most urgent thing to know, over the list.
    fn notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = *cx.palette();
        let strip = |tone: Tone, text: SharedString| {
            let (background, color) = tone.colors(cx);
            h_flex()
                .flex_none()
                .min_h(px(42.))
                .px(px(16.))
                .py(px(8.))
                .gap(px(8.))
                .border_b_1()
                .border_color(p.border_default)
                .bg(background)
                .text_color(color)
                .child(div().flex_1().min_w_0().child(text))
        };
        if let Some(login) = &self.login {
            let code = login.code.clone();
            let text = tr!("pullRequests.deviceCode", code = code);
            let copy = small_pill("copy-code", t("pullRequests.copyCode"))
                .icon(icon("copy"))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
                });
            let cancel = small_pill("cancel-login", t("common.cancel")).on_click(cx.listener(
                |this, _, _, cx| {
                    this.login = None;
                    cx.notify();
                },
            ));
            return Some(strip(Tone::Info, text).child(copy).child(cancel));
        }
        if let Some(error) = &self.login_error {
            return Some(strip(Tone::Warning, error.clone()));
        }
        if let Some(error) = &self.error {
            let again = small_pill("pull-requests-again", t("common.retry"))
                .icon(icon("arrows-clockwise"))
                .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx)));
            return Some(strip(Tone::Warning, error.clone()).child(again));
        }
        if self
            .shown
            .as_ref()
            .is_some_and(|(_, hosted)| hosted.is_none())
        {
            let name = provider_name(self.provider);
            return Some(strip(
                Tone::Warning,
                tr!("pullRequests.noRemote", provider = name),
            ));
        }
        let warning = self.status.as_ref()?.warning.clone()?;
        Some(strip(Tone::Warning, warning.into()))
    }

    fn row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let pull = &self.items[index];
        let selected = self.selected == Some(pull.number);
        let initial: String = pull
            .author
            .chars()
            .take(1)
            .flat_map(char::to_uppercase)
            .collect();
        let initial = if initial.is_empty() {
            "?".to_owned()
        } else {
            initial
        };
        let meta = tr!(
            "pullRequests.rowMeta",
            author = pull.author,
            source = pull.source,
            target = pull.target
        );
        let avatar = h_flex()
            .flex_none()
            .size(px(34.))
            // Its column is a little wider.
            .mr(px(8.))
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_secondary)
            .text_color(p.text_secondary)
            .child(initial);
        let card = reachable(h_flex().id(("pull-request", index)), cx)
            .w_full()
            .h(px(64.))
            .px(px(12.))
            .gap(px(12.))
            .rounded(RADIUS)
            .border_1()
            .border_color(if selected {
                p.border_strong
            } else {
                p.border_subtle
            })
            .bg(if selected {
                p.primary_soft
            } else {
                p.surface_primary
            })
            .cursor_pointer()
            .when(!selected, |this| {
                this.hover(move |style| style.border_color(p.border_default).bg(p.surface_hover))
            })
            .child(avatar)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .truncate()
                            .line_height(px(18.85))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("#{} {}", pull.number, pull.title)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .line_height(px(15.95))
                            .text_color(p.text_tertiary)
                            .child(meta),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .child(state_badge(self.provider, pull, false, cx))
                    .when(pull.review_requested, |this| {
                        this.child(badge(t("pullRequests.reviewRequested"), Tone::Success, cx))
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select(index, cx)));
        div()
            .w_full()
            .h(px(ROW))
            .px(px(12.))
            .pt(px(6.))
            .child(card)
            .into_any_element()
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some(hosted), Some(pull)) = (self.hosted(cx), self.items.get(index).cloned()) else {
            return;
        };
        self.session.update(cx, |session, cx| {
            session.inspect(Target::PullRequest(Box::new(hosted), Box::new(pull)), cx);
        });
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.items.is_empty() {
            if self.loading {
                return loading(t("common.loading"), cx).into_any_element();
            }
            let signed_out = self
                .status
                .as_ref()
                .is_some_and(|status| status.user.is_none());
            if signed_out && self.login.is_none() {
                let text = tr!(
                    "pullRequests.connectFirst",
                    provider = provider_name(self.provider)
                );
                let connect = primary("connect-first", t("pullRequests.connect"))
                    .icon(icon("plugs-connected"))
                    .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx)));
                return empty_state("git-pull-request", text, cx)
                    .child(connect)
                    .into_any_element();
            }
            let text = t("pullRequests.empty");
            return empty_state("git-pull-request", text, cx).into_any_element();
        }
        let rows = uniform_list(
            "pull-requests",
            self.items.len(),
            cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                if range.end + 8 >= this.items.len() && this.has_more && !this.loading {
                    this.read(this.page + 1, window, cx);
                }
                range.map(|index| this.row(index, cx)).collect::<Vec<_>>()
            }),
        );
        div()
            .size_full()
            .child(rows.size_full().pb(px(6.)).track_scroll(&self.scroll))
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }
}

impl Render for PullRequests {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        v_flex()
            .size_full()
            .child(self.toolbar(window, cx))
            .children(self.notice(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(p.surface_secondary)
                    .child(self.list(cx)),
            )
    }
}
