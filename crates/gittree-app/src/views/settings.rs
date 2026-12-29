//! Settings: a page for each topic.

use gittree_core::git::version::{MINIMUM_GIT_VERSION, installed_git_version};
use gittree_core::git::{IdentityScope, Repository};
use gittree_services::agents::{AgentInfo, AgentKind, detect_agents};
use gittree_services::ai::{AiProvider, AiSettings, LanguageChoice};
use gittree_services::updates::UpdateStatus;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, BoxShadow, Context, Div, DragMoveEvent, Entity, Focusable, FontWeight, Global,
    Hsla, Pixels, SharedString, Size, Stateful, Window, black, div, point, px, rgb, size, white,
};
use gpui_base::NumberInput;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{WindowExt, h_flex, v_flex};
use std::path::Path;

use super::menus::{choose_folder, continue_update, update_action, update_ready};
use super::shell::{key_hint, shortcut};
use crate::assets::icon;
use crate::i18n::t;
use crate::preferences::{Appearance, GitProfile, Preferences, keep_author};
use crate::services::Services;
use crate::session::{Session, SessionEvent};
use crate::theme::{
    self, ActivePalette, FONT_BUTTON, Height, RADIUS, RADIUS_COVER, RADIUS_PANEL, RADIUS_SMALL,
    mono,
};
use crate::tr;
use crate::ui::motion::mix;
use crate::ui::{
    Disableable, Form, GRIP_CENTER, Grip, Question, Tone, badge, dialog_frame, enter, eyebrow,
    field_dropdown, grip, icon_button, icon_pill, page_head, pill, primary, reachable, reacting,
    ringed, small_pill, switch, text_field, toast, toast_error, topic,
};
use crate::work::Work;

/// A page with its icon and title.
type PageEntry = (Page, &'static str, &'static str);

const PAGES: [(&str, &[PageEntry]); 4] = [
    (
        "settings.personalizationGroup",
        &[
            (Page::Appearance, "palette", "settings.appearanceTitle"),
            (Page::Toolbar, "toolbox", "settings.toolbarTitle"),
            (Page::Shortcuts, "keyboard", "settings.shortcutsTitle"),
        ],
    ),
    (
        "settings.repositoryGroup",
        &[
            (
                Page::AutoFetch,
                "arrows-clockwise",
                "settings.autoFetchTitle",
            ),
            (Page::Remotes, "cloud", "settings.remotesTitle"),
            (Page::Accounts, "users-three", "settings.accountsTitle"),
        ],
    ),
    (
        "settings.automationGroup",
        &[
            (Page::Agents, "robot", "agents.settingsTitle"),
            (Page::Ai, "sparkle", "ai.settingsTitle"),
        ],
    ),
    (
        "settings.systemGroup",
        &[(Page::About, "info", "settings.aboutTitle")],
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Appearance,
    Toolbar,
    Shortcuts,
    AutoFetch,
    Remotes,
    Accounts,
    Agents,
    Ai,
    About,
}

/// Author of the commits in the open repository.
#[derive(Clone, PartialEq)]
struct Author {
    name: String,
    email: String,
    local: bool,
}

/// The page and the size the settings had when they were closed.
#[derive(Clone, Copy)]
struct LastTime {
    page: Page,
    size: Size<Pixels>,
}

impl Global for LastTime {}

impl Default for LastTime {
    fn default() -> Self {
        Self {
            page: Page::Appearance,
            size: size(px(980.), px(720.)),
        }
    }
}

/// The corner of the dialog.
const CORNER: &str = "resize-settings";

/// The room around a dialog.
const MARGIN: Pixels = px(48.);

struct Settings {
    session: Entity<Session>,
    page: Page,
    /// No repository is open: there is only the page about GitTree.
    about_only: bool,
    size: Size<Pixels>,
    /// Too narrow for a name and its control in the same row.
    narrow: bool,
    /// How many times the page changed.
    visits: usize,
    author: Option<Author>,
    agents: Option<Vec<AgentInfo>>,
    git_warning: Option<SharedString>,
    provider: AiProvider,
    language: LanguageChoice,
    base_url: Entity<InputState>,
    model: Entity<InputState>,
    key: Entity<InputState>,
    has_key: bool,
    /// Result of the last connection test.
    test: Option<SharedString>,
    testing: bool,
    remote: [Entity<InputState>; 2],
    profile: [Entity<InputState>; 3],
    /// How many agents can work at the same time.
    limit: Entity<InputState>,
    diagnostics: Option<SharedString>,
    exporting: bool,
}

/// Enter in these fields is the button next to them.
fn on_enter(
    inputs: &[Entity<InputState>],
    window: &mut Window,
    cx: &mut Context<Settings>,
    action: fn(&mut Settings, &mut Window, &mut Context<Settings>),
) {
    for input in inputs {
        let entered = move |this: &mut Settings,
                            _: &Entity<InputState>,
                            event: &InputEvent,
                            window: &mut Window,
                            cx: &mut Context<Settings>| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                action(this, window, cx);
            }
        };
        cx.subscribe_in(input, window, entered).detach();
    }
}

/// Opens the settings on the page with the given name, or on the last one.
pub fn open(page: Option<&'static str>, window: &mut Window, cx: &mut App) {
    let page = match page {
        Some("auto-fetch") => Page::AutoFetch,
        Some("remotes") => Page::Remotes,
        Some("accounts") => Page::Accounts,
        Some("agents") => Page::Agents,
        Some("ai") => Page::Ai,
        Some("about") => Page::About,
        Some("shortcuts") => Page::Shortcuts,
        Some("toolbar") => Page::Toolbar,
        _ => cx.default_global::<LastTime>().page,
    };
    let view = cx.new(|cx| Settings::new(page, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        let size = view.read(cx).fitting(window);
        dialog_frame(dialog, size.width.as_f32(), cx)
            .h(size.height)
            .child(view.clone())
    });
}

impl Settings {
    fn new(page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        let about_only = session.read(cx).repository.is_none();
        let (page, wanted) = match about_only {
            true => (Page::About, size(px(720.), px(560.))),
            false => {
                let last = cx.default_global::<LastTime>();
                last.page = page;
                (page, last.size)
            }
        };
        let agents = Services::get(cx).agents.settings();
        let limit = cx.new(|cx| {
            InputState::new(window, cx)
                .validate(|text, _| text.bytes().all(|byte| byte.is_ascii_digit()))
                .min(1.)
                .max(32.)
                .default_value(agents.max_concurrent.to_string())
        });
        cx.subscribe_in(&limit, window, Self::change_limit).detach();
        let ai = Services::get(cx).ai.clone();
        let settings = ai.settings();
        let mut input = |text: &str, placeholder: SharedString| {
            let text = text.to_owned();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(text)
            })
        };
        let base_url = input(&settings.base_url, "https://api.deepseek.com/v1".into());
        let model = input(&settings.model, "deepseek-chat".into());
        let remote =
            [t("settings.remoteName"), t("settings.remoteUrl")].map(|hint| input("", hint));
        let profile = [
            t("settings.profileLabel"),
            t("settings.gitName"),
            t("settings.gitEmail"),
        ]
        .map(|hint| input("", hint));
        let key = cx.new(|cx| InputState::new(window, cx).placeholder("sk-…").masked(true));
        on_enter(&remote, window, cx, Self::add_remote);
        on_enter(&profile, window, cx, Self::add_profile);
        cx.work(window, detect_agents, |this, found, _, cx| {
            this.agents = Some(found);
            cx.notify();
        });
        // The keyring may ask the user, and it answers when it wants.
        cx.work(
            window,
            move || ai.has_key().unwrap_or(false),
            |this, has_key, _, cx| {
                this.has_key = has_key;
                cx.notify();
            },
        );
        cx.work(window, installed_git_version, |this, version, _, cx| {
            if !version.is_some_and(|version| version.is_supported()) {
                let version = version.map_or_else(|| "—".to_owned(), |version| version.to_string());
                let minimum = MINIMUM_GIT_VERSION;
                let text = tr!(
                    "settings.gitVersionWarning",
                    version = version,
                    minimum = minimum
                );
                this.git_warning = Some(text);
                cx.notify();
            }
        });
        let mut this = Self {
            session,
            page,
            about_only,
            size: wanted,
            narrow: false,
            visits: 0,
            author: None,
            agents: None,
            git_warning: None,
            provider: settings.provider,
            language: settings.language,
            base_url,
            model,
            key,
            has_key: false,
            test: None,
            testing: false,
            remote,
            profile,
            limit,
            diagnostics: None,
            exporting: false,
        };
        this.read_author(window, cx);
        this
    }

    fn read_author(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        cx.work(
            window,
            move || repository.identity(),
            |this, identity, _, cx| {
                this.author = identity.ok().and_then(|identity| {
                    let ((name, scope), (email, _)) = (identity.name?, identity.email?);
                    Some(Author {
                        name,
                        email,
                        local: scope == IdentityScope::Local,
                    })
                });
                if let Some(author) = &this.author {
                    let mut profiles = Preferences::get(cx).profiles.clone();
                    if keep_author(&mut profiles, &author.name, &author.email, author.local) {
                        Preferences::update(cx, |preferences| preferences.profiles = profiles);
                    }
                }
                cx.notify();
            },
        );
    }

    /// The size of the dialog in this window.
    fn fitting(&self, window: &Window) -> Size<Pixels> {
        let room = window.viewport_size();
        size(
            self.size.width.min(room.width - MARGIN),
            self.size.height.min(room.height - MARGIN),
        )
    }

    fn resize(&mut self, event: &DragMoveEvent<Grip>, window: &mut Window, cx: &mut Context<Self>) {
        if event.drag(cx).0 != CORNER {
            return;
        }
        let room = window.viewport_size();
        let smallest = match self.about_only {
            true => size(px(520.), px(380.)),
            false => size(px(560.), px(420.)),
        };
        // The dialog stays in the middle, so it grows on both sides.
        let held = point(px(GRIP_CENTER), px(GRIP_CENTER));
        let from_center = event.event.position + held - (room / 2.).into();
        let fit = |wanted: Pixels, smallest: Pixels, room: Pixels| {
            wanted.max(smallest).min(room - MARGIN)
        };
        self.size = size(
            fit(from_center.x * 2., smallest.width, room.width),
            fit(from_center.y * 2., smallest.height, room.height),
        );
        if !self.about_only {
            cx.default_global::<LastTime>().size = self.size;
        }
        cx.notify();
    }

    fn navigation(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let groups = PAGES.iter().enumerate().map(|(index, (title, pages))| {
            let pages = pages.iter().map(|&(page, name, label)| {
                let selected = page == self.page;
                reachable(h_flex().id(label), cx)
                    .h(px(40.))
                    .px(px(12.))
                    .gap(px(12.))
                    .rounded(RADIUS)
                    .cursor_pointer()
                    .font_family(FONT_BUTTON)
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if selected {
                        p.text_primary
                    } else {
                        p.text_secondary
                    })
                    .when(selected, |this| {
                        this.bg(p.surface_primary).shadow(p.shadow(Height::Low))
                    })
                    .when(!selected, |this| {
                        this.hover(move |style| {
                            style.bg(p.surface_hover).text_color(p.text_primary)
                        })
                    })
                    .child(
                        h_flex()
                            .flex_none()
                            .w(px(20.))
                            .justify_center()
                            .text_color(if selected {
                                p.text_link
                            } else {
                                p.text_tertiary
                            })
                            .child(icon(name).size(px(16.))),
                    )
                    .child(div().truncate().child(t(label)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.visits += usize::from(this.page != page);
                        this.page = page;
                        cx.default_global::<LastTime>().page = page;
                        cx.notify();
                    }))
            });
            v_flex()
                .flex_none()
                .gap(px(4.))
                .when(index == PAGES.len() - 1, |this| this.mt_auto())
                .child(
                    eyebrow(t(title).to_uppercase(), cx)
                        .line_height(px(14.))
                        .px(px(12.))
                        .pb(px(4.)),
                )
                .children(pages.collect::<Vec<_>>())
        });
        let groups: Vec<_> = groups.collect();
        v_flex()
            .id("settings-navigation")
            .flex_none()
            .w(px(224.))
            .h_full()
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(20.))
            .gap(px(20.))
            .rounded_bl(RADIUS_COVER - px(1.))
            .bg(p.surface_secondary)
            .border_r_1()
            .border_color(p.border_subtle)
            .children(groups)
    }

    // --- Personalization -----------------------------------------------------

    fn appearance(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let current = Preferences::get(cx).appearance;
        let themes = [
            (Appearance::Light, "settings.themeLight"),
            (Appearance::Dark, "settings.themeDark"),
        ];
        let themes = themes.map(|(appearance, label)| {
            let selected = appearance == current;
            let (bar, edge) = match appearance {
                Appearance::Light => (rgb(0x00e9_eef5), black().opacity(0.05)),
                Appearance::Dark => (rgb(0x001e_1e21), white().opacity(0.03)),
            };
            let card = reachable(v_flex().id(label), cx)
                .flex_1()
                .p(px(12.))
                .gap(px(8.))
                .items_center()
                .rounded(RADIUS_PANEL)
                .border_1()
                .bg(p.surface_primary)
                .font_family(FONT_BUTTON)
                .child(
                    h_flex()
                        .w_full()
                        .h(px(88.))
                        .p(px(6.))
                        .gap(px(6.))
                        .rounded(RADIUS)
                        .border_1()
                        .border_color(p.border_default)
                        .child(
                            div()
                                .w(px(26.))
                                .h_full()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(edge)
                                .bg(bar),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h_full()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(p.border_default)
                                .bg(p.surface_secondary),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(t(label)),
                )
                .on_click(move |_, _, cx| {
                    Preferences::update(cx, |preferences| preferences.appearance = appearance);
                    theme::apply(cx);
                });
            choosable(label, card, selected, p.border_default, cx)
        });
        let tones = [
            (Appearance::Light, "settings.tonesLight"),
            (Appearance::Dark, "settings.tonesDark"),
        ];
        let tones = tones.map(|(appearance, label)| {
            let current = Preferences::get(cx).tone(appearance).to_owned();
            let edge = match appearance {
                Appearance::Light => black().opacity(0.12),
                Appearance::Dark => white().opacity(0.16),
            };
            let swatches = theme::tones(appearance).map(|(name, colors)| {
                let selected = name == current;
                let mut shown = name.to_owned();
                shown[..1].make_ascii_uppercase();
                let samples = colors.map(|color| {
                    div()
                        .flex_1()
                        .h(px(26.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(edge)
                        .bg(color)
                });
                let swatch = reachable(v_flex().id(name), cx)
                    .w(px(86.))
                    .p(px(8.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(RADIUS)
                    .border_1()
                    .bg(p.surface_primary)
                    .font_family(FONT_BUTTON)
                    .child(
                        h_flex()
                            .w_full()
                            .p(px(3.))
                            .gap(px(3.))
                            .rounded(RADIUS_SMALL)
                            .border_1()
                            .border_color(p.border_subtle)
                            .bg(p.surface_secondary)
                            .children(samples),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .when(selected, |this| this.font_weight(FontWeight::MEDIUM))
                            .text_color(if selected {
                                p.text_primary
                            } else {
                                p.text_tertiary
                            })
                            .child(shown),
                    )
                    .on_click(move |_, _, cx| {
                        Preferences::update(cx, |preferences| {
                            preferences.appearance = appearance;
                            match appearance {
                                Appearance::Light => name.clone_into(&mut preferences.light_tone),
                                Appearance::Dark => name.clone_into(&mut preferences.dark_tone),
                            }
                        });
                        theme::apply(cx);
                    });
                choosable(name, swatch, selected, p.border_subtle, cx)
            });
            v_flex()
                .gap(px(8.))
                .child(
                    // As wide as in 1.x: this font has more room between letters.
                    eyebrow(t(label).to_uppercase(), cx)
                        .text_size(px(10.6))
                        .line_height(px(14.))
                        .pb(px(1.95)),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(12.))
                        .children(swatches.collect::<Vec<_>>()),
                )
        });
        v_flex()
            .gap(px(20.))
            .child(h_flex().gap(px(16.)).children(themes))
            .children(tones)
            .into_any_element()
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let shown = Preferences::get(cx).toolbar.clone();
        let rows = [
            (
                "settings.toolbarGitflow",
                "settings.toolbarGitflowDetail",
                shown.gitflow,
            ),
            (
                "settings.toolbarTerminal",
                "settings.toolbarTerminalDetail",
                shown.terminal,
            ),
            (
                "settings.toolbarExplorer",
                "settings.toolbarExplorerDetail",
                shown.explorer,
            ),
        ];
        let rows = rows
            .into_iter()
            .enumerate()
            .map(|(index, (label, detail, on))| {
                let toggle = switch(label, on, t(label), cx).on_click(move |_, _, cx| {
                    Preferences::update(cx, |preferences| {
                        let shown = &mut preferences.toolbar;
                        let value = [&mut shown.gitflow, &mut shown.terminal, &mut shown.explorer]
                            .into_iter()
                            .nth(index);
                        if let Some(value) = value {
                            *value = !on;
                        }
                    });
                    cx.refresh_windows();
                });
                self.setting(t(label), t(detail), toggle, cx)
            });
        group(rows.collect(), cx)
    }

    fn shortcuts(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let repository: &[(&str, &str, &str)] = &[
            ("actions.fetch", "settings.fetchShortcutHelp", "shift-f"),
            ("actions.pull", "settings.pullShortcutHelp", "shift-l"),
            ("actions.push", "settings.pushShortcutHelp", "shift-p"),
            (
                "sidebar.newBranch",
                "settings.branchShortcutHelp",
                "shift-b",
            ),
        ];
        let navigation: &[(&str, &str, &str)] = &[
            ("welcome.open", "settings.openShortcutHelp", "o"),
            ("search.trigger", "settings.searchShortcutHelp", "p"),
        ];
        let column = |name: &'static str, title: &str, rows: &[(&str, &str, &str)]| {
            let rows = rows.iter().map(|&(label, help, keys)| {
                h_flex()
                    .min_h(px(56.))
                    .px(px(16.))
                    .py(px(12.))
                    .gap(px(12.))
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .child(div().font_weight(FontWeight::BOLD).child(t(label)))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.text_tertiary)
                                    .child(t(help)),
                            ),
                    )
                    .child(key_hint(shortcut(keys), cx))
            });
            v_flex()
                .flex_1()
                .min_w(px(260.))
                .rounded(RADIUS_PANEL)
                .border_1()
                .border_color(p.border_subtle)
                .child(
                    h_flex()
                        .h(px(43.))
                        .px(px(16.))
                        .gap(px(8.))
                        // The corners of the box do not cut what is in it.
                        .rounded_t(RADIUS_PANEL - px(1.))
                        .bg(p.surface_secondary)
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(icon(name).size(px(16.)).text_color(p.text_link))
                        .child(t(title)),
                )
                .children(rows.collect::<Vec<_>>())
        };
        let guide = h_flex()
            .items_start()
            .p(px(16.))
            .gap(px(8.))
            .rounded(RADIUS)
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_secondary)
            .text_size(px(12.))
            .text_color(p.text_secondary)
            .child(
                icon("info")
                    .flex_none()
                    .mt(px(2.))
                    .size(px(12.))
                    .text_color(p.info),
            )
            .child(div().min_w_0().child(t("settings.shortcutsGuide")));
        let columns = h_flex()
            .flex_wrap()
            .items_start()
            .gap(px(16.))
            .child(column(
                "git-branch",
                "settings.repositoryShortcuts",
                repository,
            ))
            .child(column(
                "navigation-arrow",
                "settings.navigationShortcuts",
                navigation,
            ));
        v_flex()
            .gap(px(20.))
            .child(guide)
            .child(columns)
            .into_any_element()
    }

    // --- Repository ----------------------------------------------------------

    fn auto_fetch(&self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let Some(path) = session.path().map(Path::to_path_buf) else {
            return nothing(t("settings.openRepositoryFirst"), cx);
        };
        let p = *cx.palette();
        let remotes: Vec<String> = session
            .branches
            .remotes
            .iter()
            .map(|remote| remote.name.clone())
            .collect();
        let saved = Preferences::get(cx).repository(&path);
        let on = saved.auto_fetch.is_some();
        let every = saved.auto_fetch.or(saved.auto_fetch_interval).unwrap_or(15);
        let remote = saved
            .auto_fetch_remote
            .or_else(|| session.default_remote())
            .unwrap_or_default();
        let choices = [1, 5, 10, 15, 30, 60];
        let choices = choices
            .map(|minutes| (minutes, tr!("settings.minutes", count = minutes), None))
            .to_vec();
        let options = remotes
            .iter()
            .map(|name| (name.clone(), name.clone().into(), None))
            .collect();
        let (for_switch, for_time) = (path.clone(), path.clone());
        let interval = |key: &str| {
            h_flex()
                .flex_none()
                .gap(px(8.))
                .text_size(px(11.))
                .text_color(p.text_tertiary)
                .child(t(key))
        };
        // As wide as the longest name, like the choice of 1.x.
        let longest = remotes.iter().map(|name| name.chars().count()).max();
        let width = (46. + 7.2 * longest.unwrap_or(0) as f32).min(180.);
        let shape = (36., px(18.), 13.33);
        h_flex()
            .when(self.narrow, |this| this.flex_wrap())
            .px(px(20.))
            .py(px(16.))
            .gap(px(16.))
            .rounded(RADIUS_PANEL)
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_secondary)
            .child(
                switch("auto-fetch", on, t("settings.projectFetch"), cx).on_click(
                    move |_, _, cx| {
                        Preferences::update_repository(&for_switch, cx, |repository| {
                            repository.auto_fetch_interval = Some(every);
                            repository.auto_fetch = (!on).then_some(every);
                            repository.plan_fetch();
                        });
                        cx.refresh_windows();
                    },
                ),
            )
            .child(
                copy(
                    t("settings.projectFetch"),
                    t("settings.projectFetchDetail"),
                    cx,
                )
                .flex_1()
                .min_w(px(160.)),
            )
            .child(
                interval("settings.every").child(div().w(px(111.5)).child(field_dropdown(
                    "fetch-every",
                    shape,
                    choices,
                    &every,
                    move |minutes, _, cx| {
                        Preferences::update_repository(&for_time, cx, |repository| {
                            repository.auto_fetch_interval = Some(minutes);
                            if repository.auto_fetch.is_some() {
                                repository.auto_fetch = Some(minutes);
                            }
                            repository.plan_fetch();
                        });
                        cx.refresh_windows();
                    },
                    cx,
                ))),
            )
            .when(!remotes.is_empty(), |this| {
                this.child(interval("settings.remote").child(div().w(px(width)).child(
                    field_dropdown(
                        "fetch-remote",
                        shape,
                        options,
                        &remote,
                        move |remote, _, cx| {
                            Preferences::update_repository(&path, cx, |repository| {
                                repository.auto_fetch_remote = Some(remote);
                                repository.plan_fetch();
                            });
                            cx.refresh_windows();
                        },
                        cx,
                    ),
                )))
            })
            .into_any_element()
    }

    /// Runs a change of the remotes, then says what happened.
    fn change_remotes(
        &self,
        done: SharedString,
        window: &mut Window,
        cx: &mut App,
        job: impl FnOnce(&Repository) -> gittree_core::Result<()> + Send + 'static,
    ) {
        self.session
            .update(cx, |session, cx| session.git_done(done, window, cx, job));
    }

    fn add_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let [name, url] = [0, 1].map(|index| self.remote[index].read(cx).value().trim().to_owned());
        for (index, text) in [&name, &url].into_iter().enumerate() {
            if text.is_empty() {
                return self.remote[index].update(cx, |input, cx| input.focus(window, cx));
            }
        }
        let done = tr!("settings.remoteAdded", remote = name);
        let inputs = self.remote.clone();
        self.session.update(cx, |session, cx| {
            let job = move |repository: &Repository| repository.add_remote(&name, &url);
            session.git(window, cx, job, move |session, (), window, cx| {
                toast(Tone::Success, done, window, cx);
                for input in &inputs {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
                session.refresh(None, window, cx);
            });
        });
    }

    fn remotes(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let session = self.session.read(cx);
        if session.repository.is_none() {
            return nothing(t("settings.openRepositoryFirst"), cx);
        }
        let remotes = session.branches.remotes.clone();
        let rows = remotes.into_iter().enumerate().map(|(index, remote)| {
            let url = if remote.push_url.is_empty() {
                &remote.fetch_url
            } else {
                &remote.push_url
            };
            let (url, name) = (url.clone(), remote.name);
            let (renamed, moved, removed) = (name.clone(), name.clone(), name.clone());
            let shown = SharedString::from(url.clone());
            h_flex()
                .min_h(px(60.))
                .px(px(16.))
                .py(px(12.))
                .gap(px(12.))
                .rounded(RADIUS)
                .border_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .child(
                    icon("cloud")
                        .flex_none()
                        .size(px(16.))
                        .text_color(p.text_tertiary),
                )
                .child(
                    who(name.into(), shown, cx)
                        .gap(px(2.))
                        .font_family(mono(cx)),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap(px(4.))
                        .child(
                            icon_pill(
                                ("rename-remote", index),
                                "pencil-simple",
                                t("settings.renameRemote"),
                            )
                            .w(px(42.))
                            .on_click(cx.listener(
                                move |_, _, window, cx| {
                                    let (this, old) = (cx.weak_entity(), renamed.clone());
                                    Form::new(t("settings.renameRemote"))
                                        .prompt()
                                        .text("name", t("settings.remoteName"), old.clone())
                                        .open(window, cx, move |values, window, cx| {
                                            let name = values.text("name");
                                            let done = tr!("settings.remoteRenamed", remote = name);
                                            let _ = this.update(cx, |this, cx| {
                                                this.change_remotes(
                                                    done,
                                                    window,
                                                    cx,
                                                    move |repository| {
                                                        repository.rename_remote(&old, &name)
                                                    },
                                                );
                                            });
                                        });
                                },
                            )),
                        )
                        .child(
                            icon_pill(
                                ("move-remote", index),
                                "link",
                                t("settings.changeRemoteUrl"),
                            )
                            .w(px(42.))
                            .on_click(cx.listener(
                                move |_, _, window, cx| {
                                    let (this, name) = (cx.weak_entity(), moved.clone());
                                    Form::new(t("settings.changeRemoteUrl"))
                                        .prompt()
                                        .eyebrow(name.clone())
                                        .text("url", t("settings.remoteUrl"), url.clone())
                                        .open(window, cx, move |values, window, cx| {
                                            let done =
                                                tr!("settings.remoteUrlChanged", remote = name);
                                            let _ = this.update(cx, |this, cx| {
                                                this.change_remotes(
                                                    done,
                                                    window,
                                                    cx,
                                                    move |repository| {
                                                        repository.set_remote_url(
                                                            &name,
                                                            &values.text("url"),
                                                        )
                                                    },
                                                );
                                            });
                                        });
                                },
                            )),
                        )
                        .child(
                            icon_pill(
                                ("remove-remote", index),
                                "trash",
                                t("settings.removeRemote"),
                            )
                            .w(px(42.))
                            .discards()
                            .on_click(cx.listener(
                                move |_, _, window, cx| {
                                    let (this, name) = (cx.weak_entity(), removed.clone());
                                    Question {
                                        title: t("settings.removeRemoteTitle"),
                                        message: tr!("settings.removeRemoteConfirm", remote = name),
                                        action: t("settings.removeRemote"),
                                        danger: true,
                                    }
                                    .ask(
                                        window,
                                        cx,
                                        move |window, cx| {
                                            let done = tr!("settings.remoteRemoved", remote = name);
                                            let _ = this.update(cx, |this, cx| {
                                                this.change_remotes(
                                                    done,
                                                    window,
                                                    cx,
                                                    move |repository| {
                                                        repository.remove_remote(&name)
                                                    },
                                                );
                                            });
                                        },
                                    );
                                },
                            )),
                        ),
                )
                .into_any_element()
        });
        let rows: Vec<_> = rows.collect();
        let list = if rows.is_empty() {
            nothing(t("settings.noRemotes"), cx)
        } else {
            v_flex().gap(px(8.)).children(rows).into_any_element()
        };
        v_flex()
            .gap(px(20.))
            .child(list)
            .child(
                footer(cx).child(
                    h_flex()
                        .when(self.narrow, |this| this.flex_wrap())
                        .gap(px(8.))
                        .child(self.column(&self.remote[0], 1., window, cx))
                        .child(self.column(&self.remote[1], 2., window, cx))
                        .child(
                            primary("add-remote", t("settings.addRemote"))
                                .h(px(36.))
                                .icon(icon("plus"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.add_remote(window, cx)),
                                ),
                        ),
                ),
            )
            .into_any_element()
    }

    fn add_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values = [0, 1, 2].map(|index| self.profile[index].read(cx).value().trim().to_owned());
        let wrong = values
            .iter()
            .enumerate()
            .position(|(index, value)| value.is_empty() || (index == 2 && !value.contains('@')));
        if let Some(index) = wrong {
            return self.profile[index].update(cx, |input, cx| input.focus(window, cx));
        }
        let [label, name, email] = values;
        Preferences::update(cx, |preferences| {
            preferences.profiles.push(GitProfile {
                label,
                name,
                email,
                detected: false,
            });
        });
        for input in &self.profile {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        cx.notify();
    }

    fn use_profile(&mut self, profile: GitProfile, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        self.session.update(cx, |session, cx| {
            let job = move |repository: &Repository| {
                repository.set_identity(&profile.name, &profile.email, IdentityScope::Local)
            };
            session.git(window, cx, job, move |_, _, window, cx| {
                toast(Tone::Success, t("settings.profileApplied"), window, cx);
                cx.emit(SessionEvent::Identity);
                // Reads the session, which is in use here.
                window.defer(cx, move |window, cx| {
                    let _ = this.update(cx, |this, cx| this.read_author(window, cx));
                });
            });
        });
    }

    fn accounts(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let author = self.author.clone();
        let is_author = |profile: &GitProfile| {
            author
                .as_ref()
                .is_some_and(|it| it.name == profile.name && it.email == profile.email)
        };
        let profiles = Preferences::get(cx).profiles.clone();
        let open = self.session.read(cx).repository.is_some();
        let rows = profiles.into_iter().enumerate().map(|(place, profile)| {
            let assigned = is_author(&profile);
            let letter = profile
                .label
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            let applied = profile.clone();
            let detected = profile.detected;
            h_flex()
                .when(self.narrow, |this| this.flex_wrap())
                .min_h(px(64.))
                .px(px(16.))
                .py(px(12.))
                .gap(px(12.))
                .when(assigned, |this| this.bg(p.surface_secondary))
                .child(
                    h_flex()
                        .flex_none()
                        .size(px(36.))
                        .justify_center()
                        .rounded_full()
                        .bg(p.primary_soft)
                        .text_color(p.text_link)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(letter),
                )
                .child(who(
                    profile.label.into(),
                    format!("{} · {}", profile.name, profile.email).into(),
                    cx,
                ))
                .when(detected, |this| {
                    this.child(badge(t("settings.detected"), Tone::Info, cx))
                })
                .map(|this| match assigned {
                    true => this.child(badge(t("settings.assigned"), Tone::Success, cx)),
                    false => this.child(
                        small_pill(("use-profile", place), t("settings.useForRepository"))
                            .disabled(!open)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.use_profile(applied.clone(), window, cx);
                            })),
                    ),
                })
                // The one Git uses now would come back at once.
                .when(!(detected && assigned), |this| {
                    this.child(
                        icon_button(
                            ("delete-profile", place),
                            "trash",
                            t("settings.deleteProfile"),
                        )
                        .h(px(30.))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            Preferences::update(cx, |preferences| {
                                if place < preferences.profiles.len() {
                                    preferences.profiles.remove(place);
                                }
                            });
                            cx.notify();
                        })),
                    )
                })
        });
        let rows: Vec<_> = rows.collect();
        let inputs = self.profile.iter().zip([0.8, 1., 1.2]);
        let inputs = inputs.map(|(input, share)| self.column(input, share, window, cx));
        v_flex()
            .gap(px(20.))
            .child(match rows.is_empty() {
                true => nothing(t("settings.noProfiles"), cx),
                false => group(rows, cx),
            })
            .child(
                footer(cx)
                    .gap(px(16.))
                    .child(
                        h_flex()
                            .when(self.narrow, |this| this.flex_wrap())
                            .gap(px(8.))
                            .children(inputs)
                            .child(
                                primary("add-profile", t("settings.addProfile"))
                                    .h(px(36.))
                                    .icon(icon("plus"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_profile(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .pt(px(16.))
                            .gap(px(16.))
                            .border_t_1()
                            .border_color(p.border_subtle)
                            .child(
                                copy(
                                    t("settings.credentialsTitle"),
                                    t("settings.credentialsHelp"),
                                    cx,
                                )
                                .flex_1(),
                            )
                            .child(
                                pill("reset-vault", t("settings.resetVault"))
                                    .icon(icon("key"))
                                    .on_click(|_, window, cx| reset_credentials(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    // --- Automation ----------------------------------------------------------

    /// The field brings what is out of range back into it when it is left.
    fn change_limit(
        &mut self,
        limit: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let service = Services::get(cx).agents.clone();
        let saved = service.settings().max_concurrent;
        let written = limit.read(cx).value().parse::<usize>();
        match (event, written) {
            (InputEvent::Change, Ok(wanted)) if (1..=32).contains(&wanted) && wanted != saved => {
                if let Err(error) = service.set_concurrency(wanted) {
                    toast_error(&error, window, cx);
                }
            }
            (InputEvent::Blur, Err(_)) => limit.update(cx, |limit, cx| {
                limit.set_value(saved.to_string(), window, cx);
            }),
            _ => {}
        }
    }

    fn step_limit(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let service = Services::get(cx).agents.clone();
        let wanted = service.settings().max_concurrent.saturating_add_signed(by);
        let wanted = wanted.clamp(1, 32);
        if let Err(error) = service.set_concurrency(wanted) {
            return toast_error(&error, window, cx);
        }
        self.limit.update(cx, |limit, cx| {
            limit.set_value(wanted.to_string(), window, cx);
        });
    }

    fn agents(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let service = Services::get(cx).agents.clone();
        let settings = service.settings();
        let on = settings.agents_enabled;
        let toggled = service.clone();
        let enable = switch("agents-on", on, t("agents.featureEnabled"), cx).on_click(cx.listener(
            move |this, _, window, cx| {
                if let Err(error) = toggled.set_enabled(!on) {
                    toast_error(&error, window, cx);
                }
                this.session.update(cx, |_, cx| cx.notify());
            },
        ));
        let root = match settings.worktree_root.as_os_str().is_empty() {
            true => t("agents.notConfigured"),
            false => settings.worktree_root.display().to_string().into(),
        };
        let chosen = service.clone();
        let choose = small_pill("agent-root", t("agents.choose")).on_click(cx.listener(
            move |_, _, window, cx| {
                let (this, service) = (cx.weak_entity(), chosen.clone());
                choose_folder(window, cx, move |root, window, cx| {
                    if let Err(error) = service.set_worktree_root(&root) {
                        toast_error(&error, window, cx);
                    }
                    let _ = this.update(cx, |_, cx| cx.notify());
                });
            },
        ));
        let p = *cx.palette();
        let handle = self.limit.focus_handle(cx);
        let field = NumberInput::new(&self.limit)
            .stepper(false)
            .accessibility_label(t("agents.concurrency"))
            .input(entry(&self.limit, 36., window, cx));
        let step = |name: &'static str, sign: &'static str, by: isize| {
            div()
                .id(name)
                .flex_1()
                .flex()
                .items_center()
                .cursor_pointer()
                .child(icon(sign).size(px(9.)))
                .on_click(cx.listener(move |this, _, window, cx| this.step_limit(by, window, cx)))
        };
        // They are only seen under the pointer.
        let steps = v_flex()
            .absolute()
            .right(px(10.))
            .top(px(6.))
            .bottom(px(6.))
            .w(px(14.))
            .opacity(0.)
            .group_hover("limit", |style| style.opacity(1.))
            .child(step("limit-more", "caret-up", 1))
            .child(step("limit-less", "caret-down", -1));
        let concurrency = ringed(field, px(18.), &handle, window, cx)
            .flex_none()
            .w(px(76.))
            .group("limit")
            .child(steps);
        let mut rows = vec![
            self.setting(
                t("agents.featureEnabled"),
                t("agents.featureEnabledHelp"),
                enable,
                cx,
            ),
            self.setting(t("agents.worktreeRoot"), root, choose, cx),
            self.setting(
                t("agents.concurrency"),
                t("agents.concurrencyHelp"),
                concurrency,
                cx,
            ),
        ];
        let Some(found) = &self.agents else {
            rows.push(
                div()
                    .h(px(64.))
                    .child(crate::ui::loading(t("common.loading"), cx)),
            );
            return group(rows, cx);
        };
        rows.extend(found.iter().enumerate().map(|(index, agent)| {
            let kind = agent.kind;
            let on = settings.enabled_adapters.contains(&kind);
            let service = service.clone();
            let detail = match (agent.available, agent.version.is_empty()) {
                (false, _) => t("agents.cliNotFound"),
                (true, true) => t("agents.detected"),
                (true, false) => agent.version.clone().into(),
            };
            let (state, back, text) = match agent.available {
                true => (t("agents.detected"), p.success_soft, p.success_text),
                false => (t("agents.unavailable"), p.error_soft, p.error_text),
            };
            let toggle = switch(kind.label(), on, kind.label().into(), cx).on_click(cx.listener(
                move |_, _, _, cx| {
                    let enabled = service.settings().enabled_adapters;
                    let wanted = |it: &AgentKind| enabled.contains(it) != (*it == kind);
                    service.set_agents(
                        &AgentKind::ALL
                            .into_iter()
                            .filter(wanted)
                            .collect::<Vec<_>>(),
                    );
                    cx.notify();
                },
            ));
            let state = div()
                .flex_none()
                .px(px(8.))
                .py(px(4.))
                .rounded_full()
                .bg(back)
                .text_size(px(11.))
                .text_color(text)
                .font_weight(FontWeight::MEDIUM)
                .child(state);
            // Between the name and the switch, not next to one of them.
            self.setting(kind.label().into(), detail, state, cx)
                .child(toggle)
                // 1.x had one more line over the agents.
                .when(index == 0, |this| this.min_h(px(65.)))
        }));
        group(rows, cx)
    }

    /// What is on the screen, saved or not.
    fn written_ai_settings(&self, cx: &App) -> AiSettings {
        let mut settings = Services::get(cx).ai.settings();
        settings.provider = self.provider;
        settings.language = self.language;
        settings.model = self.model.read(cx).value().trim().to_owned();
        settings.base_url = self.base_url.read(cx).value().trim().to_owned();
        settings
    }

    fn save_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.written_ai_settings(cx);
        match Services::get(cx).ai.set_settings(settings) {
            Ok(()) => toast(Tone::Success, t("ai.saved"), window, cx),
            Err(error) => toast_error(&error, window, cx),
        }
    }

    fn change_key(&mut self, key: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let service = Services::get(cx).ai.clone();
        let saved = key.is_some();
        let job = move || match key {
            Some(key) => service.set_key(&key),
            None => service.remove_key(),
        };
        cx.work(window, job, move |this, result, window, cx| match result {
            Ok(()) => {
                this.has_key = saved;
                this.key
                    .update(cx, |input, cx| input.set_value("", window, cx));
                let text = if saved {
                    "ai.keySaved"
                } else {
                    "ai.keyRemoved"
                };
                toast(Tone::Success, t(text), window, cx);
                cx.notify();
            }
            Err(error) => toast_error(&error, window, cx),
        });
    }

    /// Tries what is on the screen, without saving it.
    fn test_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.written_ai_settings(cx);
        self.testing = true;
        self.test = Some(t("ai.testing"));
        cx.notify();
        let service = Services::get(cx).ai.clone();
        cx.work(
            window,
            move || service.test_connection(settings),
            |this, result, _, cx| {
                this.testing = false;
                this.test = Some(match result {
                    Ok(_) => t("ai.testOk"),
                    Err(error) => format!(
                        "{}: {}",
                        t("ai.testFailed"),
                        crate::format::error_text(&error)
                    )
                    .into(),
                });
                cx.notify();
            },
        );
    }

    fn ai(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let provider = self.provider;
        let status = match (provider, &self.agents) {
            (AiProvider::OpenCode, Some(agents)) => {
                match agents
                    .iter()
                    .find(|agent| agent.kind == AgentKind::OpenCode && agent.available)
                {
                    Some(agent) => tr!("ai.opencodeDetected", version = agent.version),
                    None => t("ai.opencodeMissing"),
                }
            }
            (AiProvider::OpenCode, None) => t("ai.opencodeHelp"),
            _ => SharedString::default(),
        };
        let providers = vec![
            (AiProvider::OpenCode, t("ai.providerOpencode"), None),
            (AiProvider::OpenAi, t("ai.providerOpenai"), None),
            (AiProvider::Anthropic, t("ai.providerAnthropic"), None),
        ];
        let languages = vec![
            (LanguageChoice::Auto, t("ai.languageAuto"), None),
            (LanguageChoice::En, t("ai.languageEn"), None),
            (LanguageChoice::It, t("ai.languageIt"), None),
        ];
        let (for_provider, for_language) = (cx.weak_entity(), cx.weak_entity());
        // A choice takes the room that its name leaves.
        let choice = |control: AnyElement| div().w_full().min_w(px(240.)).child(control);
        let field = |state: &Entity<InputState>, cx: &App| {
            let input = entry(state, 34.8, window, cx).rounded(RADIUS);
            ringed(input, RADIUS, &state.focus_handle(cx), window, cx)
        };
        let shape = (35., RADIUS, 13.);
        let provider_choice = field_dropdown(
            "ai-provider",
            shape,
            providers,
            &provider,
            move |provider, _, cx| {
                let _ = for_provider.update(cx, |this, cx| {
                    this.provider = provider;
                    this.test = None;
                    cx.notify();
                });
            },
            cx,
        );
        let language_choice = field_dropdown(
            "ai-language",
            shape,
            languages,
            &self.language,
            move |language, _, cx| {
                let _ = for_language.update(cx, |this, cx| {
                    this.language = language;
                    cx.notify();
                });
            },
            cx,
        );
        let model_help = match provider {
            AiProvider::OpenCode => t("ai.modelOpencodeHelp"),
            _ => t("ai.modelHelp"),
        };
        let mut rows = vec![self.setting(
            t("ai.provider"),
            status,
            choice(provider_choice.into_any_element()),
            cx,
        )];
        if provider == AiProvider::OpenAi {
            let input = field(&self.base_url, cx)
                .flex_none()
                .w(px(340.))
                .max_w_full();
            rows.push(self.setting(t("ai.baseUrl"), t("ai.baseUrlHelp"), input, cx));
        }
        let input = field(&self.model, cx).flex_none().w(px(340.)).max_w_full();
        rows.push(self.setting(t("ai.model"), model_help, input, cx));
        if provider != AiProvider::OpenCode {
            let state = if self.has_key {
                "ai.apiKeySaved"
            } else {
                "ai.apiKeyMissing"
            };
            let controls = h_flex()
                .flex_none()
                .max_w_full()
                .flex_wrap()
                .gap(px(8.))
                .child(field(&self.key, cx).w(px(178.5)))
                .child(
                    small_pill("save-key", t("ai.apiKeySave")).on_click(cx.listener(
                        |this, _, window, cx| {
                            let key = this.key.read(cx).value().to_string();
                            this.change_key(Some(key), window, cx);
                        },
                    )),
                )
                .child(
                    small_pill("remove-key", t("ai.apiKeyRemove"))
                        .disabled(!self.has_key)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.change_key(None, window, cx)),
                        ),
                );
            rows.push(self.setting(t("ai.apiKey"), t(state), controls, cx));
        }
        let language = choice(language_choice.into_any_element());
        let none = SharedString::default();
        rows.push(self.setting(t("ai.language"), none, language, cx));
        if provider != AiProvider::OpenCode {
            let button = small_pill("test-ai", t("ai.testConnection"))
                .loading(self.testing)
                .disabled(self.testing)
                .on_click(cx.listener(|this, _, window, cx| this.test_ai(window, cx)));
            let result = self.test.clone().unwrap_or_default();
            let button = div().flex_none().pr(px(8.)).child(button);
            rows.push(self.setting(t("ai.testConnection"), result, button, cx));
        }
        v_flex()
            .gap(px(20.))
            .child(group(rows, cx))
            .child(
                footer(cx).child(
                    h_flex()
                        .gap(px(12.))
                        .child(
                            primary("save-ai", t("ai.save"))
                                .icon(icon("floppy-disk"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.save_ai(window, cx)),
                                ),
                        )
                        .when(provider != AiProvider::OpenCode, |this| {
                            this.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.text_tertiary)
                                    .child(t("ai.apiKeyHelp")),
                            )
                        }),
                ),
            )
            .into_any_element()
    }

    // --- System --------------------------------------------------------------

    fn export_diagnostics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = Services::get(cx);
        let (logs, workspace) = (services.folders.logs(), services.workspace.clone());
        let update = services.updates.state();
        let folder = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let day = jiff::Zoned::now().date().to_string();
        let name = gittree_services::diagnostics::file_name(&day);
        let chosen = cx.prompt_for_new_path(&folder, Some(&name));
        self.exporting = true;
        self.diagnostics = Some(t("settings.exportingDiagnostics"));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Ok(Ok(Some(target))) = chosen else {
                    (this.exporting, this.diagnostics) = (false, None);
                    return cx.notify();
                };
                let job = move || {
                    let git = installed_git_version()
                        .map(|it| it.to_string())
                        .unwrap_or_default();
                    let paths: Vec<_> = workspace.entries().into_iter().map(|it| it.path).collect();
                    gittree_services::diagnostics::export(&target, &logs, &git, &update, &paths)
                };
                cx.work(window, job, |this, result, window, cx| {
                    let (tone, text) = match result {
                        Ok(()) => (Tone::Success, t("settings.diagnosticsExported")),
                        Err(error) => (Tone::Error, crate::format::error_text(&error).into()),
                    };
                    (this.exporting, this.diagnostics) = (false, Some(text.clone()));
                    toast(tone, text, window, cx);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn about(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let state = &self.session.read(cx).update;
        let failed = state.error.as_ref().map(|error| match state.status {
            UpdateStatus::Downloaded => tr!("updates.failed", error = error),
            _ => error.clone().into(),
        });
        let available = state
            .available
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        let (name, label, text) = match &state.status {
            UpdateStatus::Disabled => (
                "arrows-clockwise",
                t("settings.checkUpdate"),
                t("settings.updateUnavailable"),
            ),
            UpdateStatus::Idle => (
                "arrows-clockwise",
                t("settings.checkUpdate"),
                t("settings.upToDate"),
            ),
            UpdateStatus::Checking => (
                "arrows-clockwise",
                t("settings.checking"),
                t("settings.checking"),
            ),
            UpdateStatus::Available => (
                "download-simple",
                t("settings.downloadUpdate"),
                format!("{} ({available})", t("settings.updateAvailable")).into(),
            ),
            UpdateStatus::Downloading(progress) => (
                "download-simple",
                t("settings.downloading"),
                format!("{} {progress}%", t("settings.downloading")).into(),
            ),
            UpdateStatus::Downloaded => {
                let (icon, _) = update_action(state.package);
                let (label, text) = match state.package.is_system_package() {
                    true => ("updates.installPackage", update_ready(state.package)),
                    false => ("settings.installUpdate", t("settings.updateReady")),
                };
                (icon, t(label), text)
            }
            UpdateStatus::Installing => {
                ("package", t("updates.installing"), t("updates.installing"))
            }
        };
        let busy = matches!(
            state.status,
            UpdateStatus::Checking | UpdateStatus::Downloading(_) | UpdateStatus::Installing
        );
        let next = matches!(
            state.status,
            UpdateStatus::Available | UpdateStatus::Downloaded
        );
        let blocked = busy || state.status == UpdateStatus::Disabled;
        let update = small_pill("check-update", label)
            .icon(icon(name))
            .loading(busy)
            .disabled(blocked)
            .on_click(cx.listener(move |_, _, window, cx| {
                if next {
                    return continue_update(window, cx);
                }
                let updates = Services::get(cx).updates.clone();
                cx.work(
                    window,
                    move || updates.check(),
                    |_, checked, window, cx| {
                        if let Err(error) = checked {
                            toast_error(&error, window, cx);
                        }
                    },
                );
            }));
        let note = |text: SharedString| {
            div()
                .min_w_0()
                .text_size(px(12.))
                .text_color(p.text_secondary)
                .child(text)
        };
        v_flex()
            .gap(px(12.))
            .text_size(px(12.))
            .line_height(px(18.6))
            .text_color(p.text_secondary)
            .when_some(self.git_warning.clone(), |this, text| {
                this.child(div().text_color(p.warning_text).child(text))
            })
            .child(t("settings.aboutDescription"))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .child(t("settings.aboutCreatedBy"))
                    .child(
                        div()
                            .text_color(p.text_primary)
                            .font_weight(FontWeight::BOLD)
                            .child("Lorenzo Giannoccaro"),
                    )
                    .child("<lorenzo.giannoccaro998@gmail.com>"),
            )
            .child(
                reachable(div().id("repository-link"), cx)
                    .text_color(p.text_link)
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .child("github.com/giannoccarol/gittree")
                    .on_click(|_, _, cx| cx.open_url("https://github.com/giannoccarol/gittree")),
            )
            .child(
                h_flex()
                    .mt(px(8.))
                    .min_h(px(44.))
                    .gap(px(12.))
                    .child(update)
                    .child(note(failed.unwrap_or(text))),
            )
            .when(!self.about_only, |this| {
                this.child(
                    h_flex()
                        .mt(px(8.))
                        .min_h(px(44.))
                        .gap(px(12.))
                        .child(
                            small_pill("export-diagnostics", t("settings.exportDiagnostics"))
                                .icon(icon("file-zip"))
                                .disabled(self.exporting)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.export_diagnostics(window, cx);
                                })),
                        )
                        .children(self.diagnostics.clone().map(note)),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .line_height(px(17.05))
                        .text_color(p.text_tertiary)
                        .child(t("settings.exportDiagnosticsHelp")),
                )
            })
            .into_any_element()
    }
}

fn reset_credentials(window: &mut Window, cx: &mut App) {
    Question {
        title: t("settings.vaultResetTitle"),
        message: t("settings.vaultResetConfirm"),
        action: t("settings.vaultResetAction"),
        danger: true,
    }
    .ask(window, cx, |window, cx| {
        let hosting = Services::get(cx).hosting.clone();
        Session::global(cx).update(cx, |_, cx| {
            cx.work(
                window,
                move || hosting.reset(),
                |_, result, window, cx| match result {
                    Ok(()) => {
                        toast(Tone::Success, t("settings.vaultResetDone"), window, cx);
                        cx.emit(SessionEvent::Accounts);
                    }
                    Err(error) => toast_error(&error, window, cx),
                },
            );
        });
    });
}

/// Name and explanation of a setting.
fn copy(title: SharedString, detail: SharedString, cx: &App) -> Div {
    let word = detail.is_empty() && !title.contains(' ');
    v_flex()
        .min_w_0()
        // A word alone never breaks. Below it stays the room of a detail.
        .when(word, |this| this.whitespace_nowrap().pb(px(4.)))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::BOLD)
                .child(title),
        )
        .when(!detail.is_empty(), |this| {
            this.child(
                div()
                    .mt(px(4.))
                    .max_w(px(520.))
                    .text_size(px(11.))
                    .line_height(px(15.4))
                    .text_color(cx.palette().text_tertiary)
                    .child(detail),
            )
        })
}

/// A remote or an author, with what belongs to it below.
fn who(name: SharedString, detail: SharedString, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .min_w(px(120.))
        .child(
            div()
                .truncate()
                .font_family(mono(cx))
                .text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .child(name),
        )
        .child(
            div()
                .truncate()
                .text_size(px(10.))
                .text_color(cx.palette().text_tertiary)
                .child(detail),
        )
}

/// A card among others. Its edge says whether it is the chosen one, and it rises
/// a little under the pointer.
fn choosable(
    id: &'static str,
    card: Stateful<Div>,
    selected: bool,
    edge: Hsla,
    cx: &App,
) -> impl IntoElement + use<> {
    let p = *cx.palette();
    reacting(id, card.cursor_pointer(), move |card, touched| {
        let line = BoxShadow::new(px(0.), px(0.), p.border_focus).spread_radius(px(1.));
        card.top(px(-touched.color)).map(|this| match selected {
            true => this.border_color(p.border_focus).shadow(vec![line]),
            false => this.border_color(mix(edge, p.border_strong, touched.color)),
        })
    })
}

/// Rows with a line between them.
fn group(rows: Vec<Div>, cx: &App) -> AnyElement {
    let p = *cx.palette();
    let last = rows.len().saturating_sub(1);
    let rows = rows.into_iter().enumerate().map(|(index, row)| {
        // The corners of the box do not cut what is in it.
        let round = RADIUS_PANEL - px(1.);
        row.when(index > 0, |this| {
            this.border_t_1().border_color(p.border_subtle)
        })
        .when(index == 0, |this| this.rounded_t(round))
        .when(index == last, |this| this.rounded_b(round))
    });
    v_flex()
        .rounded(RADIUS_PANEL)
        .border_1()
        .border_color(p.border_subtle)
        .children(rows)
        .into_any_element()
}

fn footer(cx: &App) -> Div {
    let p = cx.palette();
    v_flex()
        .p(px(16.))
        .rounded(RADIUS_PANEL)
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
}

fn nothing(text: SharedString, cx: &App) -> AnyElement {
    h_flex()
        .px(px(20.))
        .py(px(32.))
        .justify_center()
        .text_size(px(12.))
        .text_color(cx.palette().text_tertiary)
        .child(text)
        .into_any_element()
}

fn entry(state: &Entity<InputState>, height: f32, window: &Window, cx: &App) -> Input {
    text_field(state, height, None, window, cx)
        .rounded_full()
        .text_size(px(13.))
}

impl Settings {
    fn setting(
        &self,
        title: SharedString,
        detail: SharedString,
        control: impl IntoElement,
        cx: &App,
    ) -> Div {
        h_flex()
            .w_full()
            .min_h(px(64.))
            .px(px(20.))
            .py(px(12.))
            .gap(px(12.))
            .justify_between()
            // The control goes under its name in a narrow window.
            .when(self.narrow, |this| this.flex_wrap())
            .child(copy(title, detail, cx))
            .child(control)
    }

    /// A field that takes its share of a row.
    fn column(&self, state: &Entity<InputState>, share: f32, window: &Window, cx: &App) -> Div {
        let input = entry(state, 36., window, cx);
        ringed(input, px(18.), &state.focus_handle(cx), window, cx)
            .flex_basis(px(0.))
            .flex_grow(share)
            .min_w(px(if self.narrow { 160. } else { 0. }))
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.narrow = self.fitting(window).width < px(760.);
        let pages = PAGES.iter().flat_map(|(_, pages)| pages.iter());
        let (_, name, title) = pages
            .clone()
            .find(|page| page.0 == self.page)
            .copied()
            .unwrap_or(PAGES[0].1[0]);
        let help = match self.page {
            Page::Appearance => t("settings.appearanceHelp"),
            Page::Toolbar => t("settings.toolbarHelp"),
            Page::Shortcuts => t("settings.shortcutsHelp"),
            Page::AutoFetch => t("settings.autoFetchHelp"),
            Page::Remotes => t("settings.remotesHelp"),
            Page::Accounts => t("settings.accountsHelp"),
            Page::Agents => t("agents.settingsHelp"),
            Page::Ai => t("ai.settingsHelp"),
            Page::About => format!(
                "GitTree {} — Beta",
                Services::get(cx).updates.state().current
            )
            .into(),
        };
        let body = match self.page {
            Page::Appearance => self.appearance(cx),
            Page::Toolbar => self.toolbar(cx),
            Page::Shortcuts => self.shortcuts(cx),
            Page::AutoFetch => self.auto_fetch(cx),
            Page::Remotes => self.remotes(window, cx),
            Page::Accounts => self.accounts(window, cx),
            Page::Agents => self.agents(window, cx),
            Page::Ai => self.ai(window, cx),
            Page::About => self.about(cx),
        };
        let heading = topic(
            name,
            t(title),
            div()
                // A number of a version, as 1.x wrote it.
                .when(self.page == Page::About, |this| this.font_family(mono(cx)))
                .child(help),
            cx,
        );
        // The border of the dialog is not part of its content.
        let height = self.fitting(window).height - px(2.);
        v_flex()
            .relative()
            .w_full()
            // The dialog would let it grow with its content and scroll.
            .h(height)
            .rounded(RADIUS_COVER - px(1.))
            .on_drag_move(cx.listener(Self::resize))
            .child(page_head(t("settings.eyebrow"), t("settings.title"), cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .when(!self.about_only, |this| this.child(self.navigation(cx)))
                    .child(
                        div().flex_1().min_w_0().h_full().child(
                            div()
                                .id("settings-page")
                                .size_full()
                                .p(px(32.))
                                .child(enter(
                                    ("settings", self.visits),
                                    point(px(0.), px(6.)),
                                    v_flex()
                                        .w_full()
                                        .max_w(px(680.))
                                        .mx_auto()
                                        .gap(px(20.))
                                        .child(heading)
                                        .child(body),
                                ))
                                .overflow_y_scrollbar(),
                        ),
                    ),
            )
            .child(grip(CORNER, true, cx))
    }
}
