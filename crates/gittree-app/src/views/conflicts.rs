//! The conflict resolver: every file in conflict, both sides and the result.

use gittree_core::git::conflict::{ConflictBlock, has_unresolved_markers, parse_conflict_blocks};
use gittree_core::git::{ConflictFile, OperationKind, OperationState, Resolution};
use gittree_services::ai::AiText;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, ElementId, Entity, FocusHandle, Focusable,
    FontWeight, HighlightStyle, ListHorizontalSizingBehavior, PathBuilder, Pixels, ScrollStrategy,
    SharedString, Subscription, TextAlign, TextRun, UniformListScrollHandle, Window, canvas, div,
    fill, point, px, size, uniform_list,
};
use gpui_component::input::{
    Editor, EditorState, InputEvent, InputState, LineDecoration, LineDecorationProvider, Spacer,
    SpacerProvider, TextDecoration, TextDecorationCollection, Undo,
};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{h_flex, v_flex};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::ops::Range;
use std::rc::Rc;

use super::compare::{appearing, cover};
use super::merge::{Step, push_remote, stepper};
use super::shell::RestoreInspector;
use super::{agents, menus};
use crate::assets::icon;
use crate::format::file_name;
use crate::i18n::{language, t};
use crate::preferences::Preferences;
use crate::services::Services;
use crate::session::{Screen, Session, operation_name};
use crate::theme::{ActivePalette, FONT_CAPTION, Height, Palette, RADIUS_COVER, mono};
use crate::tr;
use crate::ui::motion::{self, Curve, mix};
use crate::ui::{
    Align, Button, Disableable, Question, Tone, Translated, badge, code, eyebrow, hint,
    icon_button, list_row, loading, menu_words, pill, primary, search_field, secondary_text,
    selectable, small_icon_button, small_pill, toast, toast_error,
};
use crate::work::Work;

/// Height of a line, in the panes and in the editor.
const LINE: Pixels = px(21.);
/// Empty lines above the active conflict: with the one of its first marker
/// they are the room of its buttons.
const BAR_ROWS: usize = 1;
/// Room of the line numbers, up to four digits.
const GUTTER: Pixels = px(46.);
const CODE_SIZE: Pixels = px(11.);
/// Between the line numbers and the text.
const CODE_SPACE: Pixels = px(12.);

/// What to keep of a conflict.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Choice {
    Current,
    Incoming,
    Both,
    Smart,
}

impl Choice {
    fn text(self, block: &ConflictBlock) -> Option<String> {
        match self {
            Self::Current => Some(block.current.clone()),
            Self::Incoming => Some(block.incoming.clone()),
            Self::Smart => block.smart_combination.clone(),
            Self::Both => {
                let mut text = block.current.clone();
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                Some(text + &block.incoming)
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Marker,
    /// The one between the two versions.
    Separator,
    Current,
    Base,
    Incoming,
}

/// The parts of a conflict, line by line, from its first marker.
fn parts(block: &ConflictBlock) -> Vec<Part> {
    let mut parts = vec![Part::Marker];
    let mut add = |part, text: &str| parts.extend(text.lines().map(|_| part));
    add(Part::Current, &block.current);
    if let Some(base) = &block.base {
        add(Part::Marker, "|");
        add(Part::Base, base);
    }
    add(Part::Separator, "=");
    add(Part::Incoming, &block.incoming);
    add(Part::Marker, ">");
    parts
}

/// Where each conflict is in one of the two versions. The conflicts come in
/// order, so each one is searched after the one before.
fn places(text: &str, sides: impl Iterator<Item = String>) -> Vec<Option<Range<usize>>> {
    let mut from = 0;
    let place = |side: String| {
        if side.is_empty() {
            return None;
        }
        let start = from + text[from..].find(&side)?;
        from = start + side.len();
        let line = text[..start].matches('\n').count();
        Some(line..line + side.lines().count())
    };
    sides.map(place).collect()
}

/// What the editor shows on top of the text.
#[derive(Default)]
struct Marks {
    rows: Vec<(usize, Part)>,
    /// First line of the active conflict.
    active: Option<usize>,
}

struct Decorations(Rc<RefCell<Marks>>);

impl LineDecorationProvider for Decorations {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let p = cx.palette();
        let marks = self.0.borrow();
        let shown = marks.rows.iter().filter(|(row, _)| rows.contains(row));
        let decorate = |&(row, part): &(usize, Part)| {
            let color = match part {
                Part::Separator => return None,
                Part::Marker => p.conflict_marker_line,
                Part::Current => p.conflict_current_line,
                Part::Base => p.conflict_base_line,
                Part::Incoming => p.conflict_incoming_line,
            };
            Some(LineDecoration::new(row).with_background(color))
        };
        shown.filter_map(decorate).collect()
    }
}

impl SpacerProvider for Decorations {
    fn spacers(&self, lines: Range<usize>, _: &App) -> Vec<Spacer> {
        let active = self.0.borrow().active.filter(|line| lines.contains(line));
        active
            .map(|line| Spacer::above(line, BAR_ROWS))
            .into_iter()
            .collect()
    }
}

/// The colors of the words of a conflict. The markers have the one of what is
/// behind them: only their lines are seen.
fn colors(text: &str, block: &ConflictBlock, p: &Palette) -> Vec<TextDecoration> {
    let mut start = block.start_offset;
    let lines = text[start..].split_inclusive('\n').zip(parts(block));
    let decorate = |(line, part): (&str, Part)| {
        let color = match part {
            Part::Marker => p.conflict_marker_line,
            Part::Separator => p.surface_input,
            Part::Current => p.conflict_current_text,
            Part::Base => p.text_tertiary,
            Part::Incoming => p.conflict_incoming_text,
        };
        let range = start..start + line.trim_end().len();
        start += line.len();
        let style = HighlightStyle {
            color: Some(color),
            ..Default::default()
        };
        TextDecoration::new(range, style)
    };
    lines.map(decorate).collect()
}

/// One version of the file, ready to be drawn.
struct Version {
    lines: Rc<Vec<SharedString>>,
    longest: usize,
}

impl Version {
    fn new(text: Option<&str>) -> Self {
        let lines: Vec<SharedString> = text
            .unwrap_or_default()
            .lines()
            .map(|line| line.replace('\t', "    ").into())
            .collect();
        let longest = (0..lines.len())
            .max_by_key(|index: &usize| lines[*index].chars().count())
            .unwrap_or_default();
        Self {
            lines: Rc::new(lines),
            longest,
        }
    }
}

struct Open {
    file: ConflictFile,
    /// The conflicts left in the result.
    blocks: Vec<ConflictBlock>,
    /// The place of each of them among those of the file on disk.
    on_disk: Vec<Option<usize>>,
    active: usize,
    /// The version chosen for a binary file.
    side: Option<Choice>,
    base: Version,
    current: Version,
    incoming: Version,
    current_places: Vec<Option<Range<usize>>>,
    incoming_places: Vec<Option<Range<usize>>>,
    written: Written,
    /// The text that was here before the file changed on disk comes back with
    /// Undo.
    replaced: bool,
}

/// Tells what somebody typed from what the buttons made, by remembering the
/// latter.
#[derive(Default)]
struct Written {
    hasher: RandomState,
    made: HashSet<u64>,
    by_hand: bool,
}

impl Written {
    fn made(&mut self, text: &str) {
        self.made.insert(self.hasher.hash_one(text));
        self.by_hand = false;
    }

    fn read(&mut self, text: &str) {
        self.by_hand = !self.made.contains(&self.hasher.hash_one(text));
    }
}

pub struct Conflicts {
    session: Entity<Session>,
    focus: FocusHandle,
    filter: Entity<InputState>,
    editor: Entity<EditorState>,
    marks: Rc<RefCell<Marks>>,
    colors: TextDecorationCollection,
    /// Every file that had conflicts since the window was opened.
    files: Vec<String>,
    /// Conflicts left in each file, and whether it is binary.
    counts: HashMap<String, (usize, bool)>,
    open: Option<Open>,
    loading: Option<String>,
    /// An operation of Git is running.
    busy: bool,
    reloading: bool,
    show_base: bool,
    explaining: bool,
    explanation: Option<(String, AiText)>,
    incoming_scroll: UniformListScrollHandle,
    current_scroll: UniformListScrollHandle,
    /// Last position of the two panes, to move them together.
    scrolled: gpui::Point<Pixels>,
    _keys: Subscription,
}

impl Focusable for Conflicts {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Conflicts {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe_in(&session, window, |this, _, window, cx| {
            this.follow(window, cx)
        })
        .detach();
        let filter = cx
            .new(|cx| InputState::new(window, cx).translated("conflicts.filterFiles", window, cx));
        cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        let marks = Rc::new(RefCell::new(Marks::default()));
        let editor = cx.new(|cx| {
            // The numbers are drawn here, in a column of their own.
            let mut editor = EditorState::new(window, cx)
                .soft_wrap(false)
                .line_number(false)
                .folding(false)
                .indent_guides(false);
            editor.create_line_decorations_collection(Rc::new(Decorations(marks.clone())), cx);
            editor.set_spacer_provider(Some(Rc::new(Decorations(marks.clone()))), cx);
            editor
        });
        let colors = editor.update(cx, |editor, cx| {
            editor.create_decorations_collection(Vec::new(), cx)
        });
        cx.observe_global::<Palette>(|this, cx| this.mark(cx))
            .detach();
        // The buttons over the text follow it when it scrolls.
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &editor,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                InputEvent::Change => this.read_blocks(cx),
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.mark_resolved(window, cx),
                _ => {}
            },
        )
        .detach();
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let taken = this.update(cx, |this, cx| {
                this.focus.contains_focused(window, cx) && this.key(&event.keystroke, window, cx)
            });
            if taken.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            session,
            focus,
            filter,
            editor,
            marks,
            colors,
            files: Vec::new(),
            counts: HashMap::new(),
            open: None,
            loading: None,
            busy: false,
            reloading: false,
            show_base: false,
            explaining: false,
            explanation: None,
            incoming_scroll: UniformListScrollHandle::new(),
            current_scroll: UniformListScrollHandle::new(),
            scrolled: point(px(0.), px(0.)),
            _keys: keys,
        };
        this.follow(window, cx);
        this
    }

    /// Whether closing the window would lose work.
    pub fn is_dirty(&self, cx: &App) -> bool {
        self.open.as_ref().is_some_and(|open| {
            open.side.is_some()
                || (!open.file.binary && *self.editor.read(cx).value() != open.file.result)
        })
    }

    fn remaining(&self, cx: &App) -> Vec<String> {
        let operation = self.session.read(cx).operation.as_ref();
        operation
            .map(|operation| operation.conflicts.clone())
            .unwrap_or_default()
    }

    fn key(&mut self, key: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let modifiers = key.modifiers;
        if modifiers.alt && !modifiers.secondary(cx) && matches!(key.key.as_str(), "up" | "down") {
            let active = self.open.as_ref().map_or(0, |open| open.active);
            let next = if key.key == "up" {
                active.checked_sub(1)
            } else {
                Some(active + 1)
            };
            if let Some(next) = next {
                self.jump(next, window, cx);
            }
            return true;
        }
        let filtering = self.filter.focus_handle(cx).is_focused(window);
        if filtering || modifiers.control || modifiers.alt || modifiers.platform {
            return false;
        }
        // In the text too, until somebody writes there.
        let ready = self.open.as_ref().is_some_and(|open| {
            open.file.binary || (!open.written.by_hand && open.blocks.get(open.active).is_some())
        });
        if !ready {
            return false;
        }
        let choice = match key.key.as_str() {
            "c" => Choice::Current,
            "i" => Choice::Incoming,
            "b" => Choice::Both,
            _ => return false,
        };
        self.choose(choice, window, cx);
        true
    }

    // --- Files ---------------------------------------------------------------

    /// Follows the state of the repository: files can also be solved in
    /// another program.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let remaining = self.remaining(cx);
        let new: Vec<_> = remaining
            .iter()
            .filter(|path| !self.files.contains(path))
            .cloned()
            .collect();
        self.files.extend(new.iter().cloned());
        if !new.is_empty() {
            self.count(new, window, cx);
        }
        let shown = self
            .loading
            .as_ref()
            .or(self.open.as_ref().map(|open| &open.file.path));
        // What was written stays, even if the file was solved elsewhere.
        let keep = self.is_dirty(cx) && self.session.read(cx).operation.is_some();
        if !keep && !shown.is_some_and(|path| remaining.contains(path)) {
            match remaining.first().cloned() {
                Some(path) => self.load(path, window, cx),
                None => {
                    self.open = None;
                    self.loading = None;
                }
            }
        }
        cx.notify();
    }

    fn count(&mut self, paths: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        let job = move || {
            let read = |path: String| {
                let file = repository.read_conflict(&path).ok()?;
                Some((path, (file.blocks.len(), file.binary)))
            };
            paths.into_iter().filter_map(read).collect::<Vec<_>>()
        };
        cx.work(window, job, |this, counts, _, cx| {
            let open = this.open.as_ref().map(|open| open.file.path.clone());
            // The open file may have been changed here in the meantime.
            this.counts.extend(
                counts
                    .into_iter()
                    .filter(|(path, _)| Some(path) != open.as_ref()),
            );
            cx.notify();
        });
    }

    fn load(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        self.loading = Some(path.clone());
        self.open = None;
        self.explanation = None;
        cx.notify();
        let wanted = path.clone();
        cx.work(
            window,
            move || repository.read_conflict(&path),
            move |this, file, window, cx| {
                if this.loading.as_ref() != Some(&wanted) {
                    return;
                }
                this.loading = None;
                match file {
                    Ok(file) => this.show(file, window, cx),
                    Err(error) => toast_error(&error, window, cx),
                }
                cx.notify();
            },
        );
    }

    /// The same file read again takes the place of what was written, but Undo
    /// brings that back.
    fn show(&mut self, file: ConflictFile, window: &mut Window, cx: &mut Context<Self>) {
        let same = |open: &Open| open.file.path == file.path && !open.file.binary;
        let replaced = self.is_dirty(cx) && self.open.as_ref().is_some_and(same);
        let place = |text: &Option<String>, side: fn(&ConflictBlock) -> &String| {
            places(
                text.as_deref().unwrap_or_default(),
                file.blocks.iter().map(|it| side(it).clone()),
            )
        };
        self.counts
            .insert(file.path.clone(), (file.blocks.len(), file.binary));
        let text = file.result.clone();
        let mut written = Written::default();
        written.made(&text);
        self.open = Some(Open {
            active: 0,
            side: None,
            base: Version::new(file.base.as_deref()),
            current: Version::new(file.current.as_deref()),
            incoming: Version::new(file.incoming.as_deref()),
            current_places: place(&file.current, |block| &block.current),
            incoming_places: place(&file.incoming, |block| &block.incoming),
            blocks: Vec::new(),
            on_disk: Vec::new(),
            written,
            replaced,
            file,
        });
        self.editor.update(cx, |editor, cx| {
            if replaced {
                let all = 0..editor.value().len();
                editor.replace_ranges([(all, text)], window, cx);
            } else {
                editor.set_value(text, window, cx);
            }
        });
        self.read_blocks(cx);
        self.jump(0, window, cx);
    }

    /// The conflicts are always those written in the result.
    fn read_blocks(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        let Some(open) = &mut self.open else { return };
        open.written.read(&text);
        open.blocks = parse_conflict_blocks(&text);
        open.on_disk = same_blocks(&text, &open.blocks, &open.file.result, &open.file.blocks);
        open.active = open.active.min(open.blocks.len().saturating_sub(1));
        self.counts.insert(
            open.file.path.clone(),
            (open.blocks.len(), open.file.binary),
        );
        self.mark(cx);
        cx.notify();
    }

    fn mark(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let rows = open.blocks.iter().flat_map(|block| {
            let first = block.start_line - 1;
            parts(block)
                .into_iter()
                .enumerate()
                .map(move |(index, part)| (first + index, part))
        });
        *self.marks.borrow_mut() = Marks {
            rows: rows.collect(),
            active: open
                .blocks
                .get(open.active)
                .map(|block| block.start_line - 1),
        };
        let text = self.editor.read(cx).value();
        let p = *cx.palette();
        let colors = open.blocks.iter().flat_map(|it| colors(&text, it, &p));
        self.colors.set(colors.collect(), cx);
        self.editor
            .update(cx, |editor, cx| editor.refresh_spacers(cx));
    }

    /// Asks before it leaves a result that was not saved.
    fn select(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.file.path == path)
        {
            return;
        }
        if !self.is_dirty(cx) {
            return self.load(path, window, cx);
        }
        let this = cx.weak_entity();
        discard_question().ask(window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.load(path, window, cx));
        });
    }

    /// Reads everything again from the disk.
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.reloading {
            return;
        }
        if !self.is_dirty(cx) {
            return self.read_again(window, cx);
        }
        let this = cx.weak_entity();
        discard_question().ask(window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.read_again(window, cx));
        });
    }

    fn read_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        self.reloading = true;
        cx.notify();
        let job = move || {
            let state = repository.operation_state()?;
            let paths = state.iter().flat_map(|state| state.conflicts.iter());
            let files: Vec<ConflictFile> = paths
                .filter_map(|path| repository.read_conflict(path).ok())
                .collect();
            Ok((state, files))
        };
        cx.work(
            window,
            job,
            |this, read: gittree_core::Result<_>, window, cx| {
                this.reloading = false;
                cx.notify();
                let (state, files) = match read {
                    Ok(read) => read,
                    Err(error) => return toast_error(&error, window, cx),
                };
                if state.is_none() {
                    // It ended in another program.
                    let text = t("operationBanner.noOperation");
                    toast(Tone::Success, text, window, cx);
                    this.session.update(cx, |session, cx| {
                        session.show_screen(Screen::Workspace, cx);
                        session.refresh(None, window, cx);
                    });
                    return;
                }
                let shown = this.open.as_ref().map(|open| open.file.path.clone());
                // Solved elsewhere: the next one takes its place.
                if !files.iter().any(|file| Some(&file.path) == shown.as_ref()) {
                    this.open = None;
                }
                for file in files {
                    this.counts
                        .insert(file.path.clone(), (file.blocks.len(), file.binary));
                    if shown.as_ref() == Some(&file.path) {
                        this.show(file, window, cx);
                    }
                }
                this.take_state(state, window, cx);
                toast(Tone::Success, t("conflicts.refreshed"), window, cx);
            },
        );
    }

    /// After a failed save the file may be another one on the disk.
    fn check_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        let Some(open) = &self.open else { return };
        let path = open.file.path.clone();
        cx.work(
            window,
            move || repository.read_conflict(&path),
            |this, file, window, cx| {
                // One that is no longer in conflict is left to the refresh.
                let Ok(file) = file else { return };
                let changed = this.open.as_ref().is_some_and(|open| {
                    open.file.path == file.path && open.file.snapshot != file.snapshot
                });
                if changed {
                    this.show(file, window, cx);
                }
            },
        );
    }

    // --- Conflicts of a file -------------------------------------------------

    fn jump(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        let Some(block) = open.blocks.get(index) else {
            return;
        };
        open.active = index;
        let line = block.start_line - 1;
        let shown = shown_block(open);
        let places = [
            (
                &self.current_scroll,
                shown.and_then(|it| open.current_places[it].clone()),
            ),
            (
                &self.incoming_scroll,
                shown.and_then(|it| open.incoming_places[it].clone()),
            ),
        ];
        for (scroll, place) in places {
            if let Some(place) = place {
                scroll.scroll_to_item(place.start.saturating_sub(3), ScrollStrategy::Top);
            }
        }
        self.mark(cx);
        let y = LINE * line.saturating_sub(2) as f32;
        self.editor.update(cx, |editor, cx| {
            editor.set_scroll_offset(point(px(0.), -y), cx)
        });
        // The buttons are placed on what is drawn, so once more after that.
        cx.on_next_frame(window, |_, _, cx| cx.notify());
        cx.notify();
    }

    fn edit(
        &mut self,
        edits: Vec<(Range<usize>, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor
            .update(cx, |editor, cx| editor.replace_ranges(edits, window, cx));
        if let Some(open) = &mut self.open {
            open.written.made(&self.editor.read(cx).value());
        }
        self.read_blocks(cx);
        let active = self.open.as_ref().map_or(0, |open| open.active);
        self.jump(active, window, cx);
    }

    fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        if open.file.binary {
            if matches!(choice, Choice::Current | Choice::Incoming) {
                open.side = Some(choice);
                cx.notify();
            }
            return;
        }
        let Some(block) = open.blocks.get(open.active) else {
            return;
        };
        if let Some(text) = choice.text(block) {
            let range = block.start_offset..block.end_offset;
            self.edit(vec![(range, text)], window, cx);
        }
    }

    fn choose_all(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let edit = |block: &ConflictBlock| {
            Some((block.start_offset..block.end_offset, choice.text(block)?))
        };
        let edits = open.blocks.iter().filter_map(edit).collect();
        self.edit(edits, window, cx);
    }

    fn use_file(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let side = if choice == Choice::Current {
            &open.file.current
        } else {
            &open.file.incoming
        };
        let text = side.clone().unwrap_or_default();
        let all = 0..self.editor.read(cx).value().len();
        self.edit(vec![(all, text)], window, cx);
    }

    fn can_mark(&self, cx: &App) -> bool {
        self.open
            .as_ref()
            .is_some_and(|open| match open.file.binary {
                true => open.side.is_some(),
                false => {
                    open.blocks.is_empty() && !has_unresolved_markers(&self.editor.read(cx).value())
                }
            })
    }

    fn mark_resolved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !self.can_mark(cx) {
            return toast(Tone::Warning, t("conflicts.unresolvedWarning"), window, cx);
        }
        let this = cx.weak_entity();
        Question {
            title: t("conflicts.markResolved"),
            message: t("conflicts.markResolvedConfirm"),
            action: t("common.continue"),
            danger: true,
        }
        .ask(window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.save(window, cx));
        });
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        let Some(open) = &self.open else { return };
        let (path, snapshot, side) = (
            open.file.path.clone(),
            open.file.snapshot.clone(),
            open.side,
        );
        let mut text = self.editor.read(cx).value().to_string();
        // The two versions decide whether the file ends with a new line.
        let ends = |side: &Option<String>| side.as_ref().is_some_and(|side| side.ends_with('\n'));
        if !text.is_empty() && !text.ends_with('\n') && ends(&open.file.current) {
            text.push_str(if open.file.crlf { "\r\n" } else { "\n" });
        }
        self.busy = true;
        cx.notify();
        let saved = path.clone();
        let job = move || {
            let resolution = match side {
                Some(Choice::Current) => Resolution::Current,
                Some(_) => Resolution::Incoming,
                None => Resolution::Manual(&text),
            };
            repository.resolve_conflict(&path, &snapshot, resolution)
        };
        cx.work(window, job, move |this, state, window, cx| {
            this.busy = false;
            match state {
                Ok(state) => {
                    let left = state.as_ref().map_or(0, |state| state.conflicts.len());
                    let text = match left {
                        0 => t("conflicts.allFilesResolved"),
                        _ => {
                            let name = file_name(&saved);
                            tr!("conflicts.fileResolvedToast", file = name, remaining = left)
                        }
                    };
                    toast(Tone::Success, text, window, cx);
                    this.counts.insert(saved, (0, false));
                    this.open = None;
                    this.take_state(state, window, cx);
                }
                Err(error) => {
                    toast_error(&error, window, cx);
                    this.check_disk(window, cx);
                    this.session
                        .update(cx, |session, cx| session.refresh(None, window, cx));
                }
            }
            cx.notify();
        });
    }

    /// The new state of the operation, without waiting for the refresh.
    fn take_state(
        &mut self,
        state: Option<OperationState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session.update(cx, |session, cx| {
            session.operation = state;
            session.refresh(None, window, cx);
            cx.notify();
        });
    }

    // --- The operation -------------------------------------------------------

    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The file was solved elsewhere, and what was written here goes away.
        if !self.is_dirty(cx) {
            return self.finish(false, window, cx);
        }
        let this = cx.weak_entity();
        discard_question().ask(window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.finish(false, window, cx));
        });
    }

    /// Goes on with the operation, or skips the commit that stopped it.
    fn finish(&mut self, skip: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let session = self.session.read(cx);
        let Some(repository) = session.repository.clone() else {
            return;
        };
        let branch = session.current_branch().to_owned();
        let push = session
            .push_after_merge
            .then(|| (push_remote(session, &branch), branch));
        self.busy = true;
        cx.notify();
        let running = repository.clone();
        let job = move || {
            let moved = match skip {
                true => running.skip_operation(),
                false => running.continue_operation(),
            };
            match moved {
                Ok(state) => (None, state),
                // Git also fails when it stops at the next commit.
                Err(error) => (Some(error), running.operation_state().ok().flatten()),
            }
        };
        let this = cx.weak_entity();
        let then = move |session: &mut Session,
                         (error, state): (Option<gittree_core::Error>, Option<OperationState>),
                         window: &mut Window,
                         cx: &mut Context<Session>| {
            let here = session.path() == Some(repository.path());
            let ended = error.is_none() && state.is_none();
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if here && state.is_some() {
                    this.start_over(window, cx);
                }
                cx.notify();
            });
            if let Some(error) = &error {
                toast_error(error, window, cx);
            }
            if here {
                session.operation = state;
                if ended {
                    session.push_after_merge = false;
                    session.show_screen(Screen::Workspace, cx);
                }
                session.refresh(None, window, cx);
            }
            match push {
                Some(destination) if ended => {
                    toast(Tone::Info, t("mergeWorkspace.pushing"), window, cx);
                    session.push_merged(repository, destination, window, cx, |_, _| ());
                }
                None if ended && !skip => {
                    toast(Tone::Success, t("conflicts.completed"), window, cx);
                }
                _ => {}
            }
        };
        // The session outlives this view, and a push may have to follow.
        self.session.update(cx, |_, cx| cx.work(window, job, then));
    }

    /// The next commit of a rebase has its own files.
    fn start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files.clear();
        self.counts.clear();
        self.open = None;
        self.loading = None;
        self.explanation = None;
        self.filter
            .update(cx, |filter, cx| filter.set_value("", window, cx));
    }

    fn skip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        Question {
            title: t("conflicts.skipTitle"),
            message: t("conflicts.skipConfirm"),
            action: t("common.continue"),
            danger: true,
        }
        .ask(window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.finish(true, window, cx));
        });
    }

    /// Back to the workspace; the operation stays where it is.
    fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session
            .update(cx, |session, cx| session.show_screen(Screen::Workspace, cx));
        toast(Tone::Info, t("conflicts.minimized"), window, cx);
    }

    /// The text does not go away under the hands of who writes it.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.focus_handle(cx).is_focused(window) {
            return;
        }
        if self.filter.focus_handle(cx).is_focused(window) {
            self.filter
                .update(cx, |filter, cx| filter.set_value("", window, cx));
            return cx.notify();
        }
        self.hide(window, cx);
    }

    // --- Help from AI and agents ----------------------------------------------

    fn explain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.session.read(cx).repository.clone() else {
            return;
        };
        let Some(open) = &self.open else { return };
        let Some(block) = open.blocks.get(open.active) else {
            return;
        };
        // The identifiers of the file on disk, where the text may have moved.
        let same =
            |it: &&ConflictBlock| (&it.current, &it.incoming) == (&block.current, &block.incoming);
        let Some(original) = open.file.blocks.iter().find(same) else {
            return toast(Tone::Warning, t("conflicts.manualMode"), window, cx);
        };
        let (path, id, shown) = (open.file.path.clone(), original.id.clone(), key_of(block));
        let ai = Services::get(cx).ai.clone();
        self.explaining = true;
        cx.notify();
        let job = move || ai.explain_conflict(&repository, &path, &id, language());
        cx.work(window, job, move |this, text, window, cx| {
            this.explaining = false;
            match text {
                Ok(text) => {
                    this.explanation = Some((shown, text));
                    toast(Tone::Success, t("conflicts.aiExplained"), window, cx);
                }
                Err(error) => toast_error(&error, window, cx),
            }
            cx.notify();
        });
    }

    fn delegate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let Some(block) = open.blocks.get(open.active) else {
            return;
        };
        let operation = self
            .session
            .read(cx)
            .operation
            .as_ref()
            .map_or("git", operation_name);
        let or_empty = |text: &str| {
            if text.is_empty() {
                "(empty)".to_owned()
            } else {
                text.to_owned()
            }
        };
        let prompt = format!(
            "Resolve the merge conflict in {} (block {} of {}) of the {} operation.\n\
             Analyze the three versions below and produce the merged content\n\
             that keeps the intent of both sides.\n\
             Return only the merged code or file content; do not run git commands.\n\
             --- base version ---\n{}\n\
             --- current version (ours) ---\n{}\n\
             --- incoming version (theirs) ---\n{}",
            open.file.path,
            open.active + 1,
            open.blocks.len(),
            operation.to_lowercase(),
            or_empty(block.base.as_deref().unwrap_or_default()),
            or_empty(&block.current),
            or_empty(&block.incoming),
        );
        agents::new_session(None, prompt, window, cx);
    }

    // --- Drawing ---------------------------------------------------------------

    fn header(&self, remaining: &[String], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let left = remaining.len();
        // Only when every file has been counted.
        let counts = remaining.iter().map(|path| Some(self.counts.get(path)?.0));
        let blocks: Option<usize> = counts.sum();
        let session = self.session.read(cx);
        let operation = session.operation.as_ref();
        let name = operation.map_or("", operation_name);
        let can_skip = operation.is_some_and(|operation| operation.kind != OperationKind::Merge);
        let push = session.push_after_merge;
        let total = self.files.len();
        let progress = tr!(
            "conflicts.filesResolved",
            resolved = total - left.min(total),
            total = total
        );
        let tone = if left > 0 { Tone::Error } else { Tone::Success };
        let p = *cx.palette();
        // On the same line of writing, a little under the middle.
        let title = h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(12.))
            .child(
                eyebrow(
                    tr!("conflicts.operation", operation = name).to_uppercase(),
                    cx,
                )
                .flex_none()
                .relative()
                .top(px(4.)),
            )
            .child(
                div()
                    .flex_none()
                    .relative()
                    .top(px(2.))
                    .text_size(px(16.))
                    .line_height(px(23.2))
                    .font_weight(FontWeight::BOLD)
                    .child(t("conflicts.title")),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .relative()
                    .top(px(4.))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(p.text_tertiary)
                    .child(progress),
            );
        h_flex()
            .flex_none()
            .h(px(52.))
            .px(px(16.))
            .gap(px(8.))
            .rounded_t(RADIUS_COVER - px(1.))
            .border_b_1()
            .border_color(p.border_subtle)
            .bg(p.surface_primary)
            .child(title)
            .when_some(blocks.filter(|blocks| *blocks > 0), |this, blocks| {
                let text = tr!("conflicts.blockCountTotal", count = blocks);
                this.child(badge(text, Tone::Error, cx))
            })
            .child(badge(
                format!("{left} {}", t("conflicts.remaining")),
                tone,
                cx,
            ))
            .child(self.reload_button("conflicts-reload", cx))
            .child(self.hide_button("conflicts-hide", "minus", cx))
            .child(
                pill("conflicts-abort", t("conflicts.abort"))
                    .icon(icon("x-circle"))
                    .disabled(self.busy)
                    .on_click(|_, window, cx| menus::abort_operation(window, cx)),
            )
            .when(can_skip, |this| {
                this.child(
                    pill("conflicts-skip", t("conflicts.skip"))
                        .icon(icon("skip-forward"))
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.skip(window, cx))),
                )
            })
            .child(
                self.continue_button("conflicts-continue", left, push, cx)
                    .icon(icon("arrow-right")),
            )
            .child(
                icon_button("conflicts-close", "x", t("common.close"))
                    .on_click(cx.listener(|this, _, window, cx| this.hide(window, cx))),
            )
    }

    fn reload_button(&self, id: &'static str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        small_pill(id, t("conflicts.refresh"))
            .icon(icon("arrows-clockwise"))
            .tooltip(t("conflicts.refreshTitle"))
            .loading(self.reloading)
            .disabled(self.busy || self.reloading)
            .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx)))
    }

    fn hide_button(
        &self,
        id: &'static str,
        name: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        small_pill(id, t("conflicts.minimize"))
            .icon(icon(name))
            .tooltip(t("conflicts.minimizeTitle"))
            .on_click(cx.listener(|this, _, window, cx| this.hide(window, cx)))
    }

    fn continue_button(
        &self,
        id: &'static str,
        left: usize,
        push: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let label = if push {
            "conflicts.continueAndPush"
        } else {
            "common.continue"
        };
        primary(id, t(label))
            .loading(self.busy && left == 0)
            .disabled(self.busy || left > 0)
            .on_click(cx.listener(|this, _, window, cx| {
                this.go_on(window, cx);
            }))
    }

    fn file_list(
        &self,
        remaining: &[String],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *cx.palette();
        let needle = self.filter.read(cx).value().trim().to_lowercase();
        let open = self
            .open
            .as_ref()
            .map(|open| &open.file.path)
            .or(self.loading.as_ref());
        let dirty = self.is_dirty(cx);
        let shown = self
            .files
            .iter()
            .filter(|path| path.to_lowercase().contains(&needle));
        let rows = shown.enumerate().map(|(index, path)| {
            let solved = !remaining.contains(path);
            let active = !solved && Some(path) == open;
            let (count, binary) = self.counts.get(path).copied().unwrap_or_default();
            let (name, color, text) = match (solved, active) {
                (true, _) => ("check-circle", p.success, p.text_tertiary),
                (_, true) => ("warning-circle", p.text_primary, p.text_primary),
                (_, false) => ("warning-circle", p.warning, p.text_secondary),
            };
            let selected = path.clone();
            let id = ("conflict-file", index);
            // There is nothing left to do in a solved one.
            let row = match solved {
                true => h_flex().id(id).min_w_0(),
                false => list_row(id, active, cx),
            };
            row.w_full()
                .h(px(38.))
                .px(px(12.))
                .gap(px(8.))
                .rounded_none()
                .when(active, |this| this.bg(p.surface_selected))
                .tooltip(hint(path.clone()))
                .child(icon(name).size(px(13.)).text_color(color))
                .child(
                    code(path.clone(), cx)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(text),
                )
                .when(active && dirty, |this| {
                    this.child(
                        div()
                            .id("unsaved")
                            .flex_none()
                            .size(px(12.))
                            .p(px(4.))
                            .child(div().size_full().rounded_full().bg(p.warning))
                            .tooltip(hint(t("conflicts.unsaved"))),
                    )
                })
                .when(!solved && count > 0, |this| {
                    let title = tr!("conflicts.blockCountTitle", count = count);
                    this.child(
                        badge(count.to_string(), Tone::Error, cx)
                            .font_family(mono(cx))
                            .id("count")
                            .tooltip(hint(title)),
                    )
                })
                .when(binary, |this| {
                    this.child(
                        badge(t("conflicts.binary"), Tone::Neutral, cx)
                            .font_family(mono(cx))
                            .bg(p.surface_secondary)
                            .text_color(p.text_tertiary),
                    )
                })
                .when(!solved, |this| {
                    this.on_click(cx.listener(move |this, _, window, cx| {
                        this.select(selected.clone(), window, cx);
                    }))
                })
                .into_any_element()
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .flex_none()
            .w(px(260.))
            .h_full()
            .border_r_1()
            .border_color(p.border_subtle)
            .bg(p.surface_primary)
            .child(
                div()
                    .flex_none()
                    .p(px(8.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(search_field(&self.filter, "magnifying-glass", window, cx).h(px(32.))),
            )
            .child(
                v_flex()
                    .id("conflict-files")
                    .flex_1()
                    .min_h_0()
                    .when(rows.is_empty(), |this| {
                        this.child(
                            div()
                                .p(px(16.))
                                .text_center()
                                .text_size(px(11.))
                                .text_color(p.text_tertiary)
                                .child(t("conflicts.noFilesMatch")),
                        )
                    })
                    .children(rows)
                    .overflow_y_scrollbar(),
            )
            .child(
                h_flex()
                    .flex_none()
                    .h(px(41.))
                    .justify_center()
                    .gap(px(3.))
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .bg(p.warning_soft)
                    .text_color(p.warning_text)
                    .text_size(px(11.))
                    .child(icon("info").size(px(11.)))
                    .child(t("conflicts.externalHint")),
            )
            .into_any_element()
    }

    fn toolbar(&self, open: &Open, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let count = open.blocks.len();
        let binary = open.file.binary;
        let vertical = Preferences::get(cx).vertical_merge;
        let this = cx.weak_entity();
        let side = |choice: Choice, key: &str| {
            pill(("binary", choice as usize), t(key))
                .aria_selected(open.side == Some(choice))
                .when(open.side == Some(choice), |this| {
                    this.bg(p.primary_soft).border_color(p.border_strong)
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.choose(choice, window, cx);
                }))
        };
        let whole = |choice: Choice, key: &str| {
            pill(("whole", choice as usize), t(key)).on_click(cx.listener(
                move |this, _: &ClickEvent, window, cx| this.use_file(choice, window, cx),
            ))
        };
        let state = match (binary, count) {
            (true, _) => {
                badge(t("conflicts.binary"), Tone::Neutral, cx).bg(gpui::transparent_black())
            }
            (_, 0) => badge(t("conflicts.noConflictsBadge"), Tone::Success, cx),
            _ => {
                let text = tr!("conflicts.blockCountTitle", count = count);
                badge(text, Tone::Error, cx)
            }
        };
        let file = h_flex()
            .flex_1()
            .min_w(px(160.))
            .gap(px(8.))
            .child(
                code(open.file.path.clone(), cx)
                    .id("open-file")
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.text_secondary)
                    .tooltip(hint(open.file.path.clone())),
            )
            .child(state.font_family(mono(cx)));
        let row = h_flex().flex_wrap().gap(px(8.));
        let row = match binary {
            true => row
                .child(side(Choice::Current, "conflicts.acceptCurrent"))
                .child(side(Choice::Incoming, "conflicts.acceptIncoming")),
            false => row
                .child(
                    pill("resolve-all", t("conflicts.resolveAll"))
                        .dropdown_caret(true)
                        .disabled(count == 0)
                        .opens(Align::Right, move |menu, _, _| {
                            let entry = |choice: Choice, key: &str| {
                                let this = this.clone();
                                menu_words(t(key), move |window, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        this.choose_all(choice, window, cx);
                                    });
                                })
                            };
                            menu.words()
                                .min_width(px(240.))
                                .item(entry(Choice::Current, "conflicts.resolveAllCurrent"))
                                .item(entry(Choice::Incoming, "conflicts.resolveAllIncoming"))
                                .item(entry(Choice::Both, "conflicts.resolveAllBoth"))
                        }),
                )
                .child(whole(Choice::Current, "conflicts.useCurrentFile"))
                .child(whole(Choice::Incoming, "conflicts.useIncomingFile"))
                .child(
                    pill("refresh-file", t("conflicts.refreshFile"))
                        .icon(icon("arrows-clockwise"))
                        .tooltip(t("conflicts.refreshFileTitle"))
                        .disabled(self.busy || self.reloading)
                        .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                )
                .child(
                    pill(
                        "merge-layout",
                        t(match vertical {
                            true => "conflicts.horizontalLayout",
                            false => "conflicts.verticalLayout",
                        }),
                    )
                    .icon(icon("layout"))
                    .on_click(|_, _, cx| {
                        Preferences::update(cx, |preferences| {
                            preferences.vertical_merge = !preferences.vertical_merge;
                        });
                        cx.refresh_windows();
                    }),
                )
                .child(
                    pill("conflict-undo", t("conflicts.undo"))
                        .icon(icon("arrow-counter-clockwise"))
                        .disabled(!self.is_dirty(cx) && !open.replaced)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.editor
                                .focus_handle(cx)
                                .dispatch_action(&Undo, window, cx);
                        })),
                ),
        };
        let row = row.child(
            primary("mark-resolved", t("conflicts.markResolved"))
                .icon(icon("check-circle"))
                .loading(self.busy)
                .disabled(self.busy || !self.can_mark(cx))
                .on_click(cx.listener(|this, _, window, cx| this.mark_resolved(window, cx))),
        );
        toolbar(52., 8., &p)
            .bg(p.surface_primary)
            .child(file)
            .child(row)
    }

    fn block_bar(&self, open: &Open, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let (count, active) = (open.blocks.len(), open.active);
        let block = open.blocks.get(active);
        let number = if count == 0 { 0 } else { active + 1 };
        let note = |key: &str| {
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(p.text_tertiary)
                .child(t(key))
        };
        let step = |id: &'static str, name: &'static str, key: &str, to: Option<usize>| {
            small_icon_button(id, name, t(key))
                .icon_size(px(13.))
                .rounded(px(4.))
                .w(px(17.))
                .h(px(23.))
                .disabled(!to.is_some_and(|to| to < count))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    if let Some(to) = to {
                        this.jump(to, window, cx);
                    }
                }))
        };
        // The words of the number of the conflict go on two lines when the
        // buttons leave no room.
        let place = h_flex()
            .flex_1()
            .min_w(px(211.))
            .gap(px(8.))
            .child(step(
                "conflict-up",
                "arrow-up",
                "conflicts.previous",
                active.checked_sub(1),
            ))
            .child(step(
                "conflict-down",
                "arrow-down",
                "conflicts.next",
                Some(active + 1),
            ))
            .child(
                div()
                    // It gives way before the hint does.
                    .min_w(px(48.))
                    .flex_shrink(1000.)
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.text_secondary)
                    .child(tr!("conflicts.blockCount", current = number, total = count)),
            )
            .child(
                note("conflicts.navigateHint")
                    .ml(px(8.))
                    .flex_shrink_1()
                    .min_w_0()
                    // It may go a little into the space after it.
                    .whitespace_nowrap(),
            );
        let actions = h_flex().flex_wrap().gap(px(8.)).map(|this| match block {
            _ if open.written.by_hand => this.child(note("conflicts.manualMode")),
            None => this.child(note("conflicts.noUnresolvedBlocks")),
            Some(block) => this
                .child(note("conflicts.acceptHint"))
                .children(self.choices("block", block, false, cx))
                .child(
                    small_pill("block-ignore", t("conflicts.ignore"))
                        .disabled(active + 1 >= count)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.jump(active + 1, window, cx);
                        })),
                )
                .when(agents::enabled(cx), |this| {
                    this.child(
                        small_pill(
                            "block-explain",
                            match self.explaining {
                                true => t("conflicts.aiExplaining"),
                                false => t("conflicts.aiExplain"),
                            },
                        )
                        .icon(icon("sparkle"))
                        .loading(self.explaining)
                        .disabled(self.explaining)
                        .on_click(cx.listener(|this, _, window, cx| this.explain(window, cx))),
                    )
                    .child(
                        small_pill("block-delegate", t("conflicts.aiDelegateToAgent"))
                            .icon(icon("robot"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.delegate(window, cx);
                            })),
                    )
                }),
        });
        toolbar(44., 4., &p)
            .bg(p.surface_secondary)
            .child(place)
            .child(actions)
    }

    /// The buttons that settle a conflict, in the bar or `over` its text.
    fn choices(
        &self,
        name: &'static str,
        block: &ConflictBlock,
        over: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let entries = [
            (Choice::Current, "conflicts.acceptCurrent"),
            (Choice::Incoming, "conflicts.acceptIncoming"),
            (Choice::Both, "conflicts.acceptBoth"),
            (Choice::Smart, "conflicts.smartCombination"),
        ];
        let button = |(choice, key): (Choice, &str)| {
            let blocked = choice == Choice::Smart && block.smart_combination.is_none();
            let id = SharedString::from(format!("{name}-{choice:?}"));
            small_pill(id, t(key))
                .when(over, |this| this.px(px(8.)))
                .when(over && choice == Choice::Current, |this| this.primary())
                .disabled(blocked)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.choose(choice, window, cx);
                }))
                .into_any_element()
        };
        entries.into_iter().map(button).collect()
    }

    fn explanation(&self, open: &Open, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = *cx.palette();
        let (shown, text) = self.explanation.as_ref()?;
        let block = open.blocks.get(open.active)?;
        if key_of(block) != *shown {
            return None;
        }
        Some(
            v_flex()
                .flex_none()
                .px(px(16.))
                .py(px(12.))
                .gap(px(8.))
                .border_b_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .child(
                    h_flex()
                        .flex_none()
                        .gap(px(8.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(icon("sparkle").size(px(13.)).text_color(p.text_link))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(text.title.clone()),
                        )
                        .child(
                            icon_button("explanation-close", "x", t("conflicts.aiExplainClose"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.explanation = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .id("explanation")
                        .max_h(px(240.))
                        .text_size(px(12.))
                        .line_height(px(18.6))
                        .child(selectable(text.body.clone()).text_color(p.text_secondary))
                        .overflow_y_scrollbar(),
                ),
        )
    }

    /// One of the versions, with the places of the conflicts in it and the
    /// chosen one.
    fn pane(
        &self,
        id: &'static str,
        version: &Version,
        (places, active): (Vec<Option<Range<usize>>>, Option<usize>),
        scroll: &UniformListScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *cx.palette();
        let mut follow = |id: ElementId, on: bool| {
            let to = if on { 1. } else { 0. };
            motion::follow(id, to, motion::FAST, Curve::Smooth, window, cx)
        };
        // How much each conflict is the chosen one.
        let chosen: Vec<f32> = (0..places.len())
            .map(|block| follow((id, block).into(), Some(block) == active))
            .collect();
        // Less strong when it does not have the lines of the chosen conflict.
        let missing = |block: usize| places.get(block).is_none_or(Option::is_none);
        let faint = follow(id.into(), active.is_some_and(missing));
        let lines = version.lines.clone();
        let gutter = gutter_width(lines.len());
        let font = mono(cx);
        let this = cx.weak_entity();
        let list = uniform_list(id, lines.len(), move |range, _, _| {
            let row = |index: usize| {
                let hit = |place: &Option<Range<usize>>| {
                    place.as_ref().is_some_and(|place| place.contains(&index))
                };
                let block = places.iter().position(hit);
                let part = block.map_or(0., |block| chosen[block]);
                let this = this.clone();
                h_flex()
                    .id(index)
                    .h(LINE)
                    .min_w_full()
                    .child(
                        div()
                            .flex_none()
                            .w(gutter)
                            .h_full()
                            .pr(px(9.))
                            .text_right()
                            .text_color(p.text_tertiary)
                            .child((index + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .pl(CODE_SPACE - px(2.))
                            .pr(CODE_SPACE)
                            .border_l_2()
                            .border_color(p.conflict_active_ring.opacity(part))
                            .opacity(1. - 0.45 * faint)
                            .whitespace_nowrap()
                            .when(block.is_some(), |this| {
                                this.bg(mix(p.conflict_active_dim, p.conflict_active_soft, part))
                                    .hover(|style| style.bg(p.conflict_active_soft))
                            })
                            .child(lines[index].clone()),
                    )
                    .when_some(block, |row, block| {
                        row.cursor_pointer().on_click(move |_, window, cx| {
                            let _ = this
                                .update(cx, |this, cx| this.jump_to_original(block, window, cx));
                        })
                    })
            };
            range.map(row).collect::<Vec<_>>()
        });
        // It goes on under the last line, and moves away with the text.
        let left = scroll.0.borrow().base_handle.offset().x;
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(p.surface_primary)
            .font_family(font)
            .text_size(CODE_SIZE)
            .line_height(LINE)
            .child(column(&p).left(left).w(gutter))
            .child(
                list.size_full()
                    .py(px(8.))
                    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                    .with_width_from_item(Some(version.longest))
                    .track_scroll(scroll),
            )
            .vertical_scrollbar(scroll)
            .into_any_element()
    }

    /// Goes to a conflict of the file on disk, if it is still in the result.
    fn jump_to_original(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let Some(original) = open.file.blocks.get(index) else {
            return;
        };
        let same = |it: &ConflictBlock| {
            (&it.current, &it.incoming) == (&original.current, &original.incoming)
        };
        if let Some(index) = open.blocks.iter().position(same) {
            self.jump(index, window, cx);
        }
    }

    /// When one of the two versions scrolls, the other goes with it.
    fn scroll_together(&mut self) {
        let handle = |scroll: &UniformListScrollHandle| scroll.0.borrow().base_handle.clone();
        let (one, two) = (handle(&self.incoming_scroll), handle(&self.current_scroll));
        let moved = match (one.offset() != self.scrolled, two.offset() != self.scrolled) {
            (true, false) => one.offset(),
            (false, true) => two.offset(),
            // After a jump each one is where its conflict is.
            _ => {
                self.scrolled = one.offset();
                return;
            }
        };
        one.set_offset(moved);
        two.set_offset(moved);
        self.scrolled = moved;
    }

    fn result(&self, open: &Open, typing: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = *cx.palette();
        let editor = self.editor.read(cx);
        let gutter = gutter_width(editor.value().lines().count() + 1);
        let block = open.blocks.get(open.active);
        let place = block.and_then(|block| Some((block, bar_top(editor, block.start_line - 1)?)));
        let bar = place.map(|(block, top)| {
            h_flex()
                .absolute()
                .top(top)
                .left(gutter + px(8.))
                .h(px(36.))
                .px(px(3.))
                .gap(px(4.))
                .rounded_full()
                .border_1()
                .border_color(p.border_default)
                .bg(p.surface_primary)
                .shadow(p.shadow(Height::Middle))
                .occlude()
                .child(
                    h_flex()
                        .flex_none()
                        .px(px(8.))
                        .gap(px(4.))
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.warning_text)
                        .child(icon("warning-circle").size(px(10.)))
                        .child(tr!(
                            "conflicts.blockCount",
                            current = open.active + 1,
                            total = open.blocks.len()
                        )),
                )
                .children(self.choices("bar", block, true, cx))
        });
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(p.surface_input)
            .child(column(&p).left_0().w(gutter))
            .child(
                div().h_full().pl(gutter).pr(px(2.)).child(
                    Editor::new(&self.editor)
                        .appearance(false)
                        .bordered(false)
                        .aria_label(t("conflicts.result"))
                        .font_family(mono(cx))
                        .text_size(CODE_SIZE)
                        .line_height(LINE)
                        .h_full(),
                ),
            )
            .child(self.lines(gutter, place.map(|(_, top)| top), cx))
            .when(typing, |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .left(gutter)
                        .border_2()
                        .border_color(p.focus_ring),
                )
            })
            .children(bar)
            .into_any_element()
    }

    /// The line numbers of the result, and the line between the two versions of
    /// a conflict. It comes after the editor, to know where its rows are, and
    /// tells when the buttons of a conflict, drawn at `bar`, have to move.
    fn lines(
        &self,
        gutter: Pixels,
        bar: Option<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let p = *cx.palette();
        let editor = self.editor.clone();
        let marks = self.marks.clone();
        let font = gpui::font(mono(cx));
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                let state = editor.read(cx);
                let active = marks.borrow().active;
                let moved = active.and_then(|row| bar_top(state, row)) != bar;
                let rows = state.visible_row_range().unwrap_or_default();
                let place = |row| Some((row, state.row_bounds(row)?.top()));
                let rows: Vec<_> = rows.filter_map(place).collect();
                if moved {
                    let this = this.clone();
                    cx.defer(move |cx| {
                        let _ = this.update(cx, |_, cx| cx.notify());
                    });
                }
                let text = bounds.left() + gutter;
                // The color of a line starts with its text.
                window.paint_quad(fill(
                    Bounds::new(
                        point(text, bounds.top()),
                        size(CODE_SPACE, bounds.size.height),
                    ),
                    p.surface_input,
                ));
                for (row, top) in rows {
                    let number = SharedString::from((row + 1).to_string());
                    let run = TextRun {
                        len: number.len(),
                        font: font.clone(),
                        color: p.text_tertiary,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = window
                        .text_system()
                        .shape_line(number, CODE_SIZE, &[run], None);
                    let origin = point(text - px(9.) - line.width, top);
                    let _ = line.paint(origin, LINE, TextAlign::Left, None, window, cx);
                    if marks.borrow().rows.contains(&(row, Part::Separator)) {
                        let width = bounds.right() - CODE_SPACE * 2. - text;
                        let line = Bounds::new(point(text + CODE_SPACE, top), size(width, px(1.)));
                        window.paint_quad(fill(line, p.conflict_separator));
                    }
                }
            },
        )
        .absolute()
        .inset_0()
    }

    fn versions(
        &mut self,
        typing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.scroll_together();
        let p = *cx.palette();
        let vertical = Preferences::get(cx).vertical_merge;
        let Some(open) = &self.open else {
            return div().into_any_element();
        };
        let active = shown_block(open);
        let title = |text: SharedString, color| {
            h_flex()
                .flex_none()
                .h(px(32.))
                .px(px(12.))
                .border_b_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .font_family(FONT_CAPTION)
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(text.to_uppercase())
        };
        let part = |title: gpui::Div, body: AnyElement| {
            v_flex()
                .flex_1()
                .min_w_0()
                .min_h(px(150.))
                .border_b_1()
                .border_color(p.border_subtle)
                .child(title)
                .child(div().flex_1().min_h_0().child(body))
        };
        // Those already solved are like the rest of the file.
        let left = |places: &[Option<Range<usize>>]| -> Vec<_> {
            let places = places.iter().enumerate();
            let shown = |(index, place): (usize, &Option<Range<usize>>)| {
                let left = open.on_disk.contains(&Some(index));
                place.clone().filter(|_| left)
            };
            places.map(shown).collect()
        };
        let incoming = self.pane(
            "incoming-version",
            &open.incoming,
            (left(&open.incoming_places), active),
            &self.incoming_scroll,
            window,
            cx,
        );
        let current = self.pane(
            "current-version",
            &open.current,
            (left(&open.current_places), active),
            &self.current_scroll,
            window,
            cx,
        );
        let incoming = part(title(t("conflicts.incoming"), p.success_text), incoming).border_r_1();
        let current = part(title(t("conflicts.current"), p.signal), current);
        let sides = match vertical {
            true => v_flex().flex_grow(2.),
            false => h_flex().flex_grow(0.85).items_stretch(),
        };
        let result = part(
            title(t("conflicts.result"), p.warning_text),
            self.result(open, typing, cx),
        );
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                sides
                    .min_h_0()
                    .flex_basis(px(0.))
                    .child(incoming)
                    .child(current),
            )
            .child(
                result
                    .flex_basis(px(0.))
                    .when(!vertical, |this| this.flex_grow(1.15).min_h(px(190.))),
            )
            .into_any_element()
    }

    fn body(
        &mut self,
        left: usize,
        typing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *cx.palette();
        let push = self.session.read(cx).push_after_merge;
        let Some(open) = &self.open else {
            if left > 0 {
                let wait = loading(t("common.loading"), cx).flex_1();
                return appearing("conflicts-loading", wait).into_any_element();
            }
            let ready = v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(20.))
                .text_size(px(12.))
                .text_color(p.text_tertiary)
                .child(t("conflicts.readyContinue"))
                .child(
                    self.continue_button("conflicts-ready", 0, push, cx)
                        .icon(icon("check")),
                );
            return appearing("ready", ready).into_any_element();
        };
        let main = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.toolbar(open, cx));
        if open.file.binary {
            let note = match open.side {
                Some(_) => t("conflicts.selectionPending"),
                None => t("conflicts.chooseVersion"),
            };
            return main
                .child(
                    v_flex()
                        .items_center()
                        .p(px(24.))
                        .gap(px(12.))
                        .child(icon("file-lock").size(px(34.)).text_color(p.warning))
                        .child(
                            div()
                                .text_size(px(15.2))
                                .line_height(px(22.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_secondary)
                                .child(t("conflicts.binaryTitle")),
                        )
                        .child(secondary_text(t("conflicts.binaryHelp"), cx))
                        .child(
                            secondary_text(note, cx)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.signal),
                        ),
                )
                .into_any_element();
        }
        let base = {
            let shown = self.show_base;
            let height = (LINE * (open.base.lines.len() as f32) + px(16.)).min(px(140.));
            v_flex()
                .flex_none()
                .border_b_1()
                .border_color(p.border_subtle)
                .bg(p.surface_secondary)
                .child(
                    h_flex()
                        .id("common-base")
                        .h(px(32.))
                        .px(px(16.))
                        .gap(px(3.))
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(p.text_secondary)
                        .child(disclosure(shown, p.text_secondary))
                        .child(t("conflicts.base"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_base = !this.show_base;
                            cx.notify();
                        })),
                )
                .when(shown, |this| {
                    let scroll = UniformListScrollHandle::new();
                    this.child(div().h(height).child(self.pane(
                        "base-version",
                        &open.base,
                        (Vec::new(), None),
                        &scroll,
                        window,
                        cx,
                    )))
                })
        };
        let bar = self.block_bar(open, cx).into_any_element();
        let explanation = self
            .explanation(open, cx)
            .map(IntoElement::into_any_element);
        main.child(bar)
            .children(explanation)
            .child(base)
            .child(self.versions(typing, window, cx))
            .into_any_element()
    }

    fn footer(&self, left: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = *cx.palette();
        let total = self.files.len();
        let push = self.session.read(cx).push_after_merge;
        h_flex()
            .flex_none()
            .h(px(56.))
            .px(px(16.))
            .gap(px(12.))
            .justify_between()
            .rounded_b(RADIUS_COVER - px(1.))
            .border_t_1()
            .border_color(p.border_subtle)
            .bg(p.surface_primary)
            .child(
                h_flex()
                    .gap(px(8.))
                    .text_size(px(11.))
                    .text_color(p.text_secondary)
                    .child(icon("git-merge").size(px(11.)))
                    .child(tr!(
                        "conflicts.wizardStep",
                        resolved = total - left.min(total),
                        total = total
                    ))
                    .when(push, |this| {
                        this.child(badge(t("mergeWorkspace.mergeAndPush"), Tone::Info, cx))
                    }),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(self.reload_button("footer-reload", cx))
                    .child(self.hide_button("footer-hide", "eye-slash", cx)),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        pill("footer-abort", t("conflicts.abort"))
                            .disabled(self.busy)
                            .on_click(|_, window, cx| menus::abort_operation(window, cx)),
                    )
                    .child(self.continue_button("footer-continue", left, push, cx)),
            )
    }
}

/// The bars over the text of a file.
fn toolbar(height: f32, space: f32, p: &Palette) -> gpui::Div {
    h_flex()
        .flex_none()
        .w_full()
        .min_h(px(height))
        .flex_wrap()
        .px(px(16.))
        .py(px(space))
        .gap(px(12.))
        .border_b_1()
        .border_color(p.border_subtle)
}

/// Room of the line numbers of a text.
fn gutter_width(lines: usize) -> Pixels {
    #[expect(clippy::cast_precision_loss, reason = "a number of digits")]
    let digits = lines.to_string().len() as f32;
    GUTTER.max(px(18. + 6.7 * digits))
}

/// Where the buttons of the conflict that starts at a row go: over the row and
/// the empty one above it.
fn bar_top(editor: &EditorState, row: usize) -> Option<Pixels> {
    let row = editor.row_bounds(row)?;
    let frame = editor.input_bounds();
    let top = row.bottom() - frame.top() - LINE * (BAR_ROWS as f32 + 1.);
    // The editor starts under its own margin.
    (top >= -LINE && top < frame.size.height).then_some(top + px(8. + 3.))
}

/// The column behind the line numbers.
fn column(p: &Palette) -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .h_full()
        .border_r_1()
        .border_color(p.border_subtle)
        .bg(p.surface_secondary)
}

/// The full triangle of what opens under its title.
fn disclosure(open: bool, color: gpui::Hsla) -> impl IntoElement {
    let triangle = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let (long, short) = (px(7.2), px(6.2));
            let start = bounds.origin;
            let (second, third) = match open {
                true => (point(long, px(0.)), point(long / 2., short)),
                false => (point(short, long / 2.), point(px(0.), long)),
            };
            let mut path = PathBuilder::fill();
            path.move_to(start);
            path.line_to(start + second);
            path.line_to(start + third);
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    );
    triangle.flex_none().size(px(7.2))
}

pub fn discard_question() -> Question {
    Question {
        title: t("conflicts.discardTitle"),
        message: t("conflicts.discardConfirm"),
        action: t("common.continue"),
        danger: true,
    }
}

/// Names a conflict by its text, which stays the same when others go away.
fn key_of(block: &ConflictBlock) -> String {
    format!("{}\u{0}{}", block.current, block.incoming)
}

/// The place of the active conflict among those of the file on disk.
fn shown_block(open: &Open) -> Option<usize> {
    open.on_disk.get(open.active).copied().flatten()
}

/// Finds the conflicts left in a text among those it had at first. Two of them
/// can say the same: the lines around tell which is which.
fn same_blocks(
    text: &str,
    left: &[ConflictBlock],
    first: &str,
    all: &[ConflictBlock],
) -> Vec<Option<usize>> {
    /// Lines that are compared before and after a conflict.
    const AROUND: usize = 60;
    let keys: Vec<_> = all.iter().map(key_of).collect();
    let lines: [Vec<&str>; 2] = [text, first].map(|text| text.lines().collect());
    let alike = |one: &ConflictBlock, other: &ConflictBlock| {
        let before = [(0, one), (1, other)];
        let before = before.map(|(of, it)| lines[of][..it.start_line - 1].iter().rev());
        let after = [(0, one), (1, other)];
        let after = after.map(|(of, it)| lines[of][it.end_line..].iter());
        let equal = |(a, b): &(&&str, &&str)| a == b;
        let [a, b] = before;
        let before = a.zip(b).take(AROUND).take_while(equal).count();
        let [a, b] = after;
        before + a.zip(b).take(AROUND).take_while(equal).count()
    };
    let mut next = 0;
    let mut found = Vec::with_capacity(left.len());
    for (index, block) in left.iter().enumerate() {
        let key = key_of(block);
        let same: Vec<_> = (next..all.len()).filter(|it| keys[*it] == key).collect();
        let still = left[index..].iter().filter(|it| key_of(it) == key).count();
        // The ones after this one need a place too.
        let free = (same.len() + 1).saturating_sub(still).max(1);
        let place = match same.len() {
            0 | 1 => same.first().copied(),
            _ => {
                let choices = same.iter().take(free).copied();
                // The first of those that are equally alike.
                choices.rev().max_by_key(|it| alike(block, &all[*it]))
            }
        };
        next = place.map_or(next, |place| place + 1);
        found.push(place);
    }
    found
}

impl Render for Conflicts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let remaining = self.remaining(cx);
        let left = remaining.len();
        let total = self.files.len();
        let session = self.session.read(cx);
        let push = match session.push_after_merge {
            true => format!(
                "{} • {}",
                t("mergeWorkspace.stepPush"),
                session.current_branch()
            )
            .into(),
            false => t("mergeWorkspace.stepPush"),
        };
        let progress = format!(
            "{} • {}/{total}",
            t("conflicts.title"),
            total - left.min(total)
        );
        let typing = self.editor.focus_handle(cx).is_focused(window);
        let body = self.body(left, typing, window, cx);
        cover(cx)
            .track_focus(&self.focus)
            .occlude()
            .on_action(
                cx.listener(|this, _: &RestoreInspector, window, cx| this.escape(window, cx)),
            )
            .child(self.header(&remaining, cx))
            .child(stepper(
                vec![
                    (t("mergeWorkspace.stepPreview"), Step::Done),
                    (progress.into(), Step::Active),
                    (push, Step::Next),
                ],
                cx,
            ))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.file_list(&remaining, window, cx))
                    .child(body),
            )
            .child(self.footer(left, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str =
        "one\n<<<<<<< ours\na\nb\n||||||| base\nz\n=======\nc\n>>>>>>> theirs\ntwo\n";

    #[test]
    fn every_line_of_a_conflict_has_its_part() {
        let blocks = parse_conflict_blocks(TEXT);
        use Part::{Base, Current, Incoming, Marker, Separator};
        let expected = [
            Marker, Current, Current, Marker, Base, Separator, Incoming, Marker,
        ];
        assert_eq!(parts(&blocks[0]), expected);
        assert_eq!(
            blocks[0].end_line + 1 - blocks[0].start_line,
            expected.len()
        );
    }

    #[test]
    fn choices_replace_the_whole_conflict() {
        let blocks = parse_conflict_blocks(TEXT);
        let block = &blocks[0];
        let apply = |choice: Choice| {
            let mut text = TEXT.to_owned();
            text.replace_range(
                block.start_offset..block.end_offset,
                &choice.text(block).unwrap(),
            );
            text
        };
        assert_eq!(apply(Choice::Current), "one\na\nb\ntwo\n");
        assert_eq!(apply(Choice::Incoming), "one\nc\ntwo\n");
        assert_eq!(apply(Choice::Both), "one\na\nb\nc\ntwo\n");
        assert_eq!(Choice::Smart.text(block), None);
    }

    #[test]
    fn conflicts_that_say_the_same_keep_their_place() {
        let twin = "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n";
        let first = format!("one\n{twin}two\n{twin}three\n{twin}four\n");
        let all = parse_conflict_blocks(&first);
        let left = |text: &str| same_blocks(text, &parse_conflict_blocks(text), &first, &all);
        assert_eq!(left(&first), [Some(0), Some(1), Some(2)]);
        // Each of them can be solved before the others.
        let text = format!("one\na\ntwo\n{twin}three\n{twin}four\n");
        assert_eq!(left(&text), [Some(1), Some(2)]);
        let text = format!("one\n{twin}two\nb\nthree\n{twin}four\n");
        assert_eq!(left(&text), [Some(0), Some(2)]);
        let text = format!("one\na\ntwo\nb\nthree\n{twin}four\n");
        assert_eq!(left(&text), [Some(2)]);
        // One that was written by hand is none of them.
        let text = first.replacen("\na\n", "\nhand\n", 1);
        assert_eq!(left(&text), [None, Some(1), Some(2)]);
    }

    #[test]
    fn only_typed_text_is_by_hand() {
        let mut written = Written::default();
        written.made("a conflict");
        written.read("a conflict");
        assert!(!written.by_hand);
        written.read("a conflict!");
        assert!(written.by_hand);
        // Undo, then a button.
        written.read("a conflict");
        assert!(!written.by_hand);
        written.made("solved");
        assert!(!written.by_hand);
    }

    #[test]
    fn equal_conflicts_have_different_places() {
        let sides = ["x\n", "", "x\n"].map(str::to_owned);
        let found = places("a\nx\nb\nx\n", sides.into_iter());
        assert_eq!(found, [Some(1..2), None, Some(3..4)]);
    }
}
