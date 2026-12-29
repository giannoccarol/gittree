//! Dialogs that ask for some values.

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, SharedString, Subscription, WeakEntity, Window, div, px, relative,
};
use gpui_component::button::ButtonVariants;
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::select::Select;
use gpui_component::{WindowExt, h_flex, v_flex};
use std::collections::HashMap;

use super::attempt::{Attempt, Attempts, Then, attempt, waiting};
use super::{
    Disableable, Picker, branch_picker, checkbox, dropdown, field, framed, picker_value, pill,
    primary, with_height,
};
use crate::i18n::t;
use crate::theme::{ActivePalette, mono};
use gittree_core::Result;
use gittree_core::git::Repository;
use std::rc::Rc;
use std::sync::Arc;

/// What the user entered, by field name.
#[derive(Debug, Clone, Default)]
pub struct Values(HashMap<&'static str, String>);

impl Values {
    /// Without surrounding spaces.
    pub fn text(&self, name: &str) -> String {
        self.0
            .get(name)
            .map(|value| value.trim().to_owned())
            .unwrap_or_default()
    }

    pub fn flag(&self, name: &str) -> bool {
        self.0.get(name).is_some_and(|value| value == "true")
    }
}

enum Kind {
    Text {
        value: String,
        placeholder: SharedString,
        required: bool,
        code: bool,
        masked: bool,
        limit: usize,
    },
    Area {
        value: String,
        placeholder: SharedString,
        required: bool,
    },
    Choice {
        options: Vec<(&'static str, SharedString)>,
        selected: &'static str,
    },
    Search {
        options: Vec<String>,
        selected: String,
    },
    Flag {
        checked: bool,
    },
}

pub struct Form {
    eyebrow: Option<SharedString>,
    title: SharedString,
    note: Option<SharedString>,
    action: SharedString,
    danger: bool,
    then: Option<Then>,
    fields: Vec<(&'static str, SharedString, Kind)>,
}

impl Form {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            eyebrow: None,
            title: title.into(),
            note: None,
            action: t("common.continue"),
            danger: false,
            then: None,
            fields: Vec::new(),
        }
    }

    pub fn eyebrow(mut self, text: impl Into<SharedString>) -> Self {
        self.eyebrow = Some(text.into());
        self
    }

    pub fn note(mut self, text: impl Into<SharedString>) -> Self {
        self.note = Some(text.into());
        self
    }

    pub fn action(mut self, text: impl Into<SharedString>) -> Self {
        self.action = text.into();
        self
    }

    /// What follows a successful [`Form::attempt`].
    pub fn then(mut self, then: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.then = Some(Rc::new(then));
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    fn field(mut self, name: &'static str, label: impl Into<SharedString>, kind: Kind) -> Self {
        self.fields.push((name, label.into(), kind));
        self
    }

    pub fn text(
        self,
        name: &'static str,
        label: impl Into<SharedString>,
        value: impl Into<String>,
    ) -> Self {
        let value = value.into();
        let placeholder = SharedString::default();
        self.field(
            name,
            label,
            Kind::Text {
                value,
                placeholder,
                required: true,
                code: false,
                masked: false,
                limit: usize::MAX,
            },
        )
    }

    /// The last text field takes no more characters than these.
    pub fn limit(mut self, characters: usize) -> Self {
        if let Some((_, _, Kind::Text { limit, .. })) = self.fields.last_mut() {
            *limit = characters;
        }
        self
    }

    /// The last text field may stay empty.
    pub fn optional(mut self) -> Self {
        if let Some((_, _, Kind::Text { required, .. })) = self.fields.last_mut() {
            *required = false;
        }
        self
    }

    /// The last text field holds a branch, a path or an address.
    pub fn code(mut self) -> Self {
        if let Some((_, _, Kind::Text { code, .. })) = self.fields.last_mut() {
            *code = true;
        }
        self
    }

    /// The last text field holds a secret.
    pub fn masked(mut self) -> Self {
        if let Some((_, _, Kind::Text { masked, .. })) = self.fields.last_mut() {
            *masked = true;
        }
        self
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        if let Some((_, _, Kind::Text { placeholder, .. } | Kind::Area { placeholder, .. })) =
            self.fields.last_mut()
        {
            *placeholder = text.into();
        }
        self
    }

    pub fn area(
        self,
        name: &'static str,
        label: impl Into<SharedString>,
        value: impl Into<String>,
    ) -> Self {
        let kind = Kind::Area {
            value: value.into(),
            placeholder: SharedString::default(),
            required: false,
        };
        self.field(name, label, kind)
    }

    /// The last area may not stay empty.
    pub fn required(mut self) -> Self {
        if let Some((_, _, Kind::Area { required, .. })) = self.fields.last_mut() {
            *required = true;
        }
        self
    }

    pub fn choice(
        self,
        name: &'static str,
        label: impl Into<SharedString>,
        options: Vec<(&'static str, SharedString)>,
        selected: &'static str,
    ) -> Self {
        self.field(name, label, Kind::Choice { options, selected })
    }

    /// Choice from a list that can be long.
    pub fn search(
        self,
        name: &'static str,
        label: impl Into<SharedString>,
        options: impl IntoIterator<Item = String>,
        selected: impl Into<String>,
    ) -> Self {
        let options = options.into_iter().collect();
        self.field(
            name,
            label,
            Kind::Search {
                options,
                selected: selected.into(),
            },
        )
    }

    pub fn flag(self, name: &'static str, label: impl Into<SharedString>, checked: bool) -> Self {
        self.field(name, label, Kind::Flag { checked })
    }

    /// Opens the dialog. `on_submit` runs once, after it closed.
    pub fn open(
        self,
        window: &mut Window,
        cx: &mut App,
        on_submit: impl FnOnce(Values, &mut Window, &mut App) + 'static,
    ) {
        self.show(Submit::Once(Some(Box::new(on_submit))), window, cx);
    }

    /// Opens a dialog that waits for `job`, and closes when it succeeded.
    /// Then `done` is the message, and the commit `select` the chosen one.
    pub fn attempt(
        self,
        window: &mut Window,
        cx: &mut App,
        select: Option<String>,
        done: impl Fn(&Values) -> SharedString + 'static,
        job: impl Fn(&Values, &Repository) -> Result<()> + Send + Sync + 'static,
    ) {
        let submit = Submit::Attempt {
            select,
            done: Rc::new(done),
            job: Arc::new(job),
        };
        self.show(submit, window, cx);
    }

    fn show(self, on_submit: Submit, window: &mut Window, cx: &mut App) {
        let (note, action, danger) = (self.note.clone(), self.action.clone(), self.danger);
        let (caption, title) = (self.eyebrow.clone(), self.title.clone());
        let view = cx.new(|cx| FormView::new(self.fields, on_submit, window, cx));
        view.update(cx, |form, _| form.attempt.then = self.then);
        window.open_dialog(cx, move |dialog, _, cx| {
            let submit = view.clone();
            let ok = view.clone();
            let button = if danger {
                primary("form-submit", action.clone()).danger()
            } else {
                primary("form-submit", action.clone())
            };
            let button = button.loading(waiting(cx));
            framed(dialog, 520., caption.clone(), title.clone(), cx)
                .on_ok(move |_, window, cx| {
                    ok.update(cx, |form, cx| form.submit(window, cx));
                    false
                })
                .child(
                    v_flex()
                        .gap(px(14.))
                        .when_some(note.clone(), |this, note| {
                            let color = cx.palette().text_secondary;
                            this.child(
                                div()
                                    .text_color(color)
                                    .line_height(relative(1.45))
                                    .child(note),
                            )
                        })
                        .child(view.clone()),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            pill("form-cancel", t("common.cancel"))
                                .disabled(waiting(cx))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(button.on_click(move |_, window, cx| {
                            submit.update(cx, |form, cx| form.submit(window, cx));
                        })),
                )
        });
    }
}

enum Control {
    Text {
        state: Entity<InputState>,
        required: bool,
        code: bool,
        masked: bool,
    },
    Area {
        state: Entity<TextareaState>,
        required: bool,
    },
    Choice {
        options: Vec<(&'static str, SharedString)>,
        selected: &'static str,
    },
    Search(Picker),
    Flag(bool),
}

type OnSubmit = Box<dyn FnOnce(Values, &mut Window, &mut App)>;
type Done = Rc<dyn Fn(&Values) -> SharedString>;
type Job = Arc<dyn Fn(&Values, &Repository) -> Result<()> + Send + Sync>;

enum Submit {
    Once(Option<OnSubmit>),
    Attempt {
        select: Option<String>,
        done: Done,
        job: Job,
    },
}

struct FormView {
    fields: Vec<(&'static str, SharedString, Control)>,
    on_submit: Submit,
    attempt: Attempt,
    missing: bool,
    _subscriptions: Vec<Subscription>,
}

impl Attempts for FormView {
    fn attempt(&mut self) -> &mut Attempt {
        &mut self.attempt
    }
}

impl FormView {
    fn new(
        fields: Vec<(&'static str, SharedString, Kind)>,
        on_submit: Submit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = Vec::new();
        let mut focused = false;
        let mut controls = Vec::new();
        for (name, label, kind) in fields {
            let control = match kind {
                Kind::Text {
                    value,
                    placeholder,
                    required,
                    code,
                    masked,
                    limit,
                } => {
                    let state = cx.new(|cx| {
                        InputState::new(window, cx)
                            .validate(move |text, _| text.chars().count() <= limit)
                            .placeholder(placeholder)
                            .masked(masked)
                            .default_value(value)
                    });
                    subscriptions.push(cx.subscribe_in(&state, window, Self::on_input));
                    if !focused {
                        focused = true;
                        let state = state.clone();
                        window.defer(cx, move |window, cx| {
                            state.update(cx, |state, cx| state.focus(window, cx));
                        });
                    }
                    Control::Text {
                        state,
                        required,
                        code,
                        masked,
                    }
                }
                Kind::Area {
                    value,
                    placeholder,
                    required,
                } => {
                    let state = cx.new(|cx| {
                        let state = TextareaState::new(window, cx).placeholder(placeholder);
                        state.default_value(value)
                    });
                    subscriptions.push(cx.subscribe(&state, |form, _, event, cx| {
                        if matches!(event, InputEvent::Change) {
                            form.changed(cx);
                        }
                    }));
                    if !focused {
                        focused = true;
                        let state = state.clone();
                        window.defer(cx, move |window, cx| {
                            state.update(cx, |state, cx| state.focus(window, cx));
                        });
                    }
                    Control::Area { state, required }
                }
                Kind::Choice { options, selected } => Control::Choice { options, selected },
                Kind::Search { options, selected } => {
                    Control::Search(branch_picker(options, &selected, window, cx))
                }
                Kind::Flag { checked } => Control::Flag(checked),
            };
            controls.push((name, label, control));
        }
        Self {
            fields: controls,
            on_submit,
            attempt: Attempt::default(),
            missing: false,
            _subscriptions: subscriptions,
        }
    }

    fn on_input(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter { .. } => self.submit(window, cx),
            InputEvent::Change => self.changed(cx),
            _ => {}
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.missing = false;
        self.attempt.error = None;
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut values = Values::default();
        for (name, _, control) in &self.fields {
            let value = match control {
                Control::Text {
                    state, required, ..
                } => {
                    let value = state.read(cx).value().to_string();
                    if *required && value.trim().is_empty() {
                        self.missing = true;
                        let state = state.clone();
                        state.update(cx, |state, cx| state.focus(window, cx));
                        return cx.notify();
                    }
                    value
                }
                Control::Area { state, required } => {
                    let value = state.read(cx).value().to_string();
                    if *required && value.trim().is_empty() {
                        self.missing = true;
                        let state = state.clone();
                        state.update(cx, |state, cx| state.focus(window, cx));
                        return cx.notify();
                    }
                    value
                }
                Control::Choice { selected, .. } => (*selected).to_owned(),
                Control::Search(picker) => picker_value(picker, cx),
                Control::Flag(checked) => checked.to_string(),
            };
            values.0.insert(name, value);
        }
        match &mut self.on_submit {
            Submit::Once(on_submit) => {
                if let Some(on_submit) = on_submit.take() {
                    window.defer(cx, move |window, cx| {
                        window.close_dialog(cx);
                        on_submit(values, window, cx);
                    });
                }
            }
            Submit::Attempt { select, done, job } => {
                let (select, done, job) = (select.clone(), done(&values), job.clone());
                attempt(self, done, select, window, cx, move |repository| {
                    job(&values, repository)
                });
            }
        }
    }

    fn set(this: &WeakEntity<Self>, index: usize, control: Control, cx: &mut App) {
        let _ = this.update(cx, |form, cx| {
            form.fields[index].2 = control;
            cx.notify();
        });
    }
}

impl Render for FormView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = cx.palette().error;
        let this = cx.weak_entity();
        let fields = self
            .fields
            .iter()
            .enumerate()
            .map(|(index, (name, label, control))| {
                let this = this.clone();
                let control = match control {
                    Control::Text {
                        state,
                        required,
                        code,
                        masked,
                    } => {
                        let missing =
                            self.missing && *required && state.read(cx).value().trim().is_empty();
                        with_height(Input::new(state), 36.)
                            .aria_label(label.clone())
                            .when(*code, |this| this.font_family(mono(cx)))
                            .when(*masked, |this| this.mask_toggle())
                            .when(missing, |this| this.border_color(error))
                            .into_any_element()
                    }
                    Control::Area { state, required } => {
                        let missing =
                            self.missing && *required && state.read(cx).value().trim().is_empty();
                        Textarea::new(state)
                            .aria_label(label.clone())
                            .h(px(110.))
                            .when(missing, |this| this.border_color(error))
                            .into_any_element()
                    }
                    Control::Choice { options, selected } => {
                        let all = options.clone();
                        let choose = move |selected, _: &mut Window, cx: &mut App| {
                            let options = all.clone();
                            Self::set(&this, index, Control::Choice { options, selected }, cx);
                        };
                        dropdown(*name, options.clone(), selected, choose).into_any_element()
                    }
                    Control::Search(picker) => Select::new(picker).into_any_element(),
                    Control::Flag(checked) => {
                        return checkbox(*name)
                            .label(label.clone())
                            .checked(*checked)
                            .on_change(move |checked, _, cx| {
                                Self::set(&this, index, Control::Flag(*checked), cx);
                            })
                            .into_any_element();
                    }
                };
                field(label.clone(), control, cx).into_any_element()
            });
        let fields: Vec<_> = fields.collect();
        v_flex()
            .gap(px(14.))
            .children(fields)
            .children(self.attempt.problem(cx))
    }
}
