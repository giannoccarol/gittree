//! First screen, and the ways to add repositories.

use gittree_services::registry::RepositoryEntry;
use gittree_services::scanner::scan_repositories;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, ScrollStrategy, SharedString, Stateful,
    StyleRefinement, UniformListScrollHandle, Window, div, point, px, relative, uniform_list,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::scroll::ScrollableElement;
use gpui_component::spinner::Spinner;
use gpui_component::{Sizable, WindowExt, h_flex, v_flex, window_corner_radii};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::menus::choose_folder;
use crate::assets::icon;
use crate::format::folder_name;
use crate::i18n::t;
use crate::preferences::Preferences;
use crate::services::Services;
use crate::session::Session;
use crate::theme::{ActivePalette, FONT_BUTTON, FONT_DISPLAY, Height, RADIUS, RADIUS_PANEL, mono};
use crate::tr;
use crate::ui::motion::{self, mix};
use crate::ui::{
    Check, Disableable, Form, Tone, badge, card, empty_state, enter_after, eyebrow, filter_field,
    pill, primary, reacting, secondary_text, show_wide, toast, toast_error, wide_foot, wide_head,
};
use crate::work::Work;

/// All there is in the window while no repository is open.
pub fn welcome(window: &mut Window, cx: &mut App) -> AnyElement {
    let p = *cx.palette();
    let corners = window_corner_radii(window, cx);
    let entries = Session::global(cx).read(cx).entries.clone();
    let recent = entries.iter().take(5).enumerate();
    let recent: Vec<_> = recent
        .map(|(index, entry)| recent_card(index, entry, cx))
        .collect();
    let brand = div().w(relative(0.4)).min_w(px(220.)).p(px(20.)).child(
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(RADIUS_PANEL)
            .bg(p.primary)
            .child(gpui::img("icon.png").size(px(220.))),
    );
    let content = v_flex()
        .flex_none()
        .my_auto()
        .p(px(40.))
        .child(eyebrow(t("welcome.eyebrow").to_uppercase(), cx))
        .child(
            div()
                .mt(px(8.))
                .mb(px(12.))
                .font_family(FONT_DISPLAY)
                .text_size(px(40.))
                .line_height(px(58.))
                .font_weight(FontWeight::BOLD)
                .child("GitTree"),
        )
        .child(
            div()
                .max_w(px(430.))
                .mb(px(32.))
                .text_size(px(14.))
                .line_height(relative(1.65))
                .text_color(p.text_secondary)
                .child(t("welcome.subtitle")),
        )
        .child(
            h_flex()
                .flex_wrap()
                .gap(px(8.))
                .mb(px(32.))
                .child(
                    primary("open-repository", t("welcome.open"))
                        .icon(icon("folder-open"))
                        .on_click(|_, window, cx| add_repository(window, cx)),
                )
                .child(
                    pill("clone-repository", t("welcome.clone"))
                        .h(px(34.))
                        .px(px(16.))
                        .icon(icon("download-simple"))
                        .on_click(|_, window, cx| clone_repository(window, cx)),
                ),
        )
        .when(!recent.is_empty(), |this| {
            this.child(
                v_flex()
                    .gap(px(4.))
                    .child(eyebrow(t("welcome.recent").to_uppercase(), cx).mb(px(4.)))
                    .children(recent),
            )
        })
        .children(onboarding(cx));
    h_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .items_stretch()
        .rounded_bl(corners.bottom_left)
        .rounded_br(corners.bottom_right)
        .bg(p.surface_shell)
        .child(brand)
        .child(
            v_flex()
                .id("welcome")
                .w(relative(0.6))
                .min_w(px(360.))
                .overflow_y_scroll()
                .child(content),
        )
        .into_any_element()
}

fn recent_card(index: usize, entry: &RepositoryEntry, cx: &App) -> impl IntoElement + use<> {
    let p = *cx.palette();
    let path = entry.path.clone();
    let card = v_flex()
        .id(("recent", index))
        .p(px(12.))
        .gap(px(2.))
        .rounded(RADIUS)
        .border_1()
        .cursor_pointer()
        .child(
            div()
                .truncate()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .child(entry.name.clone()),
        )
        .child(
            div()
                .truncate()
                .font_family(mono(cx))
                .text_size(px(10.))
                .text_color(p.text_tertiary)
                .child(entry.path.display().to_string()),
        )
        .on_click(move |_, window, cx| {
            Session::global(cx).update(cx, |session, cx| session.select_tab(&path, window, cx));
        });
    let card = reacting(("recent", index), card, move |card, touched| {
        let mut shadow = p.shadow(Height::Low);
        for layer in &mut shadow {
            layer.color = layer.color.opacity(touched.color * (1. - touched.press));
        }
        card.top(px(-2. * touched.place * (1. - touched.press)))
            .border_color(mix(p.border_subtle, p.border_default, touched.color))
            .bg(mix(p.surface_secondary, p.surface_hover, touched.color))
            .shadow(shadow)
    });
    let wait = Duration::from_millis(40).saturating_mul(u32::try_from(index).unwrap_or(0));
    enter_after(
        wait,
        motion::NORMAL,
        ("recent-enters", index),
        point(px(0.), px(6.)),
        div().child(card),
    )
}

/// The first steps, until all of them are done.
fn onboarding(cx: &App) -> Option<impl IntoElement + use<>> {
    let p = *cx.palette();
    let done = &Preferences::get(cx).onboarding;
    let steps = [
        ("onboarding.open", done.opened),
        ("onboarding.branch", done.branch),
        ("onboarding.commit", done.commit),
    ];
    if steps.iter().all(|(_, done)| *done) {
        return None;
    }
    let steps = steps.map(|(key, done)| {
        let (name, sign, color) = if done {
            ("check-circle", p.primary, p.text_link)
        } else {
            ("circle", p.text_tertiary, p.text_secondary)
        };
        h_flex()
            .min_h(px(28.))
            .gap(px(8.))
            .text_size(px(11.))
            .text_color(color)
            .child(icon(name).size(px(14.)).text_color(sign))
            .child(t(key))
    });
    let card = card(cx)
        .mt(px(20.))
        .gap_0()
        .rounded(RADIUS_PANEL)
        .bg(p.surface_secondary)
        .child(
            div()
                .mb(px(8.))
                .text_size(px(12.))
                .line_height(px(17.5))
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("onboarding.title")),
        )
        .children(steps);
    Some(card)
}

/// The dialog of the system, without the other ways to add a repository.
pub fn open_folder(window: &mut Window, cx: &mut App) {
    choose_folder(window, cx, |path, window, cx| {
        Session::global(cx).update(cx, |session, cx| session.add(vec![path], window, cx));
    });
}

/// Lets the user choose between one repository, a clone and a search.
pub fn add_repository(window: &mut Window, cx: &mut App) {
    let focus = cx.focus_handle();
    let first = focus.clone();
    show_wide(window, cx, move |_, cx| {
        let single = way(
            "folder-open",
            "discovery.single",
            "discovery.singleHelp",
            cx,
        )
        .track_focus(&focus)
        .on_click(|_, window, cx| {
            window.close_dialog(cx);
            open_folder(window, cx);
        });
        let clone = way(
            "download-simple",
            "discovery.clone",
            "discovery.cloneHelp",
            cx,
        )
        .on_click(|_, window, cx| {
            window.close_dialog(cx);
            clone_repository(window, cx);
        });
        let scan =
            way("folders", "discovery.scan", "discovery.scanHelp", cx).on_click(|_, window, cx| {
                // Without a folder the choice stays open.
                choose_folder(window, cx, |root, window, cx| {
                    window.close_dialog(cx);
                    scan(root, window, cx);
                });
            });
        let (caption, title) = (t("discovery.eyebrow"), t("discovery.title"));
        v_flex()
            .child(wide_head(caption, title, None, true, cx))
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .p(px(20.))
                    .gap(px(12.))
                    .child(single)
                    .child(clone)
                    .child(scan),
            )
            .into_any_element()
    });
    window.defer(cx, move |window, cx| first.focus(window, cx));
}

/// One of the ways to add a repository.
fn way(name: &'static str, title: &'static str, help: &str, cx: &App) -> Stateful<Div> {
    let p = *cx.palette();
    let lit = move |style: StyleRefinement| style.bg(p.surface_hover).border_color(p.border_strong);
    h_flex()
        .id(title)
        .min_h(px(148.))
        .p(px(20.))
        .gap(px(16.))
        .font_family(FONT_BUTTON)
        .rounded(RADIUS_PANEL)
        .border_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
        .cursor_pointer()
        .tab_index(0)
        .hover(lit)
        .focus_visible(lit)
        .child(icon(name).flex_none().size(px(28.)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::BOLD)
                        .child(t(title)),
                )
                .child(secondary_text(t(help), cx).text_size(px(12.))),
        )
        .child(icon("caret-right").flex_none().size(px(13.)))
}

pub fn clone_repository(window: &mut Window, cx: &mut App) {
    Form::new(t("clone.title"))
        .wide()
        .eyebrow(t("welcome.clone"))
        .action(t("clone.next"))
        .text("url", t("clone.urlLabel"), "")
        .placeholder("https://github.com/user/repo.git")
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

pub fn scan(root: PathBuf, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Scan::new(root, window, cx));
    show_wide(window, cx, move |_, _| view.clone().into_any_element());
}

impl Scan {
    fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t("discovery.search")));
        cx.subscribe(&filter, |this: &mut Self, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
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

    fn toggle(&mut self, path: &Path, cx: &mut Context<Self>) {
        if !self.selected.remove(path) {
            self.selected.insert(path.to_path_buf());
        }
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
                .child(
                    Spinner::new()
                        .icon(icon("circle-notch"))
                        .with_size(px(11.))
                        .color(p.signal),
                )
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
                        let (path, known) = (found.path.clone(), found.known);
                        h_flex()
                            .id(("found", row))
                            .w_full()
                            .h(px(54.))
                            .px(px(20.))
                            .gap(px(12.))
                            .border_b_1()
                            .border_color(p.border_subtle)
                            .when(known, |this| {
                                this.bg(p.surface_secondary).text_color(p.text_tertiary)
                            })
                            .when(!known, |this| {
                                let path = path.clone();
                                this.cursor_pointer()
                                    .hover(move |style| style.bg(p.surface_hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle(&path, cx);
                                    }))
                            })
                            .child({
                                let view = cx.weak_entity();
                                let checked = this.selected.contains(&found.path);
                                let name = found.name.clone();
                                Check::new(("repository", row), "", checked, move |_, _, cx| {
                                    // The row would undo it.
                                    cx.stop_propagation();
                                    let _ = view.update(cx, |this, cx| this.toggle(&path, cx));
                                })
                                .disabled(found.known)
                                .named(name)
                            })
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::BOLD)
                                            .child(found.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(mono(cx))
                                            .text_size(px(10.))
                                            .text_color(p.text_tertiary)
                                            .child(found.location.clone()),
                                    ),
                            )
                            .when(found.known, |this| {
                                this.child(
                                    badge(t("discovery.alreadyAdded"), Tone::Neutral, cx)
                                        .bg(gpui::transparent_black())
                                        .text_color(p.text_tertiary),
                                )
                            })
                    })
                    .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        let (caption, title) = (t("discovery.scanningEyebrow"), t("discovery.results"));
        let tools = h_flex()
            .flex_none()
            .px(px(20.))
            .py(px(12.))
            .gap(px(8.))
            .border_b_1()
            .border_color(p.border_subtle)
            .bg(p.surface_secondary)
            .child(
                filter_field(&self.filter, 36., cx)
                    .flex_1()
                    .border_color(p.border_default)
                    .bg(p.surface_primary),
            )
            .child(
                pill("select-all", t("discovery.selectAll"))
                    .on_click(cx.listener(|this, _, _, cx| this.select_visible(true, cx))),
            )
            .child(
                pill("select-none", t("discovery.selectNone"))
                    .on_click(cx.listener(|this, _, _, cx| this.select_visible(false, cx))),
            );
        let import = primary("scan-import", t("discovery.import"))
            .disabled(self.selected.is_empty())
            .on_click(cx.listener(|this, _, window, cx| {
                // In the order they were found.
                let selected = std::mem::take(&mut this.selected);
                let found = this.found.iter().map(|found| found.path.clone());
                let paths = found.filter(|path| selected.contains(path)).collect();
                window.close_dialog(cx);
                Session::global(cx).update(cx, |session, cx| {
                    session.import(paths, window, cx);
                });
            }));
        v_flex()
            .child(wide_head(caption, title, Some(self.root.clone()), true, cx))
            .child(tools)
            .child(
                status
                    .flex_none()
                    .h(px(38.))
                    .px(px(20.))
                    .text_size(px(11.))
                    .text_color(p.text_secondary),
            )
            .child(
                div()
                    .id("scan-area")
                    .h(px(260.))
                    .child(list)
                    .vertical_scrollbar(&self.scroll),
            )
            .child(
                wide_foot(cx)
                    .child(
                        div()
                            .flex_1()
                            .child(tr!("discovery.selected", count = self.selected.len())),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                pill("scan-cancel", t("common.cancel"))
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(import),
                    ),
            )
    }
}
