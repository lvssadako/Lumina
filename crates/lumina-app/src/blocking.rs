//! Work that may block, run where it cannot block the window.
//!
//! The network and the credential store can be slow (the system may ask the user
//! to unlock the store), so such work runs on a thread of its own and the window
//! only waits for its answer as a future.

use std::future::Future;
use std::thread;

use iced::futures::channel::oneshot;

/// Runs `work` on a thread named `name` and gives its answer without blocking the
/// caller's thread. `None` if the thread could not run it.
pub(crate) fn in_thread<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> {
    let (sender, receiver) = oneshot::channel();
    let spawned = thread::Builder::new().name(name.to_owned()).spawn(move || {
        let _ = sender.send(work());
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "cannot start a thread");
    }
    async move { receiver.await.ok() }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use iced::futures::executor::block_on;

    use super::*;

    #[test]
    fn the_answer_of_the_work_comes_back() {
        assert_eq!(block_on(in_thread("test", || 6 * 7)), Some(42));
    }

    #[test]
    fn the_work_runs_on_another_thread_and_does_not_hold_the_caller() {
        let caller = thread::current().id();
        let started = std::time::Instant::now();
        let waiting = in_thread("test", move || {
            thread::sleep(Duration::from_millis(150));
            thread::current().id()
        });
        // Asking for the future did not wait for the work.
        assert!(started.elapsed() < Duration::from_millis(100));
        let worker = block_on(waiting).unwrap();
        assert_ne!(worker, caller);
    }

    #[test]
    fn work_that_panics_gives_none_not_a_panic_here() {
        let answer: Option<u8> = block_on(in_thread("test", || panic!("on purpose")));
        assert_eq!(answer, None);
    }
}
