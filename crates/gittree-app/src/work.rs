//! Work outside the interface thread.

use gpui::{Context, Task, Window};

/// Git, network and disk access block, so they never run on the interface
/// thread.
pub trait Work<V> {
    /// Runs `job` on another thread, then `then` on the view, if it still
    /// exists.
    fn work<T: Send + 'static>(
        &mut self,
        window: &Window,
        job: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    ) {
        self.cancelable_work(window, job, then).detach();
    }

    /// Like `work`; dropping the task forgets the result.
    fn cancelable_work<T: Send + 'static>(
        &mut self,
        window: &Window,
        job: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    ) -> Task<()>;
}

impl<V: 'static> Work<V> for Context<'_, V> {
    fn cancelable_work<T: Send + 'static>(
        &mut self,
        window: &Window,
        job: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
    ) -> Task<()> {
        self.spawn_in(window, async move |this, cx| {
            let result = blocking::unblock(job).await;
            // An error means that the view or the window is gone.
            let _ = this.update_in(cx, |this, window, cx| then(this, result, window, cx));
        })
    }
}
