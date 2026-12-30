//! A repository, a window and the way to photograph it.

use crate::github::GitHub;
use gittree_app::ahead::Ahead;
use gittree_app::app;
use gittree_app::assets::Assets;
use gittree_app::preferences::Preferences;
use gittree_app::services::{Folders, ServiceEvent, Services};
use gittree_app::{i18n, theme, views::shell::Shell};
use gittree_services::vault::KeyStore;
use gpui::{
    AnyWindowHandle, App, AppContext, HeadlessAppContext, InputEvent, KeyUpEvent, Keystroke,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollDelta, ScrollEvent,
    Window, point, px, size,
};
use gpui_component::{Root, WindowExt};
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

pub struct Stage {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    events: Receiver<ServiceEvent>,
    folder: TempDir,
    pub github: GitHub,
    /// Time passes only where a film says so.
    filming: bool,
}

#[derive(Default)]
struct Keys(Mutex<Option<Vec<u8>>>);

impl KeyStore for Keys {
    fn load(&self) -> gittree_core::Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn store(&self, key: &[u8]) -> gittree_core::Result<()> {
        *self.0.lock().unwrap() = Some(key.to_vec());
        Ok(())
    }
}

pub fn git(directory: &Path, arguments: &[&str]) {
    let output = Command::new("git")
        .current_dir(directory)
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args([
            "-c",
            "user.name=GitTree Tests",
            "-c",
            "user.email=tests@example.com",
        ])
        .args(arguments)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_DATE", "2026-08-11T15:58:00Z")
        .env("GIT_COMMITTER_DATE", "2026-08-11T15:58:00Z")
        .output()
        .unwrap();
    assert!(output.status.success(), "{arguments:?}: {output:?}");
}

/// A merge, two branches that change the same lines, a stash, and changes in
/// and out of the index.
fn repository(parent: &Path) -> PathBuf {
    let path = parent.join("repo");
    std::fs::create_dir_all(path.join("src")).unwrap();
    std::fs::create_dir_all(path.join("docs")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(path.join(name), text).unwrap();
    let commit = |message: &str| {
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", message]);
    };
    let theme = |primary: &str, accent: &str| {
        let text = format!(
            "export const colors = {{\n  primary: \"{primary}\",\n  accent: \"{accent}\",\n}};\n\n\
             export function pick(name) {{\n  return colors[name];\n}}\n"
        );
        std::fs::write(path.join("src/theme.js"), text).unwrap();
    };
    git(&path, &["init", "-q", "-b", "main"]);
    git(&path, &["config", "user.name", "GitTree Tests"]);
    git(&path, &["config", "user.email", "tests@example.com"]);
    git(&path, &["config", "commit.gpgsign", "false"]);
    write("README.md", "# GitTree\n\nA focused Git client.\n");
    theme("blue", "red");
    commit("Initial fixture commit");
    git(&path, &["tag", "v0.1.0"]);
    git(&path, &["branch", "feature/known-branch"]);
    git(&path, &["switch", "-q", "-c", "feature/fluid-workspace"]);
    write("src/workspace.js", "module.exports = { fluid: true };\n");
    commit("Make repository switching feel instant");
    git(&path, &["switch", "-q", "main"]);
    write(
        "docs/PERFORMANCE.md",
        "# Performance\n\nMeasure before optimizing.\n",
    );
    commit("Document performance budgets");
    let message = "Merge fluid workspace improvements";
    git(
        &path,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            message,
            "feature/fluid-workspace",
        ],
    );
    git(&path, &["switch", "-q", "-c", "feature/palette"]);
    theme("teal", "orange");
    commit("Use the new palette");
    git(&path, &["switch", "-q", "main"]);
    theme("navy", "crimson");
    write(
        "src/history.js",
        "module.exports = { virtualized: true };\n",
    );
    commit("Keep large histories responsive");
    write("notes.txt", "note\n");
    git(&path, &["add", "notes.txt"]);
    git(&path, &["stash", "-q", "-m", "Notes for later"]);
    write(
        "README.md",
        "# GitTree\n\nA focused and responsive Git client.\n\nFor large histories.\n",
    );
    write("dirty.txt", "known working tree change\n");
    write("src/staged.js", "staged\n");
    git(&path, &["add", "src/staged.js"]);
    path
}

/// Stands for the program of an agent: writes and waits.
#[cfg(unix)]
fn agent(folder: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = folder.join("agent.sh");
    let script = "#!/bin/sh\nprintf '\\033[1;32m✔\\033[0m Reading \\033[36msrc/theme.js\\033[0m\\r\\n'\n\
                  printf '\\033[33m●\\033[0m Changing the colors \\033[7m 42%% \\033[0m\\r\\n> '\nexec cat\n";
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

impl Stage {
    pub fn new() -> Self {
        Self::of_size(1440., 900.)
    }

    pub fn of_size(width: f32, height: f32) -> Self {
        let folder = TempDir::new().unwrap();
        let path = repository(folder.path());
        let data = folder.path().join("data");
        let folders = Folders {
            cache: folder.path().join("cache"),
            data,
        };
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::bench_text_system(),
            Arc::new(Assets),
            gpui_platform::current_headless_renderer,
        );
        cx.allow_parking();
        let (sender, events) = channel();
        let github = GitHub::default();
        let provider = github.clone();
        let program = agent(folder.path());
        cx.update(|cx| {
            let program = move |_| Some(program.clone());
            let notify = move |event| drop(sender.send(event));
            let http = Arc::new(github.clone());
            let services = Services::new(folders.clone(), Keys::default(), http, program, notify);
            services.workspace.add(&[path]).unwrap();
            services.agents.set_enabled(true).unwrap();
            cx.set_global(services);
            let mut preferences = Preferences::load(folders.data.join("preferences.json"));
            preferences.language = Some(gittree_app::preferences::LanguageCode::English);
            cx.set_global(preferences);
            app::prepare(cx);
            // Without a display nothing asks for the frames of an animation.
            cx.set_reduce_motion(true);
        });
        let window = cx.open_window(size(px(width), px(height)), |window, cx| {
            let shell = Shell::create(window, cx);
            cx.new(|cx| Root::new(shell, window, cx))
        });
        let window = window.unwrap().into();
        let mut stage = Self {
            cx,
            window,
            events,
            folder,
            github: provider,
            filming: false,
        };
        stage.settle();
        stage
    }

    /// As the workspace writes it: on macOS the temporary folder is a link.
    pub fn path(&self) -> PathBuf {
        self.folder.path().join("repo").canonicalize().unwrap()
    }

    /// Waits for the work on other threads: nothing new for a while.
    pub fn settle(&mut self) {
        if self.filming {
            return self.cx.run_until_parked();
        }
        self.wait_for_work();
        self.cx.advance_clock(Duration::from_millis(600));
        self.cx.run_until_parked();
    }

    /// The clock of the timers and of the movements stands still.
    fn wait_for_work(&mut self) {
        let end = Instant::now() + Duration::from_millis(700);
        while Instant::now() < end {
            self.cx.run_until_parked();
            while let Ok(event) = self.events.try_recv() {
                let window = self.window;
                let deliver =
                    |_, window: &mut Window, cx: &mut App| app::service_event(event, window, cx);
                self.cx.update_window(window, deliver).unwrap();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Lets what other threads have finished reach the views.
    pub fn work_now(&mut self) {
        self.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }

    /// As at the start of the program, when there is no window yet.
    pub fn read_ahead(&mut self) {
        let ahead = self.cx.update(|cx| Ahead::start(Services::get(cx)));
        let ahead = ahead.unwrap();
        while !ahead.is_ready() {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.cx.update(|cx| cx.set_global(ahead));
    }

    /// Another window, without waiting for anything.
    pub fn open_again(&mut self) {
        let window = self
            .cx
            .open_window(size(px(1440.), px(900.)), |window, cx| {
                let shell = Shell::create(window, cx);
                cx.new(|cx| Root::new(shell, window, cx))
            });
        self.window = window.unwrap().into();
    }

    /// Starts something with the movements on, and waits for its work.
    pub fn start_moving(&mut self, action: impl FnOnce(&mut Window, &mut App)) {
        self.cx.update(|cx| cx.set_reduce_motion(false));
        self.window_now(action);
        self.wait_for_work();
    }

    /// The screen after so much more time. Only the parts that asked for
    /// another frame are drawn again, as on a real display.
    pub fn frame_after(&mut self, name: &str, time: Duration) -> RgbaImage {
        self.cx.advance_clock(time);
        self.window_now(|window, cx| {
            window.simulate_next_frame(cx);
        });
        self.cx.run_until_parked();
        self.capture(name)
    }

    /// Like [`Self::window`], without waiting for what follows.
    pub fn window_now(&mut self, action: impl FnOnce(&mut Window, &mut App)) {
        let action = |_, window: &mut Window, cx: &mut App| action(window, cx);
        self.cx.update_window(self.window, action).unwrap();
    }

    pub fn window<R>(&mut self, action: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| action(window, cx));
        self.settle();
        result.unwrap()
    }

    pub fn preferences(&mut self, change: impl FnOnce(&mut Preferences)) {
        self.window(|_, cx| {
            Preferences::update(cx, change);
            theme::apply(cx);
            let language = Preferences::get(cx).language();
            i18n::set_language(language, cx);
            cx.refresh_windows();
        });
    }

    /// Presses keys as the user would.
    pub fn key(&mut self, keys: &'static str) {
        let key = Keystroke::parse(keys).unwrap();
        self.window(|window, cx| {
            window.dispatch_keystroke(key.clone(), cx);
            window.dispatch_event(KeyUpEvent { keystroke: key }.to_platform_input(), cx);
        });
    }

    /// Writes in the field that has the focus.
    pub fn write(&mut self, text: &'static str) {
        self.window(|window, cx| {
            for character in text.chars() {
                let key = if character == ' ' {
                    "space".to_owned()
                } else {
                    character.to_string()
                };
                let key_char = Some(character.to_string());
                let key = Keystroke {
                    modifiers: Modifiers::default(),
                    key,
                    key_char,
                };
                window.dispatch_keystroke(key, cx);
            }
        });
    }

    /// Turns the wheel down over a point.
    pub fn wheel(&mut self, x: f32, y: f32, notches: f32) {
        self.window(|window, cx| {
            let event = ScrollEvent {
                position: point(px(x), px(y)),
                delta: ScrollDelta::Lines(point(0., -3. * notches)),
                ..ScrollEvent::default()
            };
            window.dispatch_event(event.to_platform_input(), cx);
        });
    }

    /// Clicks where a picture 1440 points wide shows something.
    pub fn click(&mut self, x: f32, y: f32) {
        self.press(MouseButton::Left, Modifiers::default(), 1, x, y);
    }

    pub fn right_click(&mut self, x: f32, y: f32) {
        self.press(MouseButton::Right, Modifiers::default(), 1, x, y);
    }

    pub fn double_click(&mut self, x: f32, y: f32) {
        self.press(MouseButton::Left, Modifiers::default(), 1, x, y);
        self.press(MouseButton::Left, Modifiers::default(), 2, x, y);
    }

    /// Adds something to what is selected.
    pub fn also_click(&mut self, x: f32, y: f32) {
        let modifiers = self.window(|_, cx| Modifiers::secondary_key(cx));
        self.press(MouseButton::Left, modifiers, 1, x, y);
    }

    /// Carries what is at a point to another one, without letting it go.
    pub fn carry(&mut self, from: (f32, f32), to: (f32, f32)) {
        let at = |(x, y): (f32, f32)| point(px(x), px(y));
        let button = MouseButton::Left;
        let moved = |position, pressed_button| {
            MouseMoveEvent {
                position,
                pressed_button,
                ..MouseMoveEvent::default()
            }
            .to_platform_input()
        };
        let down = MouseDownEvent {
            button,
            position: at(from),
            click_count: 1,
            ..MouseDownEvent::default()
        };
        let events = [
            moved(at(from), None),
            down.to_platform_input(),
            moved(at((from.0 + 8., from.1)), Some(button)),
            moved(at(to), Some(button)),
        ];
        // Each of them sees what the one before has changed on the screen.
        for event in events {
            self.window(|window, cx| window.dispatch_event(event, cx));
        }
    }

    /// Lets it go where it is.
    pub fn release(&mut self) {
        self.window(|window, cx| {
            let up = MouseUpEvent {
                button: MouseButton::Left,
                position: window.mouse_position(),
                click_count: 1,
                ..MouseUpEvent::default()
            };
            window.dispatch_event(up.to_platform_input(), cx);
        });
    }

    fn press(
        &mut self,
        button: MouseButton,
        modifiers: Modifiers,
        click_count: usize,
        x: f32,
        y: f32,
    ) {
        let position = point(px(x), px(y));
        self.window(|window, cx| {
            let moved = MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers,
            };
            window.dispatch_event(moved.to_platform_input(), cx);
            let first_mouse = false;
            let down = MouseDownEvent {
                button,
                position,
                modifiers,
                click_count,
                first_mouse,
            };
            window.dispatch_event(down.to_platform_input(), cx);
            let up = MouseUpEvent {
                button,
                position,
                modifiers,
                click_count,
            };
            window.dispatch_event(up.to_platform_input(), cx);
        });
    }

    pub fn rev_parse(&self, name: &str) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(self.path())
            .args(["rev-parse", name])
            .output()
            .unwrap();
        assert!(output.status.success(), "{name}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// Drags with the left button from a point to another.
    pub fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        let at = |(x, y): (f32, f32)| point(px(x), px(y));
        let (button, modifiers) = (MouseButton::Left, Modifiers::default());
        let half = ((from.0 + to.0) / 2., (from.1 + to.1) / 2.);
        self.window(|window, cx| {
            let moved = |place, pressed_button| {
                let position = at(place);
                MouseMoveEvent {
                    position,
                    pressed_button,
                    modifiers,
                }
                .to_platform_input()
            };
            window.dispatch_event(moved(from, None), cx);
            let down = MouseDownEvent {
                button,
                position: at(from),
                modifiers,
                click_count: 1,
                first_mouse: false,
            };
            window.dispatch_event(down.to_platform_input(), cx);
            // The first movement starts the drag, the next ones move it.
            for place in [half, to, to] {
                window.dispatch_event(moved(place, Some(button)), cx);
                window.draw(cx).clear(cx);
            }
            let up = MouseUpEvent {
                button,
                position: at(to),
                modifiers,
                click_count: 1,
            };
            window.dispatch_event(up.to_platform_input(), cx);
        });
    }

    /// Lets the timers run for a while.
    pub fn wait(&mut self, seconds: u64) {
        for _ in 0..seconds {
            self.cx.advance_clock(Duration::from_secs(1));
            self.cx.run_until_parked();
        }
        self.settle();
    }

    pub fn close_dialogs(&mut self) {
        self.window(|window, cx| window.close_all_dialogs(cx));
    }

    /// Draws what moves after an action, at these milliseconds from it. The last
    /// picture is of when it is over.
    pub fn film(&mut self, name: &str, times: &[u64], action: impl FnOnce(&mut Self)) -> RgbaImage {
        self.settle();
        self.cx.update(|cx| cx.set_reduce_motion(false));
        self.filming = true;
        action(self);
        let mut passed = 0;
        for time in times {
            // As the frames of a display would do.
            while passed < *time {
                let step = (time - passed).min(8);
                self.cx.advance_clock(Duration::from_millis(step));
                passed += step;
                self.frame();
            }
            self.frame();
            let image = self.cx.capture_screenshot(self.window).unwrap();
            save(&image, &format!("film-{name}-{time:03}"));
        }
        self.cx.advance_clock(Duration::from_secs(1));
        self.frame();
        let image = self.cx.capture_screenshot(self.window).unwrap();
        self.filming = false;
        self.cx.update(|cx| cx.set_reduce_motion(true));
        image
    }

    fn frame(&mut self) {
        self.cx.run_until_parked();
        self.window_now(|window, cx| {
            window.simulate_next_frame(cx);
            window.refresh();
            window.draw(cx).clear(cx);
        });
        self.cx.run_until_parked();
    }

    pub fn shot(&mut self, name: &str) -> RgbaImage {
        self.settle();
        self.capture(name)
    }

    fn capture(&mut self, name: &str) -> RgbaImage {
        let image = self.cx.capture_screenshot(self.window).unwrap();
        // Something was drawn: more than a few colors.
        let colors: std::collections::HashSet<_> = image.pixels().map(|pixel| pixel.0).collect();
        assert!(
            colors.len() > 40,
            "{name} is empty: {} colors",
            colors.len()
        );
        save(&image, name);
        image
    }
}

fn save(image: &RgbaImage, name: &str) {
    if let Some(folder) = std::env::var_os("GITTREE_SCREENSHOTS") {
        std::fs::create_dir_all(&folder).unwrap();
        let file = Path::new(&folder).join(format!("{name}.png"));
        image.save(file).unwrap();
    }
}
