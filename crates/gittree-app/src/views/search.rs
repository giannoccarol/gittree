//! Search over branches, commits, files, repositories and commands.

use gittree_core::git::BranchKind;
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, FontWeight, HighlightStyle, KeyDownEvent, ScrollHandle, SharedString,
    StyledText, WeakEntity, Window, div, px, relative,
};
use gpui_component::dialog::DialogEntrance;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{WindowExt, h_flex, v_flex};
use std::path::PathBuf;

use super::menus;
use crate::assets::icon;
use crate::format::{date, short_hash};
use crate::i18n::{language, t};
use crate::preferences::WorkspaceMode;
use crate::services::Services;
use crate::session::{RemoteAction, Session, Target};
use crate::theme::{ActivePalette, FONT_CAPTION, Height, RADIUS, RADIUS_COVER};
use crate::ui::motion::mix;
use crate::ui::{Disableable, Tone, ground, reacting, small_pill, toast, toast_error};
use crate::work::Work;

/// Results shown for each group; a longer query finds the others.
const GROUP: usize = 60;

#[derive(Clone)]
enum Action {
    Checkout(BranchKind, String),
    Commit(String),
    File(String, bool),
    Repository(PathBuf),
    Remote(RemoteAction),
    NewBranch,
}

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Branch,
    Commit,
    File,
    Tag,
    Repository,
    Action,
}

impl Group {
    const ALL: [Self; 6] = [
        Self::Branch,
        Self::Commit,
        Self::File,
        Self::Tag,
        Self::Repository,
        Self::Action,
    ];

    /// Icon, title and name in a `type:` filter.
    fn look(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Branch => ("git-branch", "search.branches", "branch"),
            Self::Commit => ("git-commit", "search.commits", "commit"),
            Self::File => ("file-code", "search.files", "file"),
            Self::Tag => ("tag", "sidebar.tags", "tag"),
            Self::Repository => ("folder-simple", "search.repositories", "repo"),
            Self::Action => ("command", "search.actions", "action"),
        }
    }
}

#[derive(Clone)]
struct Item {
    group: Group,
    label: String,
    note: String,
    detail: String,
    action: Action,
}

struct Search {
    input: Entity<InputState>,
    items: Vec<Item>,
    results: Vec<Item>,
    /// Nothing before an arrow key: Enter alone must not check out a branch.
    selected: Option<usize>,
    asking: bool,
    scroll: ScrollHandle,
}

/// The search that is on screen, if there is one.
struct Opened(WeakEntity<Search>);

impl gpui::Global for Opened {}

pub fn open(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        // The same key closes it.
        let open = cx.try_global::<Opened>();
        if open.is_some_and(|open| open.0.upgrade().is_some()) {
            window.close_dialog(cx);
        }
        return;
    }
    let view = cx.new(|cx| Search::new(window, cx));
    cx.set_global(Opened(view.downgrade()));
    let input = view.read(cx).input.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let p = cx.palette();
        let mut shadow = p.shadow(Height::High);
        shadow.insert(0, ground(cx));
        dialog
            .w(px(640.))
            .margin_top(window.viewport_size().height * 0.14)
            .line_height(relative(1.45))
            .rounded(RADIUS_COVER)
            .border_color(p.border_default)
            .shadow(shadow)
            .close_button(false)
            .entrance(DialogEntrance::FadeSlide)
            .on_ok(|_, _, _| false)
            .p(px(0.))
            .child(view.clone())
    });
    window.defer(cx, move |window, cx| {
        input.update(cx, |input, cx| input.focus(window, cx));
    });
}

impl Search {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("search.placeholder")));
        cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.selected = None;
                    this.search(cx);
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(selected) = this.selected {
                        this.choose(selected, window, cx);
                    }
                }
                _ => {}
            },
        )
        .detach();
        let session = Session::global(cx).read(cx);
        let repository = session.repository.clone();
        let mut items = Vec::new();
        for branch in &session.branches.branches {
            items.push(Item {
                group: Group::Branch,
                label: branch.name.clone(),
                note: String::new(),
                detail: match branch.kind {
                    BranchKind::Local if branch.current => t("search.currentBranch").to_string(),
                    BranchKind::Local => t("sidebar.local").to_string(),
                    BranchKind::Remote => t("sidebar.remote").to_string(),
                },
                action: Action::Checkout(branch.kind, branch.name.clone()),
            });
        }
        let files = session.worktree.iter().flat_map(|tree| &tree.files);
        items.extend(files.map(|file| Item {
            group: Group::File,
            label: file.path.clone(),
            note: match file.worktree {
                ' ' => file.index.to_string(),
                letter => letter.to_string(),
            },
            detail: t("statusBar.modified").to_string(),
            action: Action::File(file.path.clone(), !file.unstaged()),
        }));
        items.extend(session.tags.iter().map(|tag| Item {
            group: Group::Tag,
            label: tag.name.clone(),
            note: short_hash(&tag.commit).to_owned(),
            detail: date(tag.date),
            action: Action::Commit(tag.commit.clone()),
        }));
        items.extend(session.entries.iter().map(|entry| Item {
            group: Group::Repository,
            label: entry.name.clone(),
            note: entry.path.display().to_string(),
            detail: String::new(),
            action: Action::Repository(entry.path.clone()),
        }));
        let commands = [
            ("actions.fetch", Action::Remote(RemoteAction::Fetch)),
            ("actions.pull", Action::Remote(RemoteAction::Pull)),
            ("actions.push", Action::Remote(RemoteAction::Push)),
            ("actions.createBranch", Action::NewBranch),
        ];
        if repository.is_some() {
            items.extend(commands.into_iter().map(|(key, action)| Item {
                group: Group::Action,
                label: t(key).to_string(),
                note: String::new(),
                detail: String::new(),
                action,
            }));
        }
        if let Some(repository) = repository {
            cx.work(
                window,
                move || repository.log(None, 500),
                |this, commits, _, cx| {
                    this.items
                        .extend(commits.unwrap_or_default().into_iter().map(|commit| Item {
                            group: Group::Commit,
                            label: commit.subject.clone(),
                            note: short_hash(&commit.hash).to_owned(),
                            detail: format!("{} — {}", commit.author_name, date(commit.date)),
                            action: Action::Commit(commit.hash.clone()),
                        }));
                    this.search(cx);
                },
            );
        }
        Self {
            input,
            items,
            results: Vec::new(),
            selected: None,
            asking: false,
            scroll: ScrollHandle::new(),
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_lowercase();
        self.results = find(&self.items, &query);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.results.len().saturating_sub(1);
        let selected = match event.keystroke.key.as_str() {
            "down" => self.selected.map_or(0, |selected| (selected + 1).min(last)),
            "up" => self.selected.unwrap_or_default().saturating_sub(1),
            _ => return,
        };
        cx.stop_propagation();
        if self.results.is_empty() {
            return;
        }
        self.selected = Some(selected);
        // Titles of the groups are rows too.
        let titles = self.results[..=selected]
            .chunk_by(|a, b| a.group == b.group)
            .count();
        self.scroll.scroll_to_item(selected + titles);
        cx.notify();
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.results.get(index).cloned() else {
            return;
        };
        window.close_dialog(cx);
        window.defer(cx, move |window, cx| {
            let session = Session::global(cx);
            match item.action {
                Action::Checkout(kind, name) => {
                    session.update(cx, |session, cx| session.checkout(kind, name, window, cx));
                }
                Action::Commit(hash) => menus::show_commit(hash, window, cx),
                Action::File(path, staged) => session.update(cx, |session, cx| {
                    session.set_mode(WorkspaceMode::Changes, window, cx);
                    session.inspect(Target::WorkingFile { path, staged }, cx);
                }),
                Action::Repository(path) => {
                    session.update(cx, |session, cx| session.select_tab(&path, window, cx));
                }
                Action::Remote(action) => {
                    session.update(cx, |session, cx| session.remote(action, window, cx));
                }
                Action::NewBranch => menus::new_branch(window, cx),
            }
        });
    }

    fn ask_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = Session::global(cx).read(cx).repository.clone() else {
            return;
        };
        let question = self.input.read(cx).value().trim().to_owned();
        if question.chars().count() < 3 {
            return toast(Tone::Warning, t("search.aiQueryShort"), window, cx);
        }
        self.asking = true;
        cx.notify();
        let ai = Services::get(cx).ai.clone();
        let job = move || ai.search_history(&repository, &question, language());
        cx.work(window, job, |this, matches, window, cx| {
            this.asking = false;
            match matches {
                Ok(matches) => {
                    if matches.is_empty() {
                        toast(Tone::Warning, t("search.aiNoMatches"), window, cx);
                    }
                    let found = matches.into_iter().map(|found| Item {
                        group: Group::Commit,
                        label: found.commit.subject.clone(),
                        note: short_hash(&found.commit.hash).to_owned(),
                        detail: found.reason,
                        action: Action::Commit(found.commit.hash.clone()),
                    });
                    this.results = found.collect();
                    this.selected = None;
                }
                Err(error) => toast_error(&error, window, cx),
            }
            cx.notify();
        });
    }

    fn row(
        &self,
        index: usize,
        item: &Item,
        query: &str,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let marks = HighlightStyle {
            color: Some(p.text_link),
            ..Default::default()
        };
        // Positions in the lower case text are only valid for ASCII.
        let lower = match item.label.is_ascii() && !query.is_empty() {
            true => item.label.to_ascii_lowercase(),
            false => String::new(),
        };
        let found = lower.match_indices(query).filter(|_| !lower.is_empty());
        let found: Vec<_> = found
            .map(|(start, found)| (start..start + found.len(), marks))
            .collect();
        let label = StyledText::new(item.label.clone()).with_highlights(found);
        let selected = Some(index) == self.selected;
        let row = h_flex()
            .id(("result", index))
            .w_full()
            .flex_none()
            .min_h(px(48.))
            .p(px(8.))
            .gap(px(12.))
            .rounded(RADIUS)
            .cursor_pointer()
            .child(
                h_flex()
                    .flex_none()
                    .size(px(32.))
                    .justify_center()
                    .rounded(px(10.))
                    .bg(p.surface_secondary)
                    .text_color(p.text_secondary)
                    .child(icon(item.group.look().0).size(px(17.))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(label),
                    )
                    .when(!item.note.is_empty(), |this| {
                        this.child(
                            div()
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(p.text_tertiary)
                                .child(item.note.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(px(260.))
                    .truncate()
                    .text_size(px(10.5))
                    .text_color(p.text_tertiary)
                    .child(item.detail.clone()),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.choose(index, window, cx)));
        reacting(("result-touch", index), row, move |row, touched| {
            row.bg(match selected {
                true => p.surface_hover,
                false => mix(p.surface_primary, p.surface_hover, touched.color),
            })
        })
        .shift(3.)
    }
}

/// Plain text looks everywhere; `author:`, `branch:`, `file:`, `message:` and
/// `type:` look in one place.
fn find(items: &[Item], query: &str) -> Vec<Item> {
    if query.is_empty() {
        return Vec::new();
    }
    let has = |text: &str, wanted: &str| text.to_lowercase().contains(wanted);
    let matches = |item: &Item| {
        let (key, value) = query.split_once(':').unwrap_or_default();
        let value = value.trim();
        match key {
            _ if value.is_empty() => {}
            "branch" => return item.group == Group::Branch && has(&item.label, value),
            "author" => return item.group == Group::Commit && has(&item.detail, value),
            "file" => return item.group == Group::File && has(&item.label, value),
            "message" => return item.group == Group::Commit && has(&item.label, value),
            "type" => return item.group.look().2 == value,
            _ => {}
        }
        has(&item.label, query) || has(&item.note, query) || has(&item.detail, query)
    };
    let group = |group| {
        items
            .iter()
            .filter(move |item| item.group == group && matches(item))
    };
    Group::ALL
        .into_iter()
        .flat_map(|name| group(name).take(GROUP))
        .cloned()
        .collect()
}

impl Render for Search {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let query = self.input.read(cx).value().trim().to_lowercase();
        let open = Session::global(cx).read(cx).repository.is_some();
        let mut rows = Vec::new();
        let mut group = None;
        for (index, item) in self.results.iter().enumerate() {
            if group != Some(item.group) {
                group = Some(item.group);
                let title = t(item.group.look().1).to_uppercase();
                let title = h_flex()
                    .flex_none()
                    .h(px(28.))
                    .px(px(8.))
                    .font_family(FONT_CAPTION)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(9.5))
                    .text_color(p.text_tertiary)
                    .child(title);
                rows.push(title.into_any_element());
            }
            rows.push(self.row(index, item, &query, cx).into_any_element());
        }
        let label: SharedString = t(if self.asking {
            "search.aiSearching"
        } else {
            "search.aiSearch"
        });
        v_flex()
            .on_key_down(cx.listener(Self::key))
            .child(
                h_flex()
                    .h(px(58.))
                    .px(px(16.))
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(
                        icon("magnifying-glass")
                            .size(px(20.))
                            .text_color(p.text_tertiary),
                    )
                    .child(
                        div().flex_1().child(
                            Input::new(&self.input)
                                .text_size(px(14.))
                                .appearance(false)
                                .px_0()
                                .cleanable(true),
                        ),
                    )
                    .child(
                        small_pill("ask-ai", label)
                            .icon(icon("sparkle"))
                            .loading(self.asking)
                            .disabled(!open || self.asking)
                            .on_click(cx.listener(|this, _, window, cx| this.ask_ai(window, cx))),
                    )
                    .child(super::shell::key_hint("Esc".to_owned(), cx)),
            )
            .when(rows.is_empty() && !query.is_empty(), |this| {
                this.child(
                    div()
                        .p(px(40.))
                        .text_center()
                        .text_size(px(12.))
                        .text_color(p.text_tertiary)
                        .child(t("search.empty")),
                )
            })
            .when(!rows.is_empty(), |this| {
                this.child(
                    v_flex()
                        .id("results")
                        .track_scroll(&self.scroll)
                        .max_h(px(460.))
                        .overflow_y_scroll()
                        .p(px(8.))
                        .children(rows),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_can_name_the_field() {
        let item = |group, label: &str, detail: &str| Item {
            group,
            label: label.to_owned(),
            note: String::new(),
            detail: detail.to_owned(),
            action: Action::NewBranch,
        };
        let items = [
            item(Group::Commit, "Fix main menu", "Ada — 1/2/24"),
            item(Group::Branch, "main", "Local"),
            item(Group::File, "src/main.rs", "Modified"),
        ];
        let labels = |query: &str| {
            find(&items, query)
                .into_iter()
                .map(|item| item.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(labels("main"), ["main", "Fix main menu", "src/main.rs"]);
        assert_eq!(labels("author:ada"), ["Fix main menu"]);
        assert_eq!(labels("type:branch"), ["main"]);
        assert_eq!(labels("file: main"), ["src/main.rs"]);
        assert!(labels("").is_empty());
    }
}
