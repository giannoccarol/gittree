//! Operations a dialog waits for. It closes when they succeed; otherwise it
//! keeps what was written and says what went wrong.

use gittree_core::Result;
use gittree_core::git::Repository;
use gpui::prelude::*;
use gpui::{App, Context, SharedString, Window, div};
use gpui_component::WindowExt;

use super::{Tone, toast};
use crate::format::error_text;
use crate::session::Session;
use crate::theme::ActivePalette;

#[derive(Default)]
pub struct Attempt {
    pub running: bool,
    pub error: Option<SharedString>,
    /// What follows when it succeeds.
    pub then: Option<Then>,
}

pub type Then = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

impl Attempt {
    /// What went wrong the last time.
    pub fn problem(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let color = cx.palette().error_text;
        self.error
            .clone()
            .map(|error| div().text_color(color).child(error))
    }
}

/// A view with an operation to wait for.
pub trait Attempts: Sized + 'static {
    fn attempt(&mut self) -> &mut Attempt;
}

/// Its dialog cannot be closed meanwhile.
struct Waiting(bool);

impl gpui::Global for Waiting {}

pub fn waiting(cx: &App) -> bool {
    cx.try_global::<Waiting>().is_some_and(|waiting| waiting.0)
}

/// Runs `job`, closes the dialog of `view`, shows `done` and reads the
/// repository again, with the commit `select` in evidence.
pub fn attempt<V: Attempts>(
    view: &mut V,
    done: SharedString,
    select: Option<String>,
    window: &mut Window,
    cx: &mut Context<V>,
    job: impl FnOnce(&Repository) -> Result<()> + Send + 'static,
) {
    if waiting(cx) {
        return;
    }
    let state = view.attempt();
    state.running = true;
    state.error = None;
    let then = state.then.clone();
    cx.set_global(Waiting(true));
    cx.notify();
    // A merge that stops for conflicts goes on in their screen.
    let job = move |repository: &Repository| {
        let result = job(repository);
        let stopped = result.is_err() && matches!(repository.operation_state(), Ok(Some(_)));
        (result, stopped)
    };
    let view = cx.weak_entity();
    Session::global(cx).update(cx, |session, cx| {
        session.try_git(
            window,
            cx,
            job,
            move |session, (result, stopped), window, cx| {
                cx.set_global(Waiting(false));
                match result {
                    Ok(()) => {
                        window.close_dialog(cx);
                        toast(Tone::Success, done, window, cx);
                        if let Some(then) = then {
                            window.defer(cx, move |window, cx| then(window, cx));
                        }
                    }
                    Err(error) if stopped => {
                        window.close_dialog(cx);
                        super::toast_error(&error, window, cx);
                    }
                    Err(error) => {
                        log::warn!("{error}");
                        let _ = view.update(cx, |view, cx| {
                            let state = view.attempt();
                            state.running = false;
                            state.error = Some(error_text(&error).into());
                            cx.notify();
                        });
                    }
                }
                session.refresh(select, window, cx);
            },
        );
    });
}
