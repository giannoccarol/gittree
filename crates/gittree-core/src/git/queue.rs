//! Serializes the operations of one repository (ADR-0001).

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, ThreadId};

#[derive(Debug, Default)]
struct Turns {
    next: u64,
    serving: u64,
    owner: Option<ThreadId>,
}

/// First come, first served. Linked worktrees of one repository share a queue;
/// a nested call from the thread that holds the turn runs at once.
#[derive(Debug, Default)]
pub struct RepositoryQueue {
    turns: Mutex<Turns>,
    changed: Condvar,
}

impl RepositoryQueue {
    pub fn run_exclusive<T>(&self, operation: impl FnOnce() -> T) -> T {
        let current = thread::current().id();
        let mut turns = self.lock();
        if turns.owner == Some(current) {
            drop(turns);
            return operation();
        }
        let ticket = turns.next;
        turns.next += 1;
        while turns.serving != ticket {
            turns = self
                .changed
                .wait(turns)
                .unwrap_or_else(PoisonError::into_inner);
        }
        turns.owner = Some(current);
        drop(turns);
        let _turn = Turn(self);
        operation()
    }

    fn lock(&self) -> MutexGuard<'_, Turns> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Passes the turn on even when the operation panics.
struct Turn<'a>(&'a RepositoryQueue);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut turns = self.0.lock();
        turns.owner = None;
        turns.serving += 1;
        drop(turns);
        self.0.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn operations_never_overlap() {
        let queue = Arc::new(RepositoryQueue::default());
        let running = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (queue, running) = (queue.clone(), running.clone());
                thread::spawn(move || {
                    for _ in 0..50 {
                        queue.run_exclusive(|| {
                            assert_eq!(running.fetch_add(1, Ordering::SeqCst), 0);
                            thread::yield_now();
                            running.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
    }

    #[test]
    fn nested_calls_run_inline() {
        let queue = RepositoryQueue::default();
        assert_eq!(queue.run_exclusive(|| queue.run_exclusive(|| 7)), 7);
    }

    #[test]
    fn a_panic_releases_the_turn() {
        let queue = RepositoryQueue::default();
        let failed = catch_unwind(AssertUnwindSafe(|| {
            queue.run_exclusive(|| panic!("expected"))
        }));
        assert!(failed.is_err());
        assert_eq!(queue.run_exclusive(|| 1), 1);
    }
}
