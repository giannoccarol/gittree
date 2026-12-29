//! The screen of a process: keeps the text also while nobody looks at it.

/// The emulator, for whoever draws its screen.
pub use alacritty_terminal as emulator;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::pty::{Pty, PtySize};

/// Lines kept above the screen.
const HISTORY: usize = 5_000;

pub struct Terminal {
    screen: Mutex<Screen>,
    process: Mutex<Option<Arc<Pty>>>,
    events: Events,
}

struct Screen {
    term: Term<Events>,
    parser: Processor,
    size: PtySize,
}

/// Requests of the process, collected while its output is parsed.
#[derive(Clone, Default)]
pub struct Events(Arc<Mutex<Vec<Event>>>);

impl EventListener for Events {
    fn send_event(&self, event: Event) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

impl Dimensions for PtySize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.columns)
    }
}

impl Terminal {
    pub fn new(size: PtySize) -> Self {
        let events = Events::default();
        let config = Config {
            scrolling_history: HISTORY,
            ..Config::default()
        };
        let term = Term::new(config, &size, events.clone());
        Self {
            screen: Mutex::new(Screen {
                term,
                parser: Processor::new(),
                size,
            }),
            process: Mutex::new(None),
            events,
        }
    }

    /// Connects the process that gets the input.
    pub fn attach(&self, process: Option<Arc<Pty>>) {
        if let Some(process) = &process {
            process.resize(self.size());
        }
        *self.process.lock().unwrap_or_else(PoisonError::into_inner) = process;
    }

    /// Shows output of the process. True when it rang the bell.
    pub fn feed(&self, bytes: &[u8]) -> bool {
        let size = {
            let screen = &mut *self.screen();
            screen.parser.advance(&mut screen.term, bytes);
            screen.size
        };
        let events =
            std::mem::take(&mut *self.events.0.lock().unwrap_or_else(PoisonError::into_inner));
        let mut bell = false;
        for event in events {
            match event {
                Event::Bell => bell = true,
                Event::PtyWrite(answer) => self.write(answer),
                Event::TextAreaSizeRequest(format) => self.write(format(WindowSize {
                    num_lines: size.rows,
                    num_cols: size.columns,
                    cell_width: 8,
                    cell_height: 16,
                })),
                // The clipboard stays private: a program may not read or set it.
                _ => {}
            }
        }
        bell
    }

    /// Sends input to the process.
    pub fn write(&self, input: impl Into<Vec<u8>>) {
        if let Some(process) = &*self.process.lock().unwrap_or_else(PoisonError::into_inner) {
            process.write(input);
        }
    }

    pub fn size(&self) -> PtySize {
        self.screen().size
    }

    pub fn resize(&self, size: PtySize) {
        let size = PtySize {
            columns: size.columns.clamp(20, 500),
            rows: size.rows.clamp(5, 300),
        };
        {
            let mut screen = self.screen();
            if screen.size == size {
                return;
            }
            screen.size = size;
            screen.term.resize(size);
        }
        if let Some(process) = &*self.process.lock().unwrap_or_else(PoisonError::into_inner) {
            process.resize(size);
        }
    }

    /// Reads or changes the emulated screen: drawing, scrolling, selection.
    pub fn with<T>(&self, action: impl FnOnce(&mut Term<Events>) -> T) -> T {
        action(&mut self.screen().term)
    }

    /// Everything the process wrote, as plain text.
    pub fn text(&self) -> String {
        use alacritty_terminal::index::{Column, Point};
        self.with(|term| {
            let start = Point::new(term.topmost_line(), Column(0));
            let end = Point::new(term.bottommost_line(), term.last_column());
            term.bounds_to_string(start, end).trim_end().to_owned()
        })
    }

    fn screen(&self) -> MutexGuard<'_, Screen> {
        self.screen.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_the_bell_are_interpreted() {
        let terminal = Terminal::new(PtySize {
            columns: 20,
            rows: 5,
        });
        assert!(!terminal.feed(b"one\r\n\x1b[31mred\x1b[0m"));
        assert!(terminal.feed(b"\x07"));
        assert_eq!(terminal.text(), "one\nred");
        for index in 0..10 {
            terminal.feed(format!("\r\nline {index}").as_bytes());
        }
        assert!(
            terminal.text().starts_with("one\nred\nline 0"),
            "history is kept"
        );
    }

    #[test]
    fn long_lines_follow_the_width() {
        let terminal = Terminal::new(PtySize {
            columns: 20,
            rows: 5,
        });
        terminal.feed("x".repeat(30).as_bytes());
        terminal.resize(PtySize {
            columns: 40,
            rows: 5,
        });
        assert_eq!(terminal.text(), "x".repeat(30));
        terminal.resize(PtySize {
            columns: 1,
            rows: 1,
        });
        assert_eq!(
            terminal.size(),
            PtySize {
                columns: 20,
                rows: 5
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn questions_of_the_process_are_answered() {
        let terminal = Arc::new(Terminal::new(PtySize {
            columns: 20,
            rows: 5,
        }));
        let screen = terminal.clone();
        let command = crate::pty::PtyCommand {
            program: "/bin/sh".into(),
            // Asks for the cursor position and waits for the 6 bytes of the answer.
            arguments: vec![
                "-c".into(),
                "stty raw -echo; printf 'ab\\033[6n'; head -c 6 | od -An -c".into(),
            ],
            directory: std::env::temp_dir(),
            environment: Vec::new(),
            size: terminal.size(),
        };
        let gate = Arc::new(Mutex::new(()));
        let guard = gate.lock().unwrap();
        let ready = gate.clone();
        let process = Pty::spawn(command, move |bytes| {
            drop(ready.lock().unwrap());
            screen.feed(bytes);
        });
        let process = Arc::new(process.unwrap());
        terminal.attach(Some(process.clone()));
        drop(guard);
        assert_eq!(
            process.wait_timeout(std::time::Duration::from_secs(5)),
            Some(0)
        );
        assert!(
            terminal.text().replace(' ', "").contains("033[1;3R"),
            "{}",
            terminal.text()
        );
    }
}
