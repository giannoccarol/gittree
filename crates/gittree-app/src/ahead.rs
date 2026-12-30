//! What is read of the repository before there is a window.
//!
//! The fonts of the system and the graphics take most of the start. Git answers
//! in the meantime, so that the first image already has the commits.

use async_channel::{Receiver, TryRecvError};
use gittree_core::Result;
use gittree_core::git::{GraphPage, Repository};
use gpui::{App, Global};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::services::Services;
use crate::session::Snapshot;
use crate::views::history::PAGE;

/// Something older has to be read again.
const FRESH: Duration = Duration::from_secs(3);

pub struct Ahead {
    path: PathBuf,
    began: Instant,
    page: Option<Receiver<GraphPage>>,
    snapshot: Option<Receiver<Snapshot>>,
}

impl Global for Ahead {}

/// The first answer about a repository.
pub enum First<T> {
    Ready(T),
    /// Another thread is at work on it.
    Coming(Receiver<T>),
    Unknown,
}

impl<T> First<T> {
    fn of(receiver: Option<Receiver<T>>) -> Self {
        let Some(receiver) = receiver else {
            return Self::Unknown;
        };
        match receiver.try_recv() {
            Ok(value) => Self::Ready(value),
            Err(TryRecvError::Empty) => Self::Coming(receiver),
            Err(TryRecvError::Closed) => Self::Unknown,
        }
    }

    /// Waits for the answer, or reads it. It blocks.
    pub fn or_read(self, read: impl FnOnce() -> Result<T>) -> Result<T> {
        match self {
            Self::Ready(value) => Ok(value),
            Self::Coming(receiver) => receiver.recv_blocking().or_else(|_| read()),
            Self::Unknown => read(),
        }
    }
}

impl Ahead {
    /// Starts to read the repository that will open.
    pub fn start(services: &Services) -> Option<Self> {
        let workspace = services.workspace.clone();
        let entry = workspace.active();
        let entry = entry.or_else(|| workspace.entries().into_iter().next())?;
        let (page_sender, page) = async_channel::bounded(1);
        let (snapshot_sender, snapshot) = async_channel::bounded(1);
        let path = entry.path.clone();
        let read = move || {
            // After an error the views read by themselves, and show it.
            let repository = workspace.repository(&path).ok()?;
            page_sender
                .try_send(repository.graph_page(0, PAGE, None).ok()?)
                .ok()?;
            drop(page_sender);
            snapshot_sender
                .try_send(Snapshot::read(&repository).ok()?)
                .ok()
        };
        std::thread::Builder::new()
            .name("gittree-ahead".to_owned())
            .spawn(read)
            .ok()?;
        Some(Self {
            path: entry.path,
            began: Instant::now(),
            page: Some(page),
            snapshot: Some(snapshot),
        })
    }

    /// Whether everything was read.
    pub fn is_ready(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|it| !it.is_empty())
    }

    /// The history of a repository, once.
    pub fn page(repository: &Repository, cx: &mut App) -> First<GraphPage> {
        First::of(Self::of(repository.path(), cx).and_then(|ahead| ahead.page.take()))
    }

    /// The rest of a repository, once.
    pub fn snapshot(repository: &Repository, cx: &mut App) -> First<Snapshot> {
        First::of(Self::of(repository.path(), cx).and_then(|ahead| ahead.snapshot.take()))
    }

    fn of<'a>(path: &Path, cx: &'a mut App) -> Option<&'a mut Self> {
        if !cx.has_global::<Self>() {
            return None;
        }
        let ahead = cx.global_mut::<Self>();
        (ahead.path == path && ahead.began.elapsed() < FRESH).then_some(ahead)
    }
}
