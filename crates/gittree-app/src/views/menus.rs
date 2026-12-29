//! Menus of branches and commits, and the operations they start.

use gittree_core::git::{
    Branch, BranchKind, CommitAction, CommitActionPreview, Repository, WorktreeRequest,
};
use gittree_services::updates::Package;
use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, Entity, SharedString, WindowBounds, WindowDecorations, WindowOptions, px,
    size,
};
use gpui::{PathPromptOptions, Window};
use gpui_component::menu::PopupMenu;
use gpui_component::{Root, TitleBar, h_flex, v_flex};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use super::dialogs;
use super::history::History;
use super::inspector::Inspector;
use super::new_pull_request::{self, NewRequest};
use super::pull_requests;
use super::shell::{can_leave, window_buttons};
use crate::format::{error_text, short_hash, split_remote};
use crate::frame;
use crate::i18n::{language, t};
use crate::naming::next_tag;
use crate::preferences::WorkspaceMode;
use crate::services::Services;
use crate::session::{Screen, Session, SessionEvent, Target};
use crate::theme::ActivePalette;
use crate::tr;
use crate::ui::{
    Form, Question, SmoothScroll, Tone, danger_item, menu_icon, menu_item, noted_item, toast,
};
use crate::work::Work;

pub use super::dialogs::{new_branch, open_gitflow};
pub use super::open_repository::{add_repository, open_folder, welcome};
pub use super::search::open as open_search;
pub use super::settings::open as open_settings;

/// A menu shows all its entries as long as the window has the room. Above
/// twenty the library would stop at half of it.
const WHOLE: gpui::Pixels = px(4000.);

/// Runs an operation, shows the usual message and reads the repository again.
fn run(
    window: &mut Window,
    cx: &mut App,
    job: impl FnOnce(&Repository) -> gittree_core::Result<()> + Send + 'static,
) {
    Session::global(cx).update(cx, |session, cx| {
        session.git_done(t("branchMenu.operationComplete"), window, cx, job);
    });
}

pub fn branch_menu(
    menu: PopupMenu,
    branch: &Branch,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let session = Session::global(cx).read(cx);
    let pending = session.pending_operation();
    let current = session
        .branches
        .branches
        .iter()
        .find(|branch| branch.current);
    let target = session.current_branch().to_owned();
    let tracked_by_current = current.and_then(|branch| branch.upstream.clone());
    let changed: Vec<String> = session
        .status
        .as_ref()
        .map(|status| status.files.iter().map(|file| file.path.clone()).collect())
        .unwrap_or_default();
    let remotes: Vec<String> = session
        .branches
        .remotes
        .iter()
        .map(|remote| remote.name.clone())
        .collect();
    let hosted = session
        .branches
        .remotes
        .iter()
        .any(|remote| remote.hosted.is_some());
    let all = &session.branches.branches;
    let remote_branches: Vec<String> = all
        .iter()
        .filter(|branch| branch.kind == BranchKind::Remote)
        .map(|branch| branch.name.clone())
        .collect();

    let local = branch.kind == BranchKind::Local;
    let name = branch.name.clone();
    let dirty = (!changed.is_empty()).then(|| {
        let more = if changed.len() > 3 { "…" } else { "" };
        let files = changed
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        SharedString::from(format!("{}: {files}{more}", t("branchMenu.cleanRequired")))
    });
    let when = |condition: bool, key: &str| condition.then(|| t(key));
    let same = when(name == target, "branchMenu.sameBranch");
    // The name of the branch on its remote.
    let on_remote = if local {
        branch.upstream.clone()
    } else {
        Some(name.clone())
    };
    let pulls = if local {
        branch.current
    } else {
        tracked_by_current.as_ref() == Some(&name)
    };

    let checkout = {
        let (kind, name) = (branch.kind, name.clone());
        move |window: &mut Window, cx: &mut App| {
            Session::global(cx).update(cx, |session, cx| {
                session.checkout_then(kind, name.clone(), window, cx, |window, cx| {
                    toast(Tone::Success, t("branchMenu.operationComplete"), window, cx);
                });
            });
        }
    };
    let merge = {
        let (source, target) = (name.clone(), target.clone());
        move |_: &mut Window, cx: &mut App| {
            let screen = Screen::Merge {
                source: source.clone(),
                target: target.clone(),
            };
            Session::global(cx).update(cx, |session, cx| session.show_screen(screen, cx));
        }
    };
    let rebase = {
        let name = name.clone();
        move |window: &mut Window, cx: &mut App| {
            let name = name.clone();
            run(window, cx, move |repository| {
                repository.rebase_onto_branch(&name)
            });
        }
    };
    let fetch = {
        let source = on_remote.clone().unwrap_or_default();
        move |window: &mut Window, cx: &mut App| {
            let source = source.clone();
            run(window, cx, move |repository| {
                let (remote, name) = split_remote(&source);
                repository.fetch_branch(remote, name)
            });
        }
    };
    let pull = {
        let source = on_remote.clone().unwrap_or_default();
        move |window: &mut Window, cx: &mut App| {
            let source = source.clone();
            run(window, cx, move |repository| {
                let (remote, name) = split_remote(&source);
                repository.pull(remote, Some(name))
            });
        }
    };
    let mut menu = menu
        .min_w(px(340.))
        .max_w(px(340.))
        .max_h(WHOLE)
        .item(menu_item(
            "arrow-circle-right",
            tr!("branchMenu.checkout", branch = name),
            when(branch.current, "branchMenu.alreadyCurrent").or_else(|| pending.clone()),
            checkout,
        ))
        .item({
            let label = tr!(
                "branchMenu.mergeIntoCurrent",
                branch = name,
                target = target
            );
            // The merge can be looked at, but it needs a clean working tree.
            match same.clone().or_else(|| pending.clone()) {
                Some(reason) => menu_item("git-merge", label, Some(reason), merge),
                None => noted_item("git-merge", label, dirty.clone(), merge),
            }
        })
        .item(menu_item(
            "git-branch",
            tr!("branchMenu.rebaseOnto", branch = name),
            same.clone()
                .or_else(|| pending.clone())
                .or_else(|| dirty.clone()),
            rebase,
        ))
        .separator()
        .item(menu_item(
            "cloud-arrow-down",
            tr!("branchMenu.fetch", branch = name),
            pending
                .clone()
                .or_else(|| when(on_remote.is_none(), "branchMenu.noUpstream")),
            fetch,
        ))
        .item(menu_item(
            "download-simple",
            t("branchMenu.pullTracked"),
            when(!pulls, "branchMenu.currentOnly")
                .or_else(|| when(on_remote.is_none(), "branchMenu.noUpstream"))
                .or_else(|| pending.clone()),
            pull,
        ));
    if local {
        menu = push_menu(menu, branch, remotes.clone(), pending.clone(), window, cx);
        menu = track_menu(menu, &name, remote_branches, pending.clone(), window, cx);
        if dirty.is_some() {
            let name = name.clone();
            menu = menu.item(menu_item(
                "archive",
                t("branchMenu.stashChanges"),
                pending.clone(),
                move |window, cx| {
                    let message = format!("GitTree: before branch operation on {name}");
                    run(window, cx, move |repository| {
                        repository.stash(Some(&message))
                    });
                },
            ));
        }
    }
    let compare = Screen::CompareBranches {
        source: name.clone(),
        target,
    };
    menu = menu.separator().item(menu_item(
        "arrows-left-right",
        t("branchMenu.diffAgainstCurrent"),
        same,
        move |_, cx| show_screen(compare.clone(), cx),
    ));
    let renamed = name.clone();
    let blocked = when(!local, "branchMenu.localOnly").or_else(|| pending.clone());
    let label = if local {
        tr!("branchMenu.rename", branch = name)
    } else {
        t("branchMenu.renameUnavailable")
    };
    menu = menu.separator().item(menu_item(
        "pencil-simple",
        label,
        blocked,
        move |window, cx| {
            rename_branch(renamed.clone(), window, cx);
        },
    ));
    let deleted = branch.clone();
    menu = menu.item(danger_item(
        "trash",
        tr!("branchMenu.delete", branch = name),
        when(branch.current, "branchMenu.deleteCurrent").or_else(|| pending.clone()),
        cx,
        move |window, cx| delete_branch(deleted.clone(), window, cx),
    ));
    let base = name.clone();
    let blocked = when(!local, "branchMenu.localOnly").or_else(|| pending.clone());
    menu = menu.separator().item(menu_item(
        "tabs",
        t("branchMenu.newWorktree"),
        blocked,
        move |window, cx| new_worktree(base.clone(), window, cx),
    ));
    let source = branch.clone();
    let first = remotes.first().cloned().unwrap_or_default();
    menu.item(menu_item(
        "git-pull-request",
        t("branchMenu.createPullRequest"),
        pending
            .clone()
            .or_else(|| when(!hosted, "branchMenu.unsupportedProvider")),
        move |window, cx| create_pull_request(source.clone(), window, cx),
    ))
    .separator()
    .item(menu_item(
        "tag",
        t("branchMenu.pushTags"),
        when(remotes.is_empty(), "branchMenu.noRemotes").or_else(|| pending.clone()),
        move |window, cx| push_tags(remotes.clone(), first.clone(), window, cx),
    ))
    .item(menu_item(
        "sliders-horizontal",
        t("branchMenu.manageRemotes"),
        pending.clone(),
        |window, cx| open_settings(Some("remotes"), window, cx),
    ))
    .item(menu_item(
        "clock-counter-clockwise",
        t("branchMenu.viewReflog"),
        pending,
        |_, cx| {
            show_screen(Screen::Reflog, cx);
        },
    ))
}

fn push_menu(
    menu: PopupMenu,
    branch: &Branch,
    remotes: Vec<String>,
    pending: Option<SharedString>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (name, upstream) = (branch.name.clone(), branch.upstream.clone());
    let key = if upstream.is_some() {
        "branchMenu.pushTracked"
    } else {
        "branchMenu.pushTo"
    };
    if remotes.is_empty() {
        let reason = Some(t("branchMenu.noRemotes"));
        return menu.item(menu_item("upload-simple", t(key), reason, |_, _| {}));
    }
    menu.submenu_with_icon(
        Some(menu_icon("upload-simple")),
        t(key),
        window,
        cx,
        move |menu, _, _| {
            let menu = menu.min_w(px(250.));
            let menu = match &upstream {
                Some(upstream) => {
                    let (name, remote) = (name.clone(), split_remote(upstream).0.to_owned());
                    let push = move |window: &mut Window, cx: &mut App| {
                        let (name, remote) = (name.clone(), remote.clone());
                        run(window, cx, move |repository| {
                            repository.push(&remote, Some(&name), false)
                        });
                    };
                    menu.item(menu_item(
                        "arrow-up",
                        upstream.clone(),
                        pending.clone(),
                        push,
                    ))
                }
                None => menu,
            };
            remotes.iter().fold(menu, |menu, remote| {
                let (name, remote_name) = (name.clone(), remote.clone());
                let track = upstream.is_none();
                menu.item(menu_item(
                    "cloud",
                    remote.clone(),
                    pending.clone(),
                    move |window, cx| {
                        let (name, remote) = (name.clone(), remote_name.clone());
                        run(window, cx, move |repository| {
                            repository.push(&remote, Some(&name), track)
                        });
                    },
                ))
            })
        },
    )
}

fn track_menu(
    menu: PopupMenu,
    name: &str,
    remote_branches: Vec<String>,
    pending: Option<SharedString>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let label = t("branchMenu.trackRemote");
    if remote_branches.is_empty() {
        let reason = Some(t("branchMenu.noRemoteBranches"));
        return menu.item(menu_item("link", label, reason, |_, _| {}));
    }
    let name = name.to_owned();
    menu.submenu_with_icon(
        Some(menu_icon("link")),
        label,
        window,
        cx,
        move |menu, _, _| {
            let menu = menu.min_w(px(250.)).scrollable(true).max_h(px(420.));
            remote_branches.iter().fold(menu, |menu, remote| {
                let (name, remote_name) = (name.clone(), remote.clone());
                menu.item(menu_item(
                    "cloud",
                    remote.clone(),
                    pending.clone(),
                    move |window, cx| {
                        let (name, remote) = (name.clone(), remote_name.clone());
                        run(window, cx, move |repository| {
                            repository.track_branch(&name, &remote)
                        });
                    },
                ))
            })
        },
    )
}

pub fn show_screen(screen: Screen, cx: &mut App) {
    Session::global(cx).update(cx, |session, cx| session.show_screen(screen, cx));
}

fn rename_branch(name: String, window: &mut Window, cx: &mut App) {
    Form::new(t("branchMenu.renameTitle"))
        .text("name", t("branchMenu.branchNameLabel"), name.clone())
        .code()
        .open(window, cx, move |values, window, cx| {
            let next = values.text("name");
            if next != name {
                run(window, cx, move |repository| {
                    repository.rename_branch(&name, &next)
                });
            }
        });
}

fn delete_branch(branch: Branch, window: &mut Window, cx: &mut App) {
    Question {
        title: t("branchMenu.deleteTitle"),
        message: tr!("branchMenu.deleteConfirm", branch = branch.name),
        action: t("branchMenu.deleteAction"),
        danger: false,
    }
    .ask(window, cx, move |window, cx| {
        if branch.kind == BranchKind::Remote {
            return run(window, cx, move |repository| {
                let (remote, name) = split_remote(&branch.name);
                repository.delete_remote_branch(remote, name)
            });
        }
        let name = branch.name.clone();
        Session::global(cx).update(cx, |session, cx| {
            // A refusal of the safe deletion is a question, not an error.
            let job = move |repository: &Repository| Ok(repository.delete_branch(&name, false));
            session.git(window, cx, job, move |session, deleted, window, cx| {
                if deleted.is_ok() {
                    toast(Tone::Success, t("branchMenu.operationComplete"), window, cx);
                    return session.refresh(None, window, cx);
                }
                Question {
                    title: t("branchMenu.forceDeleteTitle"),
                    message: tr!("branchMenu.forceDeleteConfirm", branch = branch.name),
                    action: t("branchMenu.forceDeleteAction"),
                    danger: true,
                }
                .ask(window, cx, move |window, cx| {
                    run(window, cx, move |repository| {
                        repository.delete_branch(&branch.name, true)
                    });
                });
            });
        });
    });
}

fn push_tags(remotes: Vec<String>, first: String, window: &mut Window, cx: &mut App) {
    Form::new(t("branchMenu.pushTags"))
        .search("remote", t("branchMenu.remoteLabel"), remotes, first)
        .open(window, cx, |values, window, cx| {
            let remote = values.text("remote");
            let done = tr!("branchMenu.tagsPushed", remote = remote);
            Session::global(cx).update(cx, |session, cx| {
                session.git_done(done, window, cx, move |repository| {
                    repository.push_tags(&remote)
                });
            });
        });
}

/// Asks for a folder, then calls `then` with it.
pub fn choose_folder(
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(PathBuf, &mut Window, &mut App) + 'static,
) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
    });
    window
        .spawn(cx, async move |cx| {
            let Ok(chosen) = chosen.await else { return };
            let _ = cx.update(|window, cx| match chosen {
                Ok(Some(mut paths)) if !paths.is_empty() => then(paths.swap_remove(0), window, cx),
                Ok(_) => {}
                Err(error) => toast(Tone::Error, error.to_string(), window, cx),
            });
        })
        .detach();
}

fn new_worktree(base: String, window: &mut Window, cx: &mut App) {
    choose_folder(window, cx, move |directory, window, cx| {
        Form::new(t("branchMenu.worktreeBranch"))
            .choice(
                "mode",
                t("agents.branchMode"),
                vec![
                    ("new", t("agents.newBranch")),
                    ("existing", t("agents.existingBranch")),
                ],
                "new",
            )
            .text("base", t("agents.baseRef"), base.clone())
            .code()
            .text("branch", t("agents.branch"), format!("{base}-worktree"))
            .code()
            .open(window, cx, move |values, window, cx| {
                Session::global(cx).update(cx, |session, cx| {
                    let job = move |repository: &Repository| {
                        let base = values.text("base");
                        repository.create_worktree(&WorktreeRequest {
                            directory: &directory,
                            branch: &values.text("branch"),
                            new_branch_from: (values.text("mode") == "new").then_some(&base),
                        })
                    };
                    session.git(window, cx, job, |session, path, window, cx| {
                        let text = tr!("branchMenu.worktreeCreated", path = path.display());
                        toast(Tone::Success, text, window, cx);
                        session.add(vec![path], window, cx);
                    });
                });
            });
    });
}

/// With an account the pull request is created here, otherwise on the page of
/// the provider.
fn create_pull_request(branch: Branch, window: &mut Window, cx: &mut App) {
    let session = Session::global(cx);
    let state = session.read(cx);
    let hosted: Vec<_> = state
        .branches
        .remotes
        .iter()
        .filter(|remote| remote.hosted.is_some())
        .cloned()
        .collect();
    let tracked = branch
        .upstream
        .as_deref()
        .map(|upstream| split_remote(upstream).0.to_owned());
    let known = hosted
        .iter()
        .find(|remote| Some(&remote.name) == tracked.as_ref());
    let Some(remote) = known.or(hosted.first()).cloned() else {
        return;
    };
    let source = match branch.kind {
        BranchKind::Local => branch.name.clone(),
        BranchKind::Remote => split_remote(&branch.name).1.to_owned(),
    };
    let supported = pull_requests::hosted_remotes(state);
    let supported = supported
        .into_iter()
        .find(|it| it.remote == remote.name)
        .filter(|it| pull_requests::signed_in(&Services::get(cx).hosting, it.repository.provider));
    if let Some(hosted) = supported {
        session.update(cx, |session, cx| {
            session.set_mode(WorkspaceMode::PullRequests, window, cx);
        });
        let request = NewRequest {
            source: Some(source),
            ..NewRequest::new(hosted)
        };
        return new_pull_request::open(request, window, cx);
    }
    let target = state.branches.default_branch.clone().unwrap_or_default();
    let names: Vec<String> = hosted.iter().map(|remote| remote.name.clone()).collect();
    Form::new(t("branchMenu.prTitle"))
        .search("remote", t("branchMenu.remoteLabel"), names, remote.name)
        .text("target", t("branchMenu.targetLabel"), target)
        .code()
        .open(window, cx, move |values, window, cx| {
            let name = values.text("remote");
            let info = hosted.into_iter().find(|remote| remote.name == name);
            let Some(info) = info.and_then(|remote| remote.hosted) else {
                return;
            };
            let push = branch.kind == BranchKind::Local && tracked.as_ref() != Some(&name);
            session.update(cx, |session, cx| {
                let pushed = source.clone();
                let job = move |repository: &Repository| match push {
                    true => repository.push(&name, Some(&pushed), true),
                    false => Ok(()),
                };
                session.git(window, cx, job, move |session, (), window, cx| {
                    let target = values.text("target");
                    match gittree_core::remote_url::pull_request_url(&info, &source, &target) {
                        Some(url) => cx.open_url(&url),
                        None => {
                            toast(Tone::Error, t("branchMenu.unsupportedProvider"), window, cx);
                        }
                    }
                    if push {
                        session.refresh(None, window, cx);
                    }
                });
            });
        });
}

pub fn compare_branches(branches: &[Branch], _: &mut Window, cx: &mut App) {
    if branches.len() > 1 {
        let names = branches.iter().map(|branch| branch.name.clone()).collect();
        show_screen(Screen::CompareMatrix(names), cx);
    }
}

/// What a rebase and a cherry-pick would do, once Git has answered.
#[derive(Clone, Default)]
struct Previews {
    rebase: Option<Preview>,
    cherry_pick: Option<Preview>,
}

type Preview = std::result::Result<Rc<CommitActionPreview>, SharedString>;

/// `hashes` go from the oldest to the newest commit; `pair` are the two of
/// them to compare, in the order in which they were chosen.
pub fn commit_menu(
    menu: PopupMenu,
    hashes: Vec<String>,
    pair: Option<(String, String)>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let single = hashes.len() == 1;
    let actions = [
        (CommitAction::Rebase, single),
        (CommitAction::CherryPick, !hashes.is_empty()),
    ];
    let previews = Rc::new(RefCell::new(Previews::default()));
    for (action, wanted) in actions {
        let repository = Session::global(cx).read(cx).repository.clone();
        let (Some(repository), true) = (repository, wanted) else {
            continue;
        };
        let (chosen, previews) = (hashes.clone(), previews.clone());
        let (shown, pair) = (hashes.clone(), pair.clone());
        let job = move || repository.preview_commit_action(action, &chosen);
        cx.work(
            window,
            job,
            move |menu: &mut PopupMenu, answer, window, cx| {
                let answer = answer
                    .map(Rc::new)
                    .map_err(|error| error_text(&error).into());
                {
                    let mut previews = previews.borrow_mut();
                    match action {
                        CommitAction::Rebase => previews.rebase = Some(answer),
                        CommitAction::CherryPick => previews.cherry_pick = Some(answer),
                    }
                }
                let previews = previews.borrow().clone();
                menu.rebuild(window, cx, |menu, _, cx| {
                    commit_entries(menu, shown, pair, &previews, cx)
                });
            },
        );
    }
    commit_entries(menu, hashes, pair, &Previews::default(), cx)
}

/// The preview to show, or why there is none.
fn allowed(
    preview: Option<&Preview>,
) -> std::result::Result<Rc<CommitActionPreview>, SharedString> {
    match preview {
        None => Err(t("common.loading")),
        Some(Err(error)) => Err(error.clone()),
        Some(Ok(preview)) => match &preview.blocker {
            Some(blocker) => Err(dialogs::blocker_text(blocker)),
            None => Ok(preview.clone()),
        },
    }
}

fn commit_entries(
    menu: PopupMenu,
    hashes: Vec<String>,
    pair: Option<(String, String)>,
    previews: &Previews,
    cx: &App,
) -> PopupMenu {
    let agents = Services::get(cx).agents.settings().agents_enabled;
    let single = |key: &str| (hashes.len() != 1).then(|| t(key));
    let first = hashes.first().cloned().unwrap_or_default();
    let on_first = |action: fn(String, &mut Window, &mut App)| {
        let hash = first.clone();
        move |window: &mut Window, cx: &mut App| action(hash.clone(), window, cx)
    };
    let menu = menu
        .min_w(px(330.))
        .max_w(px(330.))
        .max_h(WHOLE)
        .item(menu_item(
            "arrows-left-right",
            t("commitMenu.compareCommits"),
            pair.is_none().then(|| t("commitMenu.compareRequiresTwo")),
            move |_, cx| {
                if let Some((from, to)) = pair.clone() {
                    show_screen(Screen::CompareCommits(from, to), cx);
                }
            },
        ))
        .when(agents, |menu| {
            menu.item(menu_item(
                "sparkle",
                t("commitMenu.aiExplain"),
                single("commitMenu.aiExplainSingle"),
                on_first(explain_commit),
            ))
        })
        .item(menu_item(
            "tag",
            t("commitMenu.createTag"),
            single("commitMenu.createTagSingle"),
            on_first(create_tag),
        ))
        .item(menu_item(
            "tag-simple",
            t("commitMenu.deleteTag"),
            single("commitMenu.deleteTagSingle"),
            on_first(dialogs::delete_tags),
        ))
        .item(menu_item(
            "arrow-counter-clockwise",
            t("commitMenu.checkoutFile"),
            single("commitMenu.checkoutFileSingle"),
            on_first(dialogs::checkout_file),
        ));
    let entry = |name,
                 label,
                 action: CommitAction,
                 answer: Option<&Preview>,
                 other: Option<SharedString>| {
        let answer = allowed(answer);
        let blocked = other.or_else(|| answer.clone().err());
        let hashes = hashes.clone();
        menu_item(name, label, blocked, move |window, cx| {
            if let Ok(preview) = &answer {
                dialogs::preview(action, hashes.clone(), preview.clone(), window, cx);
            }
        })
    };
    menu.item(entry(
        "git-branch",
        t("commitMenu.rebase"),
        CommitAction::Rebase,
        previews.rebase.as_ref(),
        single("commitMenu.singleRebase"),
    ))
    .item(entry(
        "copy",
        tr!("commitMenu.cherryPick", count = hashes.len()),
        CommitAction::CherryPick,
        previews.cherry_pick.as_ref(),
        None,
    ))
}

fn create_tag(hash: String, window: &mut Window, cx: &mut App) {
    let tags = &Session::global(cx).read(cx).tags;
    let names: Vec<String> = tags.iter().map(|tag| tag.name.clone()).collect();
    let (latest, next) = next_tag(&names);
    let form = Form::new(t("commitMenu.createTagTitle")).eyebrow(short_hash(&hash).to_owned());
    let form = match latest {
        Some(latest) => form.note(format!("{}: {latest}", t("commitMenu.lastTag"))),
        None => form,
    };
    form.action(t("commitMenu.createTagTitle"))
        .text("name", t("commitMenu.tagName"), next)
        .placeholder(t("commitMenu.tagNamePlaceholder"))
        .code()
        .area("message", t("commitMenu.tagMessage"), "")
        .placeholder(t("commitMenu.tagMessagePlaceholder"))
        .attempt(
            window,
            cx,
            Some(hash.clone()),
            |values| tr!("commitMenu.tagCreated", tag = values.text("name")),
            move |values, repository| {
                repository.create_tag(&values.text("name"), &hash, &values.text("message"))
            },
        );
}

pub fn branch_at_commit(hash: String, window: &mut Window, cx: &mut App) {
    Form::new(tr!("details.createBranchTitle", hash = short_hash(&hash)))
        .action(t("sidebar.createBranch"))
        .text("name", t("details.branchName"), "")
        .code()
        .attempt(
            window,
            cx,
            None,
            |values| tr!("details.branchCreated", branch = values.text("name")),
            move |values, repository| repository.create_branch(&values.text("name"), Some(&hash)),
        );
}

/// Shows a commit in the history and in the inspector.
pub fn show_commit(hash: String, window: &mut Window, cx: &mut App) {
    Session::global(cx).update(cx, |session, cx| {
        session.set_mode(WorkspaceMode::History, window, cx);
        cx.emit(SessionEvent::ShowCommit(hash));
    });
}

fn explain_commit(hash: String, window: &mut Window, cx: &mut App) {
    let ai = Services::get(cx).ai.clone();
    let caption = short_hash(&hash).to_owned();
    dialogs::explain(
        caption,
        t("commitMenu.aiExplaining"),
        window,
        cx,
        move |repository| {
            Ok((
                ai.explain_commit(repository, &hash, language())?,
                Vec::new(),
            ))
        },
    );
}

pub fn explain_file(path: String, hash: String, window: &mut Window, cx: &mut App) {
    let ai = Services::get(cx).ai.clone();
    let caption = format!("{path} · {}", short_hash(&hash));
    dialogs::explain(
        caption,
        t("details.aiExplaining"),
        window,
        cx,
        move |repository| {
            let text = ai.explain_file(repository, &path, &hash, language())?;
            // A deleted file has no authors to show, but it can be explained.
            Ok((text, repository.blame(&path, &hash).unwrap_or_default()))
        },
    );
}

pub fn abort_operation(window: &mut Window, cx: &mut App) {
    Question {
        title: t("conflicts.abortTitle"),
        message: t("conflicts.abortConfirm"),
        action: t("common.continue"),
        danger: true,
    }
    .ask(window, cx, |window, cx| {
        Session::global(cx).update(cx, |session, cx| {
            let job = |repository: &Repository| repository.abort_operation().map(drop);
            // The resolver stays open when it does not work.
            session.git(window, cx, job, |session, (), window, cx| {
                session.push_after_merge = false;
                session.show_screen(Screen::Workspace, cx);
                session.refresh(None, window, cx);
            });
        });
    });
}

/// The button of a downloaded update: its icon and its text. A package asks
/// for the password of the system, the others only for a new start.
pub fn update_action(package: Package) -> (&'static str, SharedString) {
    match package.installs_on_quit() {
        true => ("arrows-clockwise", t("updates.restart")),
        false => ("package", t("updates.installPackage")),
    }
}

/// What to say when an update was downloaded.
pub fn update_ready(package: Package) -> SharedString {
    match package {
        _ if package.is_system_package() => t("updates.cachedReady"),
        _ if package.installs_on_quit() => t("updates.ready"),
        _ => t("settings.updateReady"),
    }
}

/// The next step of an update: download, then install.
pub fn continue_update(window: &mut Window, cx: &mut App) {
    use gittree_services::updates::UpdateStatus;
    let status = &Session::global(cx).read(cx).update.status;
    // The installation ends the program.
    let installs = matches!(status, UpdateStatus::Downloaded);
    if !installs || can_leave(window, cx, next_update_step) {
        next_update_step(window, cx);
    }
}

fn next_update_step(window: &mut Window, cx: &mut App) {
    use gittree_services::updates::{Next, UpdateStatus};
    let updates = Services::get(cx).updates.clone();
    let session = Session::global(cx);
    let status = session.read(cx).update.status.clone();
    session.update(cx, |_, cx| match status {
        UpdateStatus::Available => {
            cx.work(
                window,
                move || updates.download(),
                |_, downloaded, window, cx| {
                    match downloaded {
                        // Announced with the new state.
                        Ok(true) => {}
                        // This package cannot be installed from here.
                        Ok(false) => cx.open_url(gittree_services::updates::RELEASE_PAGE),
                        Err(error) => {
                            let text = tr!("updates.failed", error = error_text(&error));
                            toast(Tone::Error, text, window, cx);
                        }
                    }
                },
            );
        }
        UpdateStatus::Downloaded => {
            cx.work(
                window,
                move || updates.install(),
                |_, next, window, cx| match next {
                    Ok(Next::Restart(path)) => {
                        cx.set_restart_path(path);
                        cx.restart();
                    }
                    Ok(Next::Quit) => cx.quit(),
                    Ok(Next::Continue) => {}
                    Err(error) => {
                        let text = tr!("updates.failed", error = error_text(&error));
                        toast(Tone::Error, text, window, cx);
                    }
                },
            );
        }
        _ => {}
    });
}

/// The one window of the inspector, once it was opened.
#[derive(Clone)]
struct Popout(gpui::AnyWindowHandle, gpui::WeakEntity<Inspector>);

impl gpui::Global for Popout {}

/// The inspector in a window of its own, which follows the selection too.
pub fn open_inspector_window(history: Entity<History>, target: Target, cx: &mut App) {
    if let Some(Popout(window, inspector)) = cx.try_global::<Popout>().cloned() {
        let again = target.clone();
        let shown = window.update(cx, |_, window, cx| {
            window.activate_window();
            inspector.update(cx, |inspector, cx| inspector.show(again, window, cx))
        });
        if matches!(shown, Ok(Ok(()))) {
            return;
        }
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1040.), px(760.)),
            cx,
        ))),
        window_min_size: Some(size(px(620.), px(440.))),
        app_id: Some(crate::app::APP_ID.to_owned()),
        window_decorations: Some(WindowDecorations::Client),
        ..TitleBar::window_options()
    };
    let opened = cx.open_window(options, move |window, cx| {
        frame::hide_title_bar(window);
        let inspector =
            cx.new(|cx| Inspector::new(history, window, cx).detached(target, window, cx));
        cx.set_global(Popout(window.window_handle(), inspector.downgrade()));
        let frame = cx.new(|cx| {
            cx.observe(&inspector, |_, _, cx| cx.notify()).detach();
            InspectorWindow(inspector, SmoothScroll::default())
        });
        cx.new(|cx| Root::new(frame, window, cx))
    });
    opened.detach_and_log_err(cx);
}

struct InspectorWindow(Entity<Inspector>, SmoothScroll);

impl Render for InspectorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *cx.palette();
        let title = self.0.read(cx).title(cx);
        window.set_window_title(&title);
        v_flex()
            .size_full()
            .bg(p.surface_primary)
            .text_color(p.text_primary)
            .child(self.1.layer())
            .child(
                TitleBar::new()
                    .window_controls(false)
                    .h(px(48.))
                    .child(gpui::div().flex_1().min_w_0().truncate().child(title))
                    .child(
                        h_flex()
                            .occlude()
                            .gap_2()
                            .pr_4()
                            .children(window_buttons(window)),
                    ),
            )
            .child(gpui::div().flex_1().min_h_0().child(self.0.clone()))
            .children(frame::resize_edges(window))
    }
}
