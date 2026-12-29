//! First screen, and the ways to add repositories.

use gittree_services::registry::RepositoryEntry;
use gittree_services::scanner::scan_repositories;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, SharedString, UniformListScrollHandle, Window,
    div, px, uniform_list,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{WindowExt, h_flex, v_flex};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::menus::choose_folder;
use crate::assets::icon;
use crate::format::folder_name;
use crate::i18n::t;
use crate::preferences::Preferences;
use crate::services::Services;
use crate::session::Session;
use crate::theme::{ActivePalette, RADIUS, RADIUS_PANEL, mono};
use crate::tr;
use crate::ui::{
    Disableable, Form, Tone, badge, card, checkbox, empty_state, eyebrow, list_row, pill, primary,
    secondary_text, show_view, small_pill, spinner, toast, toast_error, with_height,
};
use crate::work::Work;

pub fn welcome(_: &mut Window, cx: &mut App) -> AnyElement {
    let p = *cx.palette();
    let entries = Session::global(cx).read(cx).entries.clone();
    let recent = entries
        .iter()
        .take(8)
        .enumerate()
        .map(|(index, entry)| recent_row(index, entry, cx));
    let recent: Vec<_> = recent.collect();
    let done = Preferences::get(cx).onboarding.clone();
    let steps = [
        ("onboarding.open", done.opened),
        ("onboarding.branch", done.branch),
        ("onboarding.commit", done.commit),
    ];
    let all_done = steps.iter().all(|(_, done)| *done);
    let steps: Vec<_> = steps
        .into_iter()
        .map(|(key, done)| {
            let name = if done { "check-circle" } else { "circle" };
            let color = if done { p.success } else { p.text_tertiary };
            h_flex()
                .gap(px(8.))
                .when(done, |this| this.text_color(p.text_tertiary))
                .child(icon(name).size(px(16.)).text_color(color))
                .child(t(key))
        })
        .collect();
    let content = v_flex()
        .w(px(620.))
        .max_w_full()
        .p(px(36.))
        .gap(px(20.))
        .rounded(RADIUS_PANEL)
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_primary)
        .child(
            h_flex()
                .gap(px(20.))
                .child(
                    gpui::img("icon.png")
                        .flex_none()
                        .size(px(76.))
                        .rounded(px(18.)),
                )
                .child(
                    v_flex()
                        .min_w_0()
                        .gap(px(4.))
                        .child(eyebrow(t("welcome.eyebrow").to_uppercase(), cx))
                        .child(
                            div()
                                .text_size(px(30.))
                                .line_height(px(36.))
                                .font_weight(FontWeight::BOLD)
                                .child("GitTree"),
                        )
                        .child(secondary_text(t("welcome.subtitle"), cx)),
                ),
        )
        .child(
            h_flex()
                .gap(px(10.))
                .child(
                    primary("open-repository", t("welcome.open"))
                        .h(px(40.))
                        .icon(icon("folder-open"))
                        .on_click(|_, window, cx| add_repository(window, cx)),
                )
                .child(
                    pill("clone-repository", t("welcome.clone"))
                        .h(px(40.))
                        .icon(icon("download-simple"))
                        .on_click(|_, window, cx| clone_repository(window, cx)),
                ),
        )
        .when(!recent.is_empty(), |this| {
            this.child(
                v_flex()
                    .gap(px(6.))
                    .child(eyebrow(t("welcome.recent").to_uppercase(), cx))
                    .children(recent),
            )
        })
        .when(!all_done, |this| {
            this.child(
                card(cx)
                    .gap(px(8.))
                    .bg(p.surface_secondary)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("onboarding.title")),
                    )
                    .children(steps),
            )
        });
    div()
        .id("welcome")
        .flex_1()
        .min_h_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .child(content)
        .into_any_element()
}

fn recent_row(index: usize, entry: &RepositoryEntry, cx: &App) -> impl IntoElement + use<> {
    let p = *cx.palette();
    let path = entry.path.clone();
    list_row(("recent", index), false, cx)
        .h(px(44.))
        .px(px(10.))
        .gap(px(10.))
        .child(
            icon("folder-simple")
                .size(px(16.))
                .text_color(p.text_tertiary),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(entry.name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(px(11.))
                        .text_color(p.text_tertiary)
                        .child(entry.path.display().to_string()),
                ),
        )
        .on_click(move |_, window, cx| {
            Session::global(cx).update(cx, |session, cx| session.open(&path, window, cx));
        })
}

/// Lets the user choose between one repository, a clone and a search.
/// The dialog of the system, without the other ways to add a repository.
pub fn open_folder(window: &mut Window, cx: &mut App) {
    choose_folder(window, cx, |path, window, cx| add(vec![path], window, cx));
}

pub fn add_repository(window: &mut Window, cx: &mut App) {
    crate::ui::show_dialog(None, t("discovery.title"), 560., window, cx, |_, cx| {
        let option = |id: &'static str, name: &'static str, title: &str, help: &str| {
            let p = *cx.palette();
            h_flex()
                .id(id)
                .p(px(14.))
                .gap(px(14.))
                .rounded(RADIUS)
                .border_1()
                .border_color(p.border_default)
                .cursor_pointer()
                .hover(move |style| style.bg(p.surface_hover).border_color(p.border_strong))
                .child(icon(name).size(px(22.)).text_color(p.text_link))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(title)))
                        .child(secondary_text(t(help), cx).text_size(px(12.))),
                )
                .child(
                    icon("caret-right")
                        .size(px(14.))
                        .text_color(p.text_tertiary),
                )
        };
        v_flex()
            .gap(px(10.))
            .child(
                option(
                    "single",
                    "folder-open",
                    "discovery.single",
                    "discovery.singleHelp",
                )
                .on_click(|_, window, cx| {
                    window.close_dialog(cx);
                    open_folder(window, cx);
                }),
            )
            .child(
                option(
                    "clone",
                    "download-simple",
                    "discovery.clone",
                    "discovery.cloneHelp",
                )
                .on_click(|_, window, cx| {
                    window.close_dialog(cx);
                    clone_repository(window, cx);
                }),
            )
            .child(
                option("scan", "folders", "discovery.scan", "discovery.scanHelp").on_click(
                    |_, window, cx| {
                        window.close_dialog(cx);
                        choose_folder(window, cx, scan);
                    },
                ),
            )
            .into_any_element()
    });
}

fn add(paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    Session::global(cx).update(cx, |session, cx| session.add(paths, window, cx));
}

pub fn clone_repository(window: &mut Window, cx: &mut App) {
    Form::new(t("clone.title"))
        .eyebrow(t("welcome.clone"))
        .action(t("clone.next"))
        .text("url", t("clone.urlLabel"), "")
        .placeholder("https://github.com/user/repo.git")
        .code()
        .open(window, cx, |values, window, cx| {
            let url = values.text("url");
            if let Err(error) = gittree_core::git::validate_clone_url(&url) {
                return toast_error(&error, window, cx);
            }
            choose_folder(window, cx, move |parent, window, cx| {
                toast(Tone::Info, t("feedback.cloning"), window, cx);
                let workspace = Services::get(cx).workspace.clone();
                Session::global(cx).update(cx, |_, cx| {
                    let job = move || workspace.clone_repository(&url, &parent);
                    cx.work(window, job, |session, cloned, window, cx| match cloned {
                        Ok(path) => {
                            toast(Tone::Success, t("feedback.cloneComplete"), window, cx);
                            session.add(vec![path], window, cx);
                        }
                        Err(error) => toast_error(&error, window, cx),
                    });
                });
            });
        });
}

struct Found {
    path: PathBuf,
    name: SharedString,
    location: SharedString,
    known: bool,
}

struct Scan {
    root: SharedString,
    found: Vec<Found>,
    selected: HashSet<PathBuf>,
    visible: Vec<usize>,
    filter: Entity<InputState>,
    checked: usize,
    end: Option<SharedString>,
    cancel: Arc<AtomicBool>,
    scroll: UniformListScrollHandle,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn scan(root: PathBuf, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Scan::new(root, window, cx));
    show_view(
        Some(t("discovery.title")),
        t("discovery.results"),
        680.,
        view,
        window,
        cx,
    );
}

impl Scan {
    fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t("discovery.search")));
        cx.subscribe(&filter, |this: &mut Self, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter(cx);
            }
        })
        .detach();
        let known: HashSet<PathBuf> = Session::global(cx)
            .read(cx)
            .entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = async_channel::unbounded::<(usize, Option<PathBuf>)>();
        let (folder, stop) = (root.clone(), cancel.clone());
        let job = move || {
            scan_repositories(&folder, &stop, |progress| {
                // Not every folder: only what changes on screen.
                if progress.found.is_some() || progress.scanned_directories.is_multiple_of(50) {
                    let found = progress.found.map(ToOwned::to_owned);
                    let _ = sender.send_blocking((progress.scanned_directories, found));
                }
            })
        };
        cx.work(window, job, |this, result, _, cx| {
            this.end = Some(match result {
                Ok(result) if result.canceled => t("discovery.canceled"),
                Ok(result) => tr!(
                    "discovery.complete",
                    repositories = result.repositories.len(),
                    directories = result.scanned_directories
                ),
                Err(error) => crate::format::error_text(&error).into(),
            });
            cx.notify();
        });
        cx.spawn(async move |this, cx| {
            while let Ok((checked, found)) = receiver.recv().await {
                let updated = this.update(cx, |this, cx| {
                    this.checked = checked;
                    if let Some(path) = found {
                        let known = known.contains(&path);
                        if !known {
                            this.selected.insert(path.clone());
                        }
                        this.found.push(Found {
                            name: folder_name(&path).into(),
                            location: path.display().to_string().into(),
                            known,
                            path,
                        });
                        this.filter(cx);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            root: root.display().to_string().into(),
            found: Vec::new(),
            selected: HashSet::new(),
            visible: Vec::new(),
            filter,
            checked: 0,
            end: None,
            cancel,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let matches = |index: &usize| self.found[*index].location.to_lowercase().contains(&query);
        self.visible = (0..self.found.len()).filter(matches).collect();
        cx.notify();
    }

    fn select_visible(&mut self, select: bool, cx: &mut Context<Self>) {
        for &index in &self.visible {
            let found = &self.found[index];
            if !select {
                self.selected.remove(&found.path);
            } else if !found.known {
                self.selected.insert(found.path.clone());
            }
        }
        cx.notify();
    }
}

impl Render for Scan {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let status = match &self.end {
            Some(end) => h_flex().child(end.clone()),
            None => h_flex()
                .gap(px(8.))
                .child(spinner(cx))
                .child(tr!("discovery.scanning", count = self.checked)),
        };
        let list = if self.visible.is_empty() {
            empty_state("folders", "", cx).into_any_element()
        } else {
            uniform_list(
                "found",
                self.visible.len(),
                cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                    let p = *cx.palette();
                    let rows =
                        range.filter_map(|row| Some((row, &this.found[*this.visible.get(row)?])));
                    rows.map(|(row, found)| {
                        let path = found.path.clone();
                        h_flex()
                            .h(px(54.))
                            .px(px(8.))
                            .gap(px(12.))
                            .child(
                                checkbox(("repository", row))
                                    .checked(this.selected.contains(&found.path))
                                    .disabled(found.known)
                                    .accessibility_label(found.name.clone())
                                    .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                                        if *checked {
                                            this.selected.insert(path.clone());
                                        } else {
                                            this.selected.remove(&path);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(found.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(mono(cx))
                                            .text_size(px(11.))
                                            .text_color(p.text_tertiary)
                                            .child(found.location.clone()),
                                    ),
                            )
                            .when(found.known, |this| {
                                this.child(badge(t("discovery.alreadyAdded"), Tone::Neutral, cx))
                            })
                    })
                    .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        v_flex()
            .gap(px(12.))
            .child(
                div()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(px(12.))
                    .text_color(p.text_secondary)
                    .child(self.root.clone()),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        div().flex_1().child(
                            with_height(Input::new(&self.filter), 36.)
                                .prefix(icon("magnifying-glass").size(px(14.)))
                                .cleanable(true),
                        ),
                    )
                    .child(
                        small_pill("select-all", t("discovery.selectAll"))
                            .on_click(cx.listener(|this, _, _, cx| this.select_visible(true, cx))),
                    )
                    .child(
                        small_pill("select-none", t("discovery.selectNone"))
                            .on_click(cx.listener(|this, _, _, cx| this.select_visible(false, cx))),
                    ),
            )
            .child(status.text_size(px(12.)).text_color(p.text_secondary))
            .child(
                div()
                    .id("scan-area")
                    .h(px(340.))
                    .child(list)
                    .vertical_scrollbar(&self.scroll),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .child(tr!("discovery.selected", count = self.selected.len())),
                    )
                    .child(
                        pill("scan-cancel", t("common.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        primary("scan-import", t("discovery.import"))
                            .disabled(self.selected.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                // In the order they were found.
                                let selected = std::mem::take(&mut this.selected);
                                let found = this.found.iter().map(|found| found.path.clone());
                                let paths = found.filter(|path| selected.contains(path)).collect();
                                window.close_dialog(cx);
                                add(paths, window, cx);
                            })),
                    ),
            )
    }
}
