//! Dialogs that ask for some values.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, SharedString, Subscription,
    WeakEntity, Window, div, px,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use gpui_component::{WindowExt, h_flex, v_flex};
use std::collections::HashMap;

use super::attempt::{Attempt, Attempts, Then, attempt, waiting};
use super::{
    Button, Check, Disableable, FRAME, Picker, branch_picker, buttons, eyebrow, field_dropdown,
    framed, picker_field, picker_value, pill, primary, ringed, stretching, text_area, text_field,
    wide_foot, wide_frame, wide_head, window_title,
};
use crate::assets::icon;
use crate::i18n::t;
use crate::theme::{ActivePalette, RADIUS, RADIUS_SMALL, mono};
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

/// 1.x had three kinds of forms.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Plain,
    /// About a commit: softer fields, smaller text.
    Commit,
    /// About a repository: the wide window with a head and a foot.
    Wide,
    /// The same for a name, with the foot between the margins.
    Prompt,
}

pub struct Form {
    look: Look,
    eyebrow: Option<SharedString>,
    title: SharedString,
    note: Option<SharedString>,
    /// Under the first field: a name and what is there now.
    last: Option<(SharedString, SharedString)>,
    icon: Option<&'static str>,
    action: SharedString,
    danger: bool,
    then: Option<Then>,
    fields: Vec<(&'static str, SharedString, Kind)>,
}

impl Form {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            look: Look::Plain,
            eyebrow: None,
            title: title.into(),
            note: None,
            last: None,
            icon: None,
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

    pub fn about_commit(mut self) -> Self {
        self.look = Look::Commit;
        self
    }

    pub fn wide(mut self) -> Self {
        self.look = Look::Wide;
        self
    }

    pub fn prompt(mut self) -> Self {
        self.look = Look::Prompt;
        self
    }

    /// Shows the last value under the first field, with the icon of the form.
    pub fn last(mut self, name: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        self.last = Some((name.into(), value.into()));
        self
    }

    pub fn icon(mut self, name: &'static str) -> Self {
        self.icon = Some(name);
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
        let head = Head {
            look: self.look,
            eyebrow: self.eyebrow,
            title: self.title,
            note: self.note,
            last: self.last,
            icon: self.icon,
            action: self.action,
            danger: self.danger,
        };
        let look = head.look;
        let view = cx.new(|cx| FormView::new(head, self.fields, on_submit, window, cx));
        view.update(cx, |form, _| form.attempt.then = self.then);
        window.open_dialog(cx, move |dialog, _, cx| {
            let ok = view.clone();
            match look {
                Look::Wide | Look::Prompt => wide_frame(dialog, cx).child(view.clone()),
                _ => framed(dialog, FRAME, view.clone(), cx),
            }
            .on_ok(move |_, window, cx| {
                ok.update(cx, |form, cx| form.submit(window, cx));
                false
            })
        });
    }
}

/// What is around the fields.
struct Head {
    look: Look,
    eyebrow: Option<SharedString>,
    title: SharedString,
    note: Option<SharedString>,
    last: Option<(SharedString, SharedString)>,
    icon: Option<&'static str>,
    action: SharedString,
    danger: bool,
}

enum Control {
    Text {
        state: Entity<InputState>,
        required: bool,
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
    head: Head,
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
        head: Head,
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
            head,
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

/// A field with its name.
fn labeled(label: SharedString, control: AnyElement, look: Look, cx: &App) -> Div {
    let text = if look == Look::Plain { 12. } else { 11. };
    v_flex()
        .w_full()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(text))
                .text_color(cx.palette().text_secondary)
                .child(label),
        )
        .child(control)
}

impl FormView {
    fn controls(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = *cx.palette();
        let look = self.head.look;
        let missing =
            |required: bool, text: SharedString| self.missing && required && text.trim().is_empty();
        let (radius, back, text, focus) = match look {
            Look::Plain => (RADIUS_SMALL, p.surface_input, 12., None),
            Look::Commit => (RADIUS, p.surface_secondary, 11., Some(p.primary)),
            Look::Wide | Look::Prompt => (px(18.), p.surface_secondary, 11., Some(p.signal)),
        };
        let ring = |field: AnyElement, handle: &FocusHandle, window: &Window, cx: &App| match focus
        {
            Some(_) => field,
            None => ringed(field, radius, handle, window, cx).into_any_element(),
        };
        let soft = |handle: &FocusHandle, window: &Window, cx: &App| {
            look == Look::Commit && !handle.contains_focused(window, cx)
        };
        let this = cx.weak_entity();
        let fields = self.fields.iter().enumerate();
        let fields = fields.map(|(index, (name, label, control))| {
            let this = this.clone();
            let control = match control {
                Control::Text {
                    state,
                    required,
                    masked,
                } => {
                    let height = match look {
                        Look::Plain => 38.,
                        Look::Commit => 42.,
                        Look::Wide | Look::Prompt => 36.,
                    };
                    let missing = missing(*required, state.read(cx).value());
                    let field = text_field(state, height, focus, window, cx)
                        .aria_label(label.clone())
                        .rounded(radius)
                        .bg(back)
                        .text_size(px(text))
                        .when(soft(&state.focus_handle(cx), window, cx), |this| {
                            this.border_color(p.border_subtle)
                        })
                        .when(*masked, |this| this.mask_toggle())
                        .when(missing, |this| this.border_color(p.error));
                    let handle = state.focus_handle(cx);
                    // A secret stands a little apart from what follows.
                    div()
                        .when(*masked, |this| this.pb(px(12.)))
                        .child(ring(field.into_any_element(), &handle, window, cx))
                        .into_any_element()
                }
                Control::Area { state, required } => {
                    let height = if look == Look::Commit { 98. } else { 120. };
                    let missing = missing(*required, state.read(cx).value());
                    stretching(*name, height, window, cx, |height, window, cx| {
                        let handle = state.focus_handle(cx);
                        let field = text_area(state, height, focus, window, cx)
                            .aria_label(label.clone())
                            .rounded(radius)
                            .bg(back)
                            .when(soft(&handle, window, cx), |this| {
                                this.border_color(p.border_subtle)
                            })
                            // 1.x left the font of the browser here.
                            .when(look == Look::Commit, |this| {
                                this.font_family(mono(cx)).text_size(px(13.33))
                            })
                            .when(missing, |this| this.border_color(p.error));
                        div().child(ring(field.into_any_element(), &handle, window, cx))
                    })
                    .into_any_element()
                }
                Control::Choice { options, selected } => {
                    let all = options.clone();
                    let choose = move |selected, _: &mut Window, cx: &mut App| {
                        let options = all.clone();
                        Self::set(&this, index, Control::Choice { options, selected }, cx);
                    };
                    let options = options.iter().cloned();
                    let options = options.map(|(value, label)| (value, label, None)).collect();
                    let shape = (38., radius, 13.33);
                    field_dropdown(*name, shape, options, selected, choose, cx).into_any_element()
                }
                Control::Search(picker) => {
                    picker_field(picker, label.clone(), radius, window, cx).into_any_element()
                }
                Control::Flag(checked) => {
                    let change = move |checked, _: &mut Window, cx: &mut App| {
                        Self::set(&this, index, Control::Flag(checked), cx);
                    };
                    let flag = Check::new(*name, label.clone(), *checked, change)
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(p.text_secondary);
                    return h_flex().child(flag).into_any_element();
                }
            };
            labeled(label.clone(), control, look, cx).into_any_element()
        });
        fields.collect()
    }

    fn buttons(&self, cx: &mut Context<Self>) -> [Button; 2] {
        let action = primary("form-submit", self.head.action.clone());
        [
            pill("form-cancel", t("common.cancel"))
                .disabled(waiting(cx))
                .on_click(|_, window, cx| window.close_dialog(cx)),
            action
                .when(self.head.danger, |this| this.danger())
                .when_some(self.head.icon, |this, name| this.icon(icon(name)))
                .loading(waiting(cx))
                .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
        ]
    }

    /// What is there now, in a capsule after its name.
    fn last(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let p = *cx.palette();
        let (name, value) = self.head.last.clone()?;
        let value = h_flex()
            .min_w_0()
            .h(px(26.))
            .px(px(12.))
            .gap(px(4.))
            .rounded_full()
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_secondary)
            .text_color(p.text_secondary)
            .font_family(mono(cx))
            .children(self.head.icon.map(|name| icon(name).size(px(11.))))
            .child(div().min_w_0().truncate().child(value));
        let row = h_flex()
            .gap(px(8.))
            .text_size(px(11.))
            .text_color(p.text_tertiary)
            .child(div().flex_none().child(name))
            .child(value);
        Some(row)
    }
}

impl Render for FormView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut controls = self.controls(window, cx).into_iter();
        let actions = self.buttons(cx);
        let head = &self.head;
        let caption = head.eyebrow.clone();
        let problem = div()
            .text_size(px(11.))
            .text_color(cx.palette().error_text)
            .children(self.attempt.error.clone());
        let failed = self.attempt.error.is_some();
        match head.look {
            look @ (Look::Wide | Look::Prompt) => {
                let wide = look == Look::Wide;
                let foot = wide_foot(cx).gap(px(8.)).children(actions);
                let caption = caption.unwrap_or_else(|| head.title.clone());
                // 1.x kept a line for the errors only here.
                let line = !wide && matches!(self.on_submit, Submit::Once(_));
                let body = v_flex()
                    .px(px(20.))
                    .py(px(16.))
                    .gap(px(12.))
                    .children(controls)
                    .when(failed || line, |this| this.child(problem.min_h(px(18.))));
                let window = v_flex().child(wide_head(caption, head.title.clone(), None, wide, cx));
                if wide {
                    window.child(body).child(foot)
                } else {
                    window.child(body.child(foot.mt(px(8.)).rounded_none()))
                }
            }
            look => v_flex()
                .gap(px(16.))
                .children(caption.map(|text| eyebrow(text.to_uppercase(), cx)))
                .child(match look {
                    Look::Commit => window_title(head.title.clone()),
                    // A little smaller, because 1.x left it to the browser.
                    _ => window_title(head.title.clone())
                        .text_size(px(15.21))
                        .line_height(px(22.05)),
                })
                .children(head.note.clone().map(|note| div().child(note)))
                .children(controls.next())
                .children(self.last(cx))
                .children(controls)
                .when(look == Look::Commit || failed, |this| {
                    this.child(problem.min_h(px(18.)))
                })
                .child(buttons().children(actions)),
        }
    }
}
