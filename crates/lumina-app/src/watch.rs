//! A clock for the things that are checked now and then.
//!
//! iced's own timer needs a different async runtime than the one Lumina uses,
//! and a theme folder only needs looking at once a second, so the clock is a
//! thread that sleeps. It stops by itself when nobody listens any more.

use std::{thread, time::Duration};

use iced::futures::{Stream, channel::mpsc};

/// How often the folder of the theme in use is looked at.
pub(crate) const THEME_POLL: Duration = Duration::from_secs(1);

/// A stream that yields `()` every `every`, for as long as it is being read.
///
/// If the reader is slow, ticks are dropped rather than queued: a late check
/// is enough, a hundred of them in a row are not.
pub(crate) fn ticks(every: Duration) -> impl Stream<Item = ()> {
    let (mut sender, receiver) = mpsc::channel(1);
    thread::Builder::new()
        .name("lumina-clock".to_owned())
        .spawn(move || {
            loop {
                thread::sleep(every);
                match sender.try_send(()) {
                    Ok(()) => {}
                    // The reader has not taken the last tick yet.
                    Err(error) if error.is_full() => {}
                    // The reader is gone: so are we.
                    Err(_) => break,
                }
            }
        })
        // If the thread cannot start there are simply no ticks, and a theme
        // edited on disk is not noticed until it is chosen again.
        .map_or_else(
            |error| tracing::warn!(%error, "cannot watch the theme folder for changes"),
            drop,
        );
    receiver
}

/// The clock that [`THEME_POLL`] describes.
pub(crate) fn theme_ticks() -> impl Stream<Item = ()> {
    ticks(THEME_POLL)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use iced::futures::{FutureExt as _, StreamExt as _, executor::block_on};

    use super::*;

    #[test]
    fn ticks_keep_coming_at_the_interval() {
        let started = Instant::now();
        let mut clock = Box::pin(ticks(Duration::from_millis(20)));
        for _ in 0..3 {
            assert_eq!(block_on(clock.next()), Some(()));
        }
        assert!(started.elapsed() >= Duration::from_millis(60));
    }

    #[test]
    fn a_slow_reader_does_not_pile_up_ticks() {
        let mut clock = Box::pin(ticks(Duration::from_millis(5)));
        thread::sleep(Duration::from_millis(150));
        // Dozens of ticks were due; only what fits in the channel is waiting.
        let mut waiting = 0;
        while let Some(Some(())) = clock.next().now_or_never() {
            waiting += 1;
            assert!(waiting <= 3, "ticks are piling up");
        }
        assert!(waiting >= 1, "at least one tick is waiting");
    }
}
