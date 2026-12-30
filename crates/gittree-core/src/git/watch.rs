//! Tells when the working tree may have changed (ADR-0012).
//!
//! Git keeps saying what changed; the notices of the system only say when it is
//! worth asking.

use notify::event::{EventKind, EventKindMask, ModifyKind};
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::exec::GitRunner;
use super::queue::RepositoryQueue;
use super::repository::Repository;
use crate::error::{Error, Result};

/// Silence that ends a burst, and how long a burst can keep the notice waiting.
const QUIET: Duration = Duration::from_millis(80);
const PATIENCE: Duration = Duration::from_millis(400);
/// Least time between two notices while something keeps writing.
const PAUSE: Duration = Duration::from_millis(900);
/// Linux needs one watch for each folder, and all programs share them.
const MAX_FOLDERS: usize = 12_000;
/// What Git rewrites in its own folder when the state of the files changes.
const GIT_FILES: [&str; 6] = [
    "index",
    "HEAD",
    "ORIG_HEAD",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
];
/// Linux watches folders one by one; the others a whole tree at once.
const ONE_BY_ONE: bool = cfg!(target_os = "linux");

/// Watches until it is dropped.
#[derive(Debug)]
pub struct WorkingTreeWatch {
    watcher: Arc<Mutex<Option<RecommendedWatcher>>>,
}

impl Drop for WorkingTreeWatch {
    fn drop(&mut self) {
        // The thread ends when nobody can send events any more.
        lock(&self.watcher).take();
    }
}

impl Repository {
    /// Calls `changed` from another thread when files that Git does not ignore,
    /// the index or HEAD may have changed. It fails if there are too many
    /// folders, or the system refuses: then the caller has to look by itself.
    pub fn watch(&self, changed: impl Fn() + Send + 'static) -> Result<WorkingTreeWatch> {
        let tree = Tree {
            root: resolved(self.path()),
            git_folder: self
                .exclusive(|| self.git_paths(&["index"]))?
                .first()
                .and_then(|index| index.parent())
                .map(resolved)
                .ok_or_else(|| Error::rejected("The repository has no Git folder"))?,
            queue: self.queue(),
        };
        if elsewhere(&tree.root) {
            return Err(Error::rejected("The files are on another computer"));
        }
        let scope = tree.read()?;
        let (sender, events) = mpsc::channel();
        let config = Config::default()
            .with_follow_symlinks(false)
            .with_event_kinds(EventKindMask::CORE);
        let watcher = RecommendedWatcher::new(
            move |event: notify::Result<Event>| drop(sender.send(event)),
            config,
        )
        .map_err(refused)?;
        let watcher = Arc::new(Mutex::new(Some(watcher)));
        let watch = WorkingTreeWatch {
            watcher: watcher.clone(),
        };
        tree.follow(&scope, &watcher)?;
        if !ONE_BY_ONE {
            tree.follow_all(&watcher)?;
        }
        let listener = Listener {
            tree,
            scope,
            watcher,
        };
        thread::Builder::new()
            .name("gittree-watch".to_owned())
            .spawn(move || listener.run(&events, changed))
            .map_err(|error| Error::Io(error.to_string()))?;
        Ok(watch)
    }
}

/// Where the files are.
struct Tree {
    root: PathBuf,
    git_folder: PathBuf,
    queue: Arc<RepositoryQueue>,
}

/// What is worth a notice.
#[derive(Default)]
struct Scope {
    /// Only where folders are watched one by one.
    folders: Vec<PathBuf>,
    /// Files and folders that Git ignores.
    ignored: HashSet<PathBuf>,
}

impl Tree {
    fn read(&self) -> Result<Scope> {
        let mut scope = Scope::default();
        self.explore(&self.root, &mut scope)?;
        Ok(scope)
    }

    /// Adds the folders of a repository, and of those inside it.
    fn explore(&self, root: &Path, scope: &mut Scope) -> Result<()> {
        let args = [
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ];
        let raw = self
            .queue
            .run_exclusive(|| GitRunner::new(root).run(&args))?;
        let ignored = super::nul_separated(&raw).map(|name| root.join(name.trim_end_matches('/')));
        scope.ignored.extend(ignored);
        let mut waiting = vec![root.to_path_buf()];
        while let Some(folder) = waiting.pop() {
            // It may be gone in the meantime.
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !entry.file_type().is_ok_and(|kind| kind.is_dir())
                    || entry.file_name() == ".git"
                    || scope.ignored.contains(&path)
                {
                    continue;
                }
                if path.join(".git").exists() {
                    self.explore(&path, scope)?;
                } else {
                    waiting.push(path);
                }
            }
            if ONE_BY_ONE {
                scope.folders.push(folder);
                if scope.folders.len() > MAX_FOLDERS {
                    return Err(Error::rejected("Too many folders to watch"));
                }
            }
        }
        Ok(())
    }

    /// Watches the folders one by one. Also the known ones: they may be others
    /// with the same name, and for the same ones nothing changes.
    fn follow(&self, scope: &Scope, watcher: &Mutex<Option<RecommendedWatcher>>) -> Result<()> {
        let mut watcher = lock(watcher);
        let Some(watcher) = watcher.as_mut().filter(|_| ONE_BY_ONE) else {
            return Ok(());
        };
        for folder in scope.folders.iter().chain([&self.git_folder]) {
            match watcher.watch(folder, RecursiveMode::NonRecursive) {
                // Deleted after it was found.
                Err(error) if folder.exists() => return Err(refused(error)),
                _ => {}
            }
        }
        Ok(())
    }

    fn follow_all(&self, watcher: &Mutex<Option<RecommendedWatcher>>) -> Result<()> {
        let mut watcher = lock(watcher);
        let Some(watcher) = watcher.as_mut() else {
            return Ok(());
        };
        watcher
            .watch(&self.root, RecursiveMode::Recursive)
            .map_err(refused)?;
        if !self.git_folder.starts_with(&self.root) {
            watcher
                .watch(&self.git_folder, RecursiveMode::NonRecursive)
                .map_err(refused)?;
        }
        Ok(())
    }

    /// Whether Git may now have something else to say.
    fn matters(&self, scope: &Scope, path: &Path) -> bool {
        if let Ok(inside) = path.strip_prefix(&self.git_folder) {
            return GIT_FILES.iter().any(|name| inside == Path::new(name));
        }
        let Ok(inside) = path.strip_prefix(&self.root) else {
            return false;
        };
        // The Git folder of a repository inside this one.
        if inside.iter().any(|part| part == ".git") {
            return inside.ends_with(".git/index") || inside.ends_with(".git/HEAD");
        }
        !path
            .ancestors()
            .take_while(|it| *it != self.root)
            .any(|it| scope.ignored.contains(it))
    }
}

struct Listener {
    tree: Tree,
    scope: Scope,
    watcher: Arc<Mutex<Option<RecommendedWatcher>>>,
}

/// What an event asks for, the most important one last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum News {
    Nothing,
    Content,
    /// Files or folders came or went, or the rules about what to ignore changed.
    Names,
}

impl Listener {
    fn run(mut self, events: &Receiver<notify::Result<Event>>, changed: impl Fn()) {
        while let Ok(event) = events.recv() {
            let mut news = self.weigh(&event);
            if news == News::Nothing {
                continue;
            }
            // A save is several events, and a checkout thousands.
            let began = Instant::now();
            loop {
                match events.recv_timeout(QUIET) {
                    Ok(event) => news = news.max(self.weigh(&event)),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                if began.elapsed() >= PATIENCE {
                    break;
                }
            }
            // First the new folders, so that nothing written there is missed
            // after Git was asked.
            if news == News::Names {
                self.look_again();
            }
            changed();
            thread::sleep(PAUSE.saturating_sub(began.elapsed()));
        }
    }

    fn weigh(&self, event: &notify::Result<Event>) -> News {
        let Ok(event) = event else {
            return News::Names;
        };
        // The system lost some events.
        if event.need_rescan() {
            return News::Names;
        }
        if matches!(event.kind, EventKind::Access(_)) {
            return News::Nothing;
        }
        let mut paths = event.paths.iter();
        if !paths.any(|path| self.tree.matters(&self.scope, path)) {
            return News::Nothing;
        }
        let names = !matches!(
            event.kind,
            EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Metadata(_))
        );
        let rules = |path: &PathBuf| path.file_name().is_some_and(|name| name == ".gitignore");
        let in_git = |path: &PathBuf| path.starts_with(&self.tree.git_folder);
        if event.paths.iter().any(rules) || names && !event.paths.iter().all(in_git) {
            News::Names
        } else {
            News::Content
        }
    }

    fn look_again(&mut self) {
        // On a failure what is watched stays, and the caller looks from time
        // to time anyway.
        if let Ok(scope) = self.tree.read() {
            let _ = self.tree.follow(&scope, &self.watcher);
            self.scope = scope;
        }
    }
}

/// The system names files by their real path.
fn resolved(path: &Path) -> PathBuf {
    if cfg!(windows) {
        path.to_path_buf()
    } else {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    }
}

/// On a network disk the system only tells what happens on this computer.
#[cfg(target_os = "linux")]
fn elsewhere(path: &Path) -> bool {
    use nix::sys::statfs::{FUSE_SUPER_MAGIC, NFS_SUPER_MAGIC, SMB_SUPER_MAGIC, statfs};
    // CIFS, SMB2, 9P (the Windows disks in WSL) and Ceph.
    const OTHERS: [u32; 4] = [0xff53_4d42, 0xfe53_4d42, 0x0102_1997, 0x00c3_6400];
    statfs(path).is_ok_and(|disk| {
        let kind = disk.filesystem_type();
        [FUSE_SUPER_MAGIC, NFS_SUPER_MAGIC, SMB_SUPER_MAGIC].contains(&kind)
            || OTHERS
                .iter()
                .any(|it| i128::from(*it) == i128::from(kind.0))
    })
}

#[cfg(not(target_os = "linux"))]
fn elsewhere(_: &Path) -> bool {
    false
}

fn refused(error: notify::Error) -> Error {
    Error::Io(format!("Could not watch the files: {error}"))
}

fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(root: &Path, args: &[&str]) {
        let status = Command::new("git").current_dir(root).args(args).status();
        assert!(status.unwrap().success(), "git {args:?}");
    }

    /// A repository with an ignored folder, and what its watch says.
    fn watched() -> (tempfile::TempDir, PathBuf, WorkingTreeWatch, Receiver<()>) {
        let folder = tempfile::tempdir().unwrap();
        let root = resolved(folder.path());
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "GitTree Tests"]);
        git(&root, &["config", "user.email", "gittree@example.test"]);
        for path in ["src/deep", "build/cache", "empty"] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        std::fs::write(root.join(".gitignore"), "build/\n*.log\n").unwrap();
        std::fs::write(root.join("src/deep/a.txt"), "a\n").unwrap();
        std::fs::write(root.join("build/cache/x"), "x\n").unwrap();
        std::fs::write(root.join("old.log"), "x\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "base"]);
        // FSEvents also tells what happened a moment before.
        thread::sleep(Duration::from_millis(if cfg!(target_os = "macos") {
            1500
        } else {
            50
        }));
        let (sender, notices) = mpsc::channel();
        let watch = Repository::new(&root)
            .watch(move || {
                let _ = sender.send(());
            })
            .unwrap();
        (folder, root, watch, notices)
    }

    fn told(notices: &Receiver<()>) -> bool {
        notices.recv_timeout(Duration::from_secs(10)).is_ok()
    }

    /// Waits until the last events have arrived.
    fn settle(notices: &Receiver<()>) {
        while notices.recv_timeout(Duration::from_millis(1500)).is_ok() {}
    }

    #[test]
    fn a_changed_file_is_noticed_also_deep_in_the_tree() {
        let (_folder, root, _watch, notices) = watched();
        std::fs::write(root.join("src/deep/a.txt"), "b\n").unwrap();
        assert!(told(&notices));
    }

    #[test]
    fn what_git_ignores_is_not_noticed() {
        let (_folder, root, _watch, notices) = watched();
        settle(&notices);
        std::fs::write(root.join("build/cache/x"), "y\n").unwrap();
        std::fs::create_dir_all(root.join("build/more")).unwrap();
        std::fs::write(root.join("old.log"), "y\n").unwrap();
        assert_eq!(
            notices.recv_timeout(Duration::from_millis(1500)),
            Err(RecvTimeoutError::Timeout)
        );
    }

    #[test]
    fn folders_born_later_are_watched_too() {
        let (_folder, root, _watch, notices) = watched();
        std::fs::create_dir_all(root.join("new/inside")).unwrap();
        assert!(told(&notices));
        settle(&notices);
        std::fs::write(root.join("new/inside/file"), "1\n").unwrap();
        assert!(told(&notices));
        settle(&notices);
        std::fs::write(root.join("empty/file"), "1\n").unwrap();
        assert!(told(&notices));
    }

    #[test]
    fn staging_and_committing_elsewhere_are_noticed() {
        let (_folder, root, _watch, notices) = watched();
        std::fs::write(root.join("src/deep/a.txt"), "b\n").unwrap();
        assert!(told(&notices));
        settle(&notices);
        git(&root, &["add", "-A"]);
        assert!(told(&notices));
        settle(&notices);
        git(&root, &["commit", "-qm", "second"]);
        assert!(told(&notices));
    }

    /// Git may write down what it found, and that is a notice too, but it must
    /// not go on forever.
    #[test]
    fn asking_git_ends_by_not_being_a_change() {
        let (_folder, root, _watch, notices) = watched();
        let repository = Repository::new(&root);
        let quiet = (0..5).any(|_| {
            repository.working_tree().unwrap();
            repository.graph_page(0, 100, None).unwrap();
            notices.recv_timeout(Duration::from_millis(1200)).is_err()
        });
        assert!(quiet);
    }

    #[test]
    fn a_dropped_watch_ends() {
        let (_folder, root, watch, notices) = watched();
        drop(watch);
        std::fs::write(root.join("src/deep/a.txt"), "b\n").unwrap();
        while notices.recv_timeout(Duration::from_secs(5)).is_ok() {}
        assert_eq!(notices.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
