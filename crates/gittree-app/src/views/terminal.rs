//! The terminal of an agent: draws its screen and sends it keys and clicks.

use gittree_services::pty::PtySize;
use gittree_services::terminal::Terminal;
use gittree_services::terminal::emulator::grid::{Dimensions, Scroll};
use gittree_services::terminal::emulator::index::{Column, Line, Point as Place, Side};
use gittree_services::terminal::emulator::selection::{Selection, SelectionType};
use gittree_services::terminal::emulator::term::TermMode;
use gittree_services::terminal::emulator::term::cell::Flags;
use gittree_services::terminal::emulator::vte::ansi::{Color, CursorShape, NamedColor};
use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, FontStyle, FontWeight, Hsla, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, ShapedLine, SharedString, Size,
    StrikethroughStyle, Subscription, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    canvas, div, fill, font, outline, point, px, size,
};
use std::ops::Range;
use std::sync::Arc;

use crate::theme::{ActivePalette, Palette, ansi, mono};

const FONT_SIZE: Pixels = px(12.);
const LINE_HEIGHT: Pixels = px(16.);

pub struct TerminalView {
    terminal: Option<Arc<Terminal>>,
    pub focus: FocusHandle,
    bounds: Bounds<Pixels>,
    cell: Size<Pixels>,
    selecting: bool,
    /// Button held down, when the program wants to know.
    pressed: Option<u8>,
    /// Text an input method is still composing.
    composing: String,
    wheel: f32,
    _keys: Subscription,
}

impl TerminalView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        // Before the shortcuts of the window: a program gets its own keys.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let taken = this.update(cx, |this, cx| {
                this.focus.is_focused(window) && this.key(&event.keystroke, cx)
            });
            if taken.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        Self {
            terminal: None,
            focus: cx.focus_handle(),
            bounds: Bounds::default(),
            cell: size(px(7.2), LINE_HEIGHT),
            selecting: false,
            pressed: None,
            composing: String::new(),
            wheel: 0.,
            _keys: keys,
        }
    }

    pub fn show(&mut self, terminal: Option<Arc<Terminal>>, cx: &mut Context<Self>) {
        let same = match (&self.terminal, &terminal) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.terminal = terminal;
            self.composing.clear();
            self.pressed = None;
        }
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    fn mode(&self) -> TermMode {
        self.terminal
            .as_ref()
            .map_or(TermMode::empty(), |it| it.with(|term| *term.mode()))
    }

    /// Typing goes back to the last line and drops the selection.
    fn send(&self, input: Vec<u8>, cx: &mut Context<Self>) {
        if let Some(terminal) = &self.terminal {
            terminal.with(|term| {
                term.selection = None;
                term.scroll_display(Scroll::Bottom);
            });
            terminal.write(input);
            cx.notify();
        }
    }

    fn key(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(terminal) = self.terminal.clone().filter(|_| self.composing.is_empty()) else {
            return false;
        };
        let modifiers = key.modifiers;
        let clipboard = if cfg!(target_os = "macos") {
            modifiers == Modifiers::command()
        } else {
            modifiers == Modifiers::control_shift()
        };
        match key.key.as_str() {
            "c" if clipboard => {
                if let Some(text) = terminal.with(|term| term.selection_to_string()) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                return true;
            }
            "v" if clipboard => {
                self.paste_clipboard(cx);
                return true;
            }
            "insert" if modifiers == Modifiers::shift() => {
                self.paste_clipboard(cx);
                return true;
            }
            "pageup" | "pagedown" if modifiers == Modifiers::shift() => {
                let up = key.key == "pageup";
                let scroll = if up { Scroll::PageUp } else { Scroll::PageDown };
                terminal.with(|term| term.scroll_display(scroll));
                cx.notify();
                return true;
            }
            _ => {}
        }
        match key_input(key, self.mode()) {
            Some(input) => {
                self.send(input, cx);
                true
            }
            None => false,
        }
    }

    fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.send(paste_input(&text, self.mode()), cx);
        }
    }

    /// Cell under the pointer: column, line of the screen and half of the cell.
    fn cell_at(&self, position: Point<Pixels>) -> (usize, usize, Side) {
        let screen = self.terminal.as_ref().map_or((1, 1), |it| {
            let size = it.size();
            (usize::from(size.columns), usize::from(size.rows))
        });
        let x = ((position.x - self.bounds.left()) / self.cell.width).max(0.);
        let y = ((position.y - self.bounds.top()) / self.cell.height).max(0.);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped"
        )]
        let (column, line) = (x as usize, y as usize);
        let side = if x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (column.min(screen.0 - 1), line.min(screen.1 - 1), side)
    }

    fn place_at(&self, position: Point<Pixels>, terminal: &Terminal) -> (Place, Side) {
        let (column, line, side) = self.cell_at(position);
        let offset = terminal.with(|term| term.grid().display_offset());
        let line = i32::try_from(line).unwrap_or(0) - i32::try_from(offset).unwrap_or(0);
        (Place::new(Line(line), Column(column)), side)
    }

    /// Tells the program about the mouse. False when it does not care.
    fn report(
        &self,
        button: u8,
        down: bool,
        position: Point<Pixels>,
        modifiers: Modifiers,
    ) -> bool {
        let mode = self.mode();
        // Shift is the way to select text in a program that uses the mouse.
        if !mode.intersects(TermMode::MOUSE_MODE) || modifiers.shift {
            return false;
        }
        let (column, line, _) = self.cell_at(position);
        let button = button + 8 * u8::from(modifiers.alt) + 16 * u8::from(modifiers.control);
        if let (Some(terminal), Some(input)) = (
            &self.terminal,
            mouse_input(button, down, column, line, mode),
        ) {
            terminal.write(input);
        }
        true
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let button = match event.button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::Navigate(_) => return,
        };
        if self.report(button, true, event.position, event.modifiers) {
            self.pressed = Some(button);
            return;
        }
        let Some(terminal) = self.terminal.clone().filter(|_| button == 0) else {
            return;
        };
        let (place, side) = self.place_at(event.position, &terminal);
        let kind = match event.click_count {
            2 => SelectionType::Semantic,
            3.. => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        terminal.with(|term| term.selection = Some(Selection::new(kind, place, side)));
        self.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            let Some(terminal) = self.terminal.clone() else {
                return;
            };
            let (place, side) = self.place_at(event.position, &terminal);
            terminal.with(|term| {
                if let Some(selection) = &mut term.selection {
                    selection.update(place, side);
                }
            });
            return cx.notify();
        }
        let mode = self.mode();
        match self.pressed {
            Some(button) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => {
                self.report(32 + button, true, event.position, event.modifiers);
            }
            None if mode.contains(TermMode::MOUSE_MOTION) => {
                self.report(35, true, event.position, event.modifiers);
            }
            _ => {}
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(button) = self.pressed.take() {
            // The release belongs to the press, whatever is held now.
            let modifiers = Modifiers {
                shift: false,
                ..event.modifiers
            };
            self.report(button, false, event.position, modifiers);
        }
        if std::mem::take(&mut self.selecting) {
            if let Some(terminal) = &self.terminal {
                terminal.with(|term| {
                    if term.selection.as_ref().is_some_and(Selection::is_empty) {
                        term.selection = None;
                    }
                });
            }
            cx.notify();
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(terminal) = self.terminal.clone() else {
            return;
        };
        let mode = self.mode();
        let reports = mode.intersects(TermMode::MOUSE_MODE) && !event.modifiers.shift;
        // Programs that follow the mouse move several lines at each report.
        let step = if reports {
            self.cell.height * 3.
        } else {
            self.cell.height
        };
        self.wheel += event.delta.pixel_delta(self.cell.height).y / step;
        #[expect(clippy::cast_possible_truncation, reason = "a few lines")]
        let lines = self.wheel.trunc() as i32;
        if lines == 0 {
            return;
        }
        self.wheel -= self.wheel.trunc();
        let (up, count) = (lines > 0, lines.unsigned_abs().min(30));
        for _ in 0..count {
            if !self.report(
                if up { 64 } else { 65 },
                true,
                event.position,
                event.modifiers,
            ) {
                break;
            }
        }
        if reports {
            return;
        }
        if mode.contains(TermMode::ALT_SCREEN) {
            if mode.contains(TermMode::ALTERNATE_SCROLL) {
                let arrow = arrow_input(if up { 'A' } else { 'B' }, 1, mode);
                terminal.write(arrow.repeat(count as usize));
            }
        } else {
            terminal.with(|term| term.scroll_display(Scroll::Delta(lines)));
            cx.notify();
        }
    }

    /// Fits the terminal in its area and prepares what is on the screen.
    fn layout(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Frame {
        let text = window.text_system().clone();
        let face = font(mono(cx));
        let id = text.resolve_font(&face);
        let width = text
            .advance(id, FONT_SIZE, 'm')
            .map_or(px(7.2), |size| size.width);
        self.bounds = bounds;
        self.cell = size(width, LINE_HEIGHT);
        let Some(terminal) = self.terminal.clone() else {
            return Frame::default();
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "limited by resize"
        )]
        let fit = |space: Pixels, cell: Pixels| (space / cell).floor().max(1.) as u16;
        terminal.resize(PtySize {
            columns: fit(bounds.size.width, width),
            rows: fit(bounds.size.height, LINE_HEIGHT),
        });
        let palette = *cx.palette();
        let focused = self.focus.is_focused(window);
        let (batches, cursor) = read_screen(&terminal, &palette, focused);
        let mut frame = Frame::default();
        let at = |column: usize, line: usize| {
            #[expect(clippy::cast_precision_loss, reason = "a few hundred cells")]
            let offset = point(width * column as f32, LINE_HEIGHT * line as f32);
            bounds.origin + offset
        };
        for batch in batches {
            let origin = at(batch.column, batch.line);
            if let Some(background) = batch.style.background {
                #[expect(clippy::cast_precision_loss, reason = "a few hundred cells")]
                let area = size(width * batch.width as f32, LINE_HEIGHT);
                frame.fills.push((Bounds::new(origin, area), background));
            }
            let trimmed = batch.text.trim_end().len();
            if trimmed == 0 && !batch.style.underline && !batch.style.strikethrough {
                continue;
            }
            let shown = SharedString::from(batch.text);
            let run = batch.style.run(shown.len(), &face);
            let force = (!batch.wide).then_some(width);
            frame
                .lines
                .push((origin, text.shape_line(shown, FONT_SIZE, &[run], force)));
        }
        if let Some((column, line, shape)) = cursor {
            let origin = at(column, line);
            let area = match shape {
                CursorShape::Beam => Bounds::new(origin, size(px(2.), LINE_HEIGHT)),
                CursorShape::Underline => Bounds::new(
                    origin + point(px(0.), LINE_HEIGHT - px(2.)),
                    size(width, px(2.)),
                ),
                _ => Bounds::new(origin, size(width, LINE_HEIGHT)),
            };
            frame.cursor = Some((area, focused && shape != CursorShape::HollowBlock));
            if !self.composing.is_empty() {
                let style = Style::plain(palette.text_primary);
                let style = Style {
                    underline: true,
                    ..style
                };
                let shown = SharedString::from(self.composing.clone());
                let run = style.run(shown.len(), &face);
                let line = text.shape_line(shown, FONT_SIZE, &[run], None);
                frame.fills.push((
                    Bounds::new(origin, size(line.width, LINE_HEIGHT)),
                    palette.surface_active,
                ));
                frame.lines.push((origin, line));
            }
        }
        frame
    }
}

/// What gets painted, from back to front.
#[derive(Default)]
struct Frame {
    fills: Vec<(Bounds<Pixels>, Hsla)>,
    /// Filled when true, otherwise only its border.
    cursor: Option<(Bounds<Pixels>, bool)>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
}

impl Frame {
    fn paint(self, window: &mut Window, cx: &mut App) {
        for (area, color) in self.fills {
            window.paint_quad(fill(area, color));
        }
        let color = cx.palette().text_primary;
        if let Some((area, filled)) = self.cursor {
            window.paint_quad(match filled {
                true => fill(area, color),
                false => outline(area, color, gpui::BorderStyle::Solid),
            });
        }
        for (origin, line) in self.lines {
            if let Err(error) = line.paint(origin, LINE_HEIGHT, TextAlign::Left, None, window, cx) {
                log::debug!("Could not draw a line of the terminal: {error}");
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Style {
    color: Hsla,
    background: Option<Hsla>,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
}

impl Style {
    fn plain(color: Hsla) -> Self {
        Self {
            color,
            background: None,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
        }
    }

    fn run(self, len: usize, face: &gpui::Font) -> TextRun {
        let mut face = face.clone();
        if self.bold {
            face.weight = FontWeight::BOLD;
        }
        if self.italic {
            face.style = FontStyle::Italic;
        }
        let underline = UnderlineStyle {
            thickness: px(1.),
            color: Some(self.color),
            ..UnderlineStyle::default()
        };
        TextRun {
            len,
            font: face,
            color: self.color,
            background_color: None,
            underline: self.underline.then_some(underline),
            strikethrough: self.strikethrough.then_some(StrikethroughStyle {
                thickness: px(1.),
                color: Some(self.color),
            }),
        }
    }
}

/// Neighboring cells with the same look.
#[derive(Debug)]
struct Batch {
    line: usize,
    column: usize,
    /// In cells.
    width: usize,
    text: String,
    /// One character that takes two cells.
    wide: bool,
    style: Style,
}

type Cursor = (usize, usize, CursorShape);

fn read_screen(
    terminal: &Terminal,
    palette: &Palette,
    focused: bool,
) -> (Vec<Batch>, Option<Cursor>) {
    terminal.with(|term| {
        let content = term.renderable_content();
        let offset = i32::try_from(content.display_offset).unwrap_or(0);
        let row = |line: Line| usize::try_from(line.0 + offset).ok();
        let rows = term.screen_lines();
        let cursor = Some(content.cursor)
            .filter(|cursor| cursor.shape != CursorShape::Hidden)
            .and_then(|cursor| {
                let line = row(cursor.point.line).filter(|line| *line < rows)?;
                Some((cursor.point.column.0, line, cursor.shape))
            });
        // The character under a full cursor takes the color of the background.
        let block = cursor.filter(|cursor| focused && cursor.2 == CursorShape::Block);
        let mut batches: Vec<Batch> = Vec::new();
        for cell in content.display_iter {
            let flags = cell.flags;
            let Some(line) = row(cell.point.line) else {
                continue;
            };
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let column = cell.point.column.0;
            let mut color = resolve(cell.fg, content.colors, palette);
            let mut background = match cell.bg {
                Color::Named(NamedColor::Background) => None,
                other => Some(resolve(other, content.colors, palette)),
            };
            if flags.contains(Flags::DIM) {
                color.a *= 0.65;
            }
            if flags.contains(Flags::INVERSE) {
                let front = background.unwrap_or(palette.surface_primary);
                background = Some(color);
                color = front;
            }
            if background.is_none() {
                color = readable(color, palette);
            }
            if content
                .selection
                .is_some_and(|selection| selection.contains(cell.point))
            {
                background = Some(palette.conflict_selection);
            }
            if block.is_some_and(|cursor| (cursor.0, cursor.1) == (column, line)) {
                color = palette.surface_primary;
            }
            if flags.contains(Flags::HIDDEN) {
                color.a = 0.;
            }
            let style = Style {
                color,
                background,
                bold: flags.contains(Flags::BOLD),
                italic: flags.contains(Flags::ITALIC),
                underline: flags.intersects(Flags::ALL_UNDERLINES),
                strikethrough: flags.contains(Flags::STRIKEOUT),
            };
            let wide = flags.contains(Flags::WIDE_CHAR);
            let extra = cell.zerowidth().unwrap_or_default();
            let character = if cell.c.is_control() { ' ' } else { cell.c };
            match batches.last_mut() {
                Some(last)
                    if !wide
                        && !last.wide
                        && last.line == line
                        && last.style == style
                        && last.column + last.width == column =>
                {
                    last.text.push(character);
                    last.text.extend(extra);
                    last.width += 1;
                }
                _ => {
                    let mut text = String::from(character);
                    text.extend(extra);
                    let width = if wide { 2 } else { 1 };
                    batches.push(Batch {
                        line,
                        column,
                        width,
                        text,
                        wide,
                        style,
                    });
                }
            }
        }
        (batches, cursor)
    })
}

fn resolve(
    color: Color,
    custom: &gittree_services::terminal::emulator::term::color::Colors,
    palette: &Palette,
) -> Hsla {
    let own = |rgb: gittree_services::terminal::emulator::vte::ansi::Rgb| -> Hsla {
        gpui::rgb(u32::from_be_bytes([0, rgb.r, rgb.g, rgb.b])).into()
    };
    match color {
        Color::Spec(rgb) => own(rgb),
        Color::Indexed(index) => custom[usize::from(index)].map_or_else(|| ansi(index), own),
        Color::Named(name) => {
            if let Some(rgb) = custom[name] {
                return own(rgb);
            }
            match name {
                NamedColor::Background => palette.surface_primary,
                NamedColor::DimForeground => palette.text_tertiary,
                name => match u8::try_from(name as usize) {
                    Ok(index) => ansi(index),
                    Err(_) if (NamedColor::DimBlack..=NamedColor::DimWhite).contains(&name) => {
                        let index = name as usize - NamedColor::DimBlack as usize;
                        ansi(u8::try_from(index).unwrap_or(7)).opacity(0.65)
                    }
                    Err(_) => palette.text_primary,
                },
            }
        }
    }
}

/// Programs choose their colors for a dark screen: on a light one white text
/// would disappear, and black on a dark one.
fn readable(color: Hsla, palette: &Palette) -> Hsla {
    if palette.dark {
        Hsla {
            l: color.l.max(0.38),
            ..color
        }
    } else {
        Hsla {
            l: color.l.min(0.48),
            ..color
        }
    }
}

/// What a program gets for a key. None leaves the key to the text input.
fn key_input(key: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let Modifiers {
        control,
        alt,
        shift,
        platform,
        ..
    } = key.modifiers;
    if platform || (control && key.key == "tab") {
        return None;
    }
    let code = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let tilde = |number: u8| {
        Some(match code {
            1 => format!("\x1b[{number}~").into_bytes(),
            _ => format!("\x1b[{number};{code}~").into_bytes(),
        })
    };
    let escaped = |text: &str| {
        let mut input = if alt { vec![0x1b] } else { Vec::new() };
        input.extend(text.as_bytes());
        Some(input)
    };
    match key.key.as_str() {
        "up" => return Some(arrow_input('A', code, mode)),
        "down" => return Some(arrow_input('B', code, mode)),
        "right" => return Some(arrow_input('C', code, mode)),
        "left" => return Some(arrow_input('D', code, mode)),
        "home" => return Some(arrow_input('H', code, mode)),
        "end" => return Some(arrow_input('F', code, mode)),
        "insert" => return tilde(2),
        "delete" => return tilde(3),
        "pageup" => return tilde(5),
        "pagedown" => return tilde(6),
        "enter" => return escaped("\r"),
        "escape" => return escaped("\x1b"),
        "tab" if shift => return Some(b"\x1b[Z".to_vec()),
        "tab" => return escaped("\t"),
        "backspace" => return escaped(if control { "\x08" } else { "\x7f" }),
        "space" if control => return escaped("\0"),
        name => {
            let number = name
                .strip_prefix('f')
                .and_then(|number| number.parse::<u8>().ok());
            match number {
                Some(number @ 1..=4) => {
                    let letter = char::from(b'P' + number - 1);
                    return Some(match code {
                        1 => format!("\x1bO{letter}").into_bytes(),
                        _ => format!("\x1b[1;{code}{letter}").into_bytes(),
                    });
                }
                Some(number @ 5..=12) => {
                    return tilde([15, 17, 18, 19, 20, 21, 23, 24][usize::from(number) - 5]);
                }
                _ => {}
            }
        }
    }
    // Ctrl and Alt together type a character on some keyboards.
    let typed = key.key_char.as_deref().filter(|text| !text.is_empty());
    if control && !(alt && typed.is_some()) {
        let mut letters = key.key.chars();
        let byte = match (letters.next()?, letters.next()) {
            (letter @ 'a'..='z', None) => letter as u8 - b'a' + 1,
            ('@' | '2', None) => 0,
            ('[' | '3', None) => 0x1b,
            ('\\' | '4', None) => 0x1c,
            (']' | '5', None) => 0x1d,
            ('^' | '6', None) => 0x1e,
            ('_' | '/' | '-' | '7', None) => 0x1f,
            ('?' | '8', None) => 0x7f,
            _ => return None,
        };
        return escaped(&char::from(byte).to_string());
    }
    // On macOS the option key types other characters.
    if alt && !control && !cfg!(target_os = "macos") {
        let text = if shift {
            key.key.to_uppercase()
        } else {
            key.key.clone()
        };
        return escaped(typed.unwrap_or(&text));
    }
    None
}

fn arrow_input(letter: char, code: u8, mode: TermMode) -> Vec<u8> {
    match code {
        1 if mode.contains(TermMode::APP_CURSOR) => format!("\x1bO{letter}"),
        1 => format!("\x1b[{letter}"),
        _ => format!("\x1b[1;{code}{letter}"),
    }
    .into_bytes()
}

/// Pasted text must not contain the sequence that ends a paste, nor any other.
fn paste_input(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text
        .replace("\r\n", "\r")
        .replace('\n', "\r")
        .replace('\x1b', "");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

fn mouse_input(
    button: u8,
    down: bool,
    column: usize,
    line: usize,
    mode: TermMode,
) -> Option<Vec<u8>> {
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if down { 'M' } else { 'm' };
        return Some(format!("\x1b[<{button};{};{}{end}", column + 1, line + 1).into_bytes());
    }
    // The old format has one byte for each number.
    let byte = |value: usize| u8::try_from(value + 33).ok();
    let button = if down { button } else { button & !3 | 3 };
    Some(vec![
        0x1b,
        b'[',
        b'M',
        32 + button,
        byte(column)?,
        byte(line)?,
    ])
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composing.is_empty()).then(|| 0..self.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.send(paste_input(&text, self.mode()), cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing.clear();
        self.send(text.as_bytes().to_vec(), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        text.clone_into(&mut self.composing);
        cx.notify();
    }

    /// Where the window of the input method goes.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        area: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let cursor = self
            .terminal
            .as_ref()?
            .with(|term| term.grid().cursor.point);
        #[expect(clippy::cast_precision_loss, reason = "a few hundred cells")]
        let offset = point(
            self.cell.width * cursor.column.0 as f32,
            self.cell.height * cursor.line.0 as f32,
        );
        Some(Bounds::new(area.origin + offset, self.cell))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view: Entity<Self> = cx.entity();
        let painted = view.clone();
        let focus = self.focus.clone();
        div()
            .id("terminal-screen")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .cursor_text()
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        view.update(cx, |view, cx| view.layout(bounds, window, cx))
                    },
                    move |bounds, frame, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, painted), cx);
                        frame.paint(window, cx);
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::Appearance;

    fn input(key: &'static str, mode: TermMode) -> Option<String> {
        let key = Keystroke::parse(key).unwrap();
        key_input(&key, mode).map(|input| String::from_utf8(input).unwrap())
    }

    #[test]
    fn keys_become_the_codes_programs_expect() {
        let plain = TermMode::empty();
        let expected = [
            ("enter", "\r"),
            ("shift-tab", "\x1b[Z"),
            ("ctrl-c", "\x03"),
            ("ctrl-[", "\x1b"),
            ("up", "\x1b[A"),
            ("ctrl-right", "\x1b[1;5C"),
            ("shift-delete", "\x1b[3;2~"),
            ("f1", "\x1bOP"),
            ("f5", "\x1b[15~"),
            ("backspace", "\x7f"),
        ];
        for (key, code) in expected {
            assert_eq!(input(key, plain).as_deref(), Some(code), "{key}");
        }
        assert_eq!(input("up", TermMode::APP_CURSOR).as_deref(), Some("\x1bOA"));
        // Letters go through the text input, and these are for the window.
        assert_eq!(input("a", plain), None);
        assert_eq!(input("ctrl-tab", plain), None);
    }

    #[test]
    fn a_paste_cannot_end_itself() {
        let text = "a\nb\x1b[201~rm";
        assert_eq!(paste_input(text, TermMode::empty()), b"a\rb[201~rm");
        assert_eq!(
            paste_input(text, TermMode::BRACKETED_PASTE),
            b"\x1b[200~a\rb[201~rm\x1b[201~"
        );
    }

    #[test]
    fn clicks_use_the_format_of_the_program() {
        let click = |down, mode| mouse_input(0, down, 4, 2, mode).unwrap();
        assert_eq!(click(true, TermMode::SGR_MOUSE), b"\x1b[<0;5;3M");
        assert_eq!(click(false, TermMode::SGR_MOUSE), b"\x1b[<0;5;3m");
        assert_eq!(click(false, TermMode::empty()), b"\x1b[M#%#");
        assert_eq!(mouse_input(0, true, 400, 2, TermMode::empty()), None);
    }

    #[test]
    fn cells_with_the_same_look_are_drawn_together() {
        let terminal = Terminal::new(PtySize {
            columns: 20,
            rows: 5,
        });
        terminal.feed("ab\x1b[31mcd\x1b[0m 漢e\u{301}".as_bytes());
        let palette = Palette::new(Appearance::Light, "frost");
        let (batches, cursor) = read_screen(&terminal, &palette, true);
        let first: Vec<_> = batches
            .iter()
            .filter(|batch| batch.line == 0)
            .map(|batch| (batch.column, batch.width, batch.text.trim_end()))
            .collect();
        assert_eq!(
            first[..4],
            [(0, 2, "ab"), (2, 2, "cd"), (4, 1, ""), (5, 2, "漢")]
        );
        assert_eq!((first[4].0, first[4].2), (7, "e\u{301}"));
        assert_eq!(cursor.map(|cursor| (cursor.0, cursor.1)), Some((8, 0)));
        assert_ne!(batches[0].style.color, batches[1].style.color);
    }
}
