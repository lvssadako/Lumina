//! Keeping a gateway [`Link`] alive over a socket.
//!
//! [`run`] is the loop that owns a connection: it opens a socket, feeds the
//! [`Link`] what arrives, sends what the link asks for, beats the heart, and
//! when the connection is lost it waits (backing off after repeated failures)
//! and opens another. It is a plain blocking loop, meant for a thread of its
//! own, and it holds no socket, clock or random source: those come in through
//! [`Connector`], [`Socket`] and [`Environment`], so every rule here is tested
//! with a scripted socket and a clock that jumps, without a network or a wait.
//!
//! The real WebSocket lives in the `lumina-net` crate, so that this one stays
//! free of TLS and sockets.
//!
//! The credential only travels inside the text that [`Link`] asks to send, so
//! implementations of [`Socket`] must never log that text or put it in an error.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use thiserror::Error;

use crate::gateway::{Action, Event, GatewayUrl, Link, Retry, Stop};

/// How long a read waits at most, so that a request to stop is noticed.
const POLL: Duration = Duration::from_millis(250);
/// The close code used when Lumina drops a connection it wants to reopen. Any
/// code but 1000 and 1001 keeps the session resumable.
const RECONNECT_CODE: u16 = 4000;
/// The close code used when the user asks to stop: it ends the session.
const GOODBYE_CODE: u16 = 1000;
/// How long a connection must have been ready to count as a success, so that
/// one that is ready and drops straight away keeps backing off.
const STABLE_AFTER: Duration = Duration::from_secs(30);

/// What a read from the socket found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Received {
    /// A text message.
    Text(String),
    /// The other side closed the connection, with its close code if it sent one.
    Closed(Option<u16>),
    /// Nothing came in the time allowed.
    Idle,
}

/// Why a socket could not be opened, read or written.
///
/// The reason is for the log: it never contains what was being sent.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("{reason}")]
pub struct SocketError {
    reason: String,
}

impl SocketError {
    /// An error with a reason fit for a log.
    #[must_use]
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

/// One open connection, as the loop sees it.
pub trait Socket {
    /// Waits up to `wait` for the next message. A zero wait only looks.
    ///
    /// # Errors
    ///
    /// [`SocketError`] when the connection is broken. The caller then treats the
    /// connection as lost.
    fn read(&mut self, wait: Duration) -> Result<Received, SocketError>;

    /// Sends a text message. The text may contain the credential: never log it.
    ///
    /// # Errors
    ///
    /// [`SocketError`] when the connection is broken.
    fn send(&mut self, text: &str) -> Result<(), SocketError>;

    /// Closes the connection with `code`, as well as it can. Nothing is reported
    /// back: the connection is dropped either way.
    fn close(&mut self, code: u16);
}

/// Something that opens sockets.
pub trait Connector {
    /// The kind of socket it opens.
    type Socket: Socket;

    /// Opens a connection to `url`.
    ///
    /// # Errors
    ///
    /// [`SocketError`] if the connection could not be made.
    fn connect(&mut self, url: &GatewayUrl) -> Result<Self::Socket, SocketError>;
}

/// The clock, the dice and the sleeping, so tests do not wait.
pub trait Environment {
    /// The current time.
    fn now(&mut self) -> Instant;
    /// A random number from 0 to 1.
    fn jitter(&mut self) -> f64;
    /// Waits for `duration`.
    fn sleep(&mut self, duration: Duration);
}

/// The real clock, a random source from the standard library and a real sleep.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemEnvironment;

impl Environment for SystemEnvironment {
    fn now(&mut self) -> Instant {
        Instant::now()
    }

    fn jitter(&mut self) -> f64 {
        // `RandomState` is seeded randomly by the operating system. That is
        // plenty for spreading out reconnects, which need no secrecy.
        let bits = RandomState::new().build_hasher().finish() >> 32;
        let bits = u32::try_from(bits).unwrap_or(u32::MAX);
        f64::from(bits) / f64::from(u32::MAX)
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// A request to stop [`run`], which can be made from another thread.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// A request that has not been made.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the loop to close the connection and return.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Whether it was asked.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// How long to wait before the next try after failures, growing and capped.
///
/// The link says how long to wait after a close it understands (for example
/// five seconds after being told to slow down); this is for the cases where
/// connecting keeps failing, which must not become a flood of attempts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Backoff {
    failures: u32,
}

impl Backoff {
    /// The first wait.
    pub const BASE: Duration = Duration::from_secs(1);
    /// The longest wait.
    pub const MAX: Duration = Duration::from_mins(1);

    /// Records a failure and returns how long to wait: between half and all of
    /// `BASE * 2^failures`, never more than [`Backoff::MAX`]. `jitter` is a
    /// random number from 0 to 1 (anything else is clamped).
    pub fn failed(&mut self, jitter: f64) -> Duration {
        let jitter = if jitter.is_nan() {
            0.0
        } else {
            jitter.clamp(0.0, 1.0)
        };
        let cap = Self::BASE
            .saturating_mul(2_u32.saturating_pow(self.failures.min(16)))
            .min(Self::MAX);
        self.failures = self.failures.saturating_add(1);
        cap.mul_f64(0.5 + 0.5 * jitter)
    }

    /// Records a connection that worked: the next failure starts from the
    /// shortest wait again.
    pub fn succeeded(&mut self) {
        self.failures = 0;
    }
}

/// What the loop tells its owner.
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    /// A connection is being opened.
    Connecting,
    /// Something happened on the session: ready, a server, a message.
    Event(Event),
    /// The connection was lost; the next one is opened after this long.
    Waiting(Duration),
}

/// Why [`run`] returned.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum Outcome {
    /// The owner asked to stop.
    #[error("stopped on request")]
    Cancelled,
    /// Discord said that connecting again cannot work.
    #[error(transparent)]
    Stopped(#[from] Stop),
}

/// How a connection ended.
enum End {
    Cancelled,
    /// The socket closed or broke, with the close code if there was one.
    Closed(Option<u16>),
    /// The link asked to reconnect.
    Reconnect(Retry),
}

/// Opens a connection and keeps it going until asked to stop or until Discord
/// refuses for good. Blocks.
///
/// `report` is called, on this thread, for everything the owner may want to
/// show or fold into its state.
pub fn run<C: Connector, E: Environment>(
    link: &mut Link,
    connector: &mut C,
    env: &mut E,
    cancel: &Cancel,
    mut report: impl FnMut(Report),
) -> Outcome {
    let mut backoff = Backoff::default();
    loop {
        if cancel.is_cancelled() {
            return Outcome::Cancelled;
        }
        report(Report::Connecting);
        let url = link.url();
        let wait = match connector.connect(&url) {
            Ok(mut socket) => {
                link.on_open();
                let started = env.now();
                let (end, ready) = drive(link, &mut socket, env, cancel, &mut report);
                let retry = match end {
                    End::Cancelled => {
                        socket.close(GOODBYE_CODE);
                        return Outcome::Cancelled;
                    }
                    End::Closed(code) => match link.closed(code) {
                        Ok(retry) => retry,
                        Err(stop) => return Outcome::Stopped(stop),
                    },
                    End::Reconnect(retry) => {
                        socket.close(RECONNECT_CODE);
                        retry
                    }
                };
                if ready && env.now().saturating_duration_since(started) >= STABLE_AFTER {
                    backoff.succeeded();
                    retry.wait
                } else {
                    retry.wait.max(backoff.failed(env.jitter()))
                }
            }
            Err(error) => {
                tracing::warn!(%error, "could not open the gateway connection");
                backoff.failed(env.jitter())
            }
        };
        report(Report::Waiting(wait));
        if !pause(env, cancel, wait) {
            return Outcome::Cancelled;
        }
    }
}

/// Sleeps for `total` in short steps. `false` if told to stop meanwhile.
fn pause<E: Environment>(env: &mut E, cancel: &Cancel, total: Duration) -> bool {
    let mut left = total;
    while !left.is_zero() {
        if cancel.is_cancelled() {
            return false;
        }
        let step = left.min(POLL);
        env.sleep(step);
        left -= step;
    }
    !cancel.is_cancelled()
}

/// Runs one connection until it ends. Also says whether the session was ready
/// at some point.
fn drive<S: Socket, E: Environment>(
    link: &mut Link,
    socket: &mut S,
    env: &mut E,
    cancel: &Cancel,
    report: &mut impl FnMut(Report),
) -> (End, bool) {
    let mut ready = false;
    loop {
        if cancel.is_cancelled() {
            return (End::Cancelled, ready);
        }
        // Beat the heart before reading: a connection that never goes quiet
        // must not starve it.
        let now = env.now();
        if let Some(end) = carry_out(link.tick(now), socket, report) {
            return (end, ready);
        }
        let wait = link
            .next_deadline()
            .map_or(POLL, |due| due.saturating_duration_since(now).min(POLL))
            .max(Duration::from_millis(1));
        match socket.read(wait) {
            Ok(Received::Text(text)) => {
                let (now, jitter) = (env.now(), env.jitter());
                match link.handle(&text, now, jitter) {
                    Ok(actions) => {
                        ready |= link.is_ready();
                        if let Some(end) = carry_out(actions, socket, report) {
                            return (end, ready);
                        }
                    }
                    Err(error) => tracing::warn!(%error, "ignoring a gateway message"),
                }
            }
            Ok(Received::Idle) => {}
            Ok(Received::Closed(code)) => return (End::Closed(code), ready),
            Err(error) => {
                tracing::warn!(%error, "the gateway connection broke");
                return (End::Closed(None), ready);
            }
        }
    }
}

/// Does what the link asked. `Some` if the connection is over.
fn carry_out<S: Socket>(
    actions: Vec<Action>,
    socket: &mut S,
    report: &mut impl FnMut(Report),
) -> Option<End> {
    for action in actions {
        match action {
            Action::Send(message) => {
                if let Err(error) = socket.send(message.as_str()) {
                    tracing::warn!(%error, "could not send to the gateway");
                    return Some(End::Closed(None));
                }
            }
            Action::Event(event) => report(Report::Event(event)),
            Action::Reconnect(retry) => return Some(End::Reconnect(retry)),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    use super::*;
    use crate::Token;
    use crate::gateway::Intents;

    const HELLO: &str = r#"{"op":10,"d":{"heartbeat_interval":40000}}"#;
    const ACK: &str = r#"{"op":11}"#;

    fn ready(sequence: u64) -> String {
        format!(
            r#"{{"op":0,"s":{sequence},"t":"READY","d":{{"user":{{"id":"5","username":"me"}},
            "session_id":"abc","resume_gateway_url":"wss://resume.discord.gg","guilds":[]}}}}"#
        )
    }

    /// What a scripted socket does when it is read.
    enum Step {
        /// Time passes, then this text arrives.
        Text(Duration, String),
        /// The other side closes.
        Closed(Option<u16>),
        /// The connection breaks.
        Fail,
        /// The owner asks to stop.
        Stop,
    }

    fn text(text: &str) -> Step {
        Step::Text(Duration::ZERO, text.to_owned())
    }

    /// Everything the scripted world saw, in order.
    #[derive(Default)]
    struct Log {
        /// `connect(url)` and `sent(op)` and `close(code)` and `sleep(secs)`.
        lines: Vec<String>,
        /// How long each read was allowed to wait.
        waits: Vec<Duration>,
    }

    struct World {
        base: Instant,
        elapsed: Rc<Cell<Duration>>,
        log: Rc<RefCell<Log>>,
        jitters: VecDeque<f64>,
    }

    struct FakeSocket {
        steps: VecDeque<Step>,
        elapsed: Rc<Cell<Duration>>,
        log: Rc<RefCell<Log>>,
        cancel: Cancel,
        fail_sends: bool,
    }

    struct FakeConnector {
        /// One script per connection attempt; `None` is an attempt that fails.
        scripts: VecDeque<Option<VecDeque<Step>>>,
        elapsed: Rc<Cell<Duration>>,
        log: Rc<RefCell<Log>>,
        cancel: Cancel,
        fail_sends: bool,
    }

    impl Socket for FakeSocket {
        fn read(&mut self, wait: Duration) -> Result<Received, SocketError> {
            self.log.borrow_mut().waits.push(wait);
            match self.steps.pop_front() {
                Some(Step::Text(after, text)) => {
                    self.elapsed.set(self.elapsed.get() + after);
                    Ok(Received::Text(text))
                }
                Some(Step::Closed(code)) => Ok(Received::Closed(code)),
                Some(Step::Fail) => Err(SocketError::new("broken")),
                Some(Step::Stop) => {
                    self.cancel.cancel();
                    Ok(Received::Idle)
                }
                None => panic!("the script ran out"),
            }
        }

        fn send(&mut self, text: &str) -> Result<(), SocketError> {
            if self.fail_sends {
                return Err(SocketError::new("cannot write"));
            }
            // Messages to the gateway are not messages from it: read the opcode.
            let value: serde_json::Value = serde_json::from_str(text).unwrap();
            self.log
                .borrow_mut()
                .lines
                .push(format!("sent {}", value["op"]));
            Ok(())
        }

        fn close(&mut self, code: u16) {
            self.log.borrow_mut().lines.push(format!("close {code}"));
        }
    }

    impl Connector for FakeConnector {
        type Socket = FakeSocket;

        fn connect(&mut self, url: &GatewayUrl) -> Result<FakeSocket, SocketError> {
            self.log
                .borrow_mut()
                .lines
                .push(format!("connect {}", url.connect_to()));
            match self.scripts.pop_front().expect("one script per attempt") {
                Some(steps) => Ok(FakeSocket {
                    steps,
                    elapsed: Rc::clone(&self.elapsed),
                    log: Rc::clone(&self.log),
                    cancel: self.cancel.clone(),
                    fail_sends: self.fail_sends,
                }),
                None => Err(SocketError::new("refused")),
            }
        }
    }

    impl Environment for World {
        fn now(&mut self) -> Instant {
            self.base + self.elapsed.get()
        }

        fn jitter(&mut self) -> f64 {
            self.jitters.pop_front().unwrap_or(0.5)
        }

        fn sleep(&mut self, duration: Duration) {
            self.elapsed.set(self.elapsed.get() + duration);
            self.log
                .borrow_mut()
                .lines
                .push(format!("sleep {}ms", duration.as_millis()));
        }
    }

    /// The outcome, the lines of the log and the reports of one scripted run.
    struct Run {
        outcome: Outcome,
        lines: Vec<String>,
        waits: Vec<Duration>,
        reports: Vec<Report>,
        link: Link,
    }

    fn run_script(scripts: Vec<Option<Vec<Step>>>, jitters: &[f64], fail_sends: bool) -> Run {
        let cancel = Cancel::new();
        let elapsed = Rc::new(Cell::new(Duration::ZERO));
        let log = Rc::new(RefCell::new(Log::default()));
        let mut world = World {
            base: Instant::now(),
            elapsed: Rc::clone(&elapsed),
            log: Rc::clone(&log),
            jitters: jitters.iter().copied().collect(),
        };
        let mut connector = FakeConnector {
            scripts: scripts
                .into_iter()
                .map(|script| script.map(VecDeque::from))
                .collect(),
            elapsed,
            log: Rc::clone(&log),
            cancel: cancel.clone(),
            fail_sends,
        };
        let mut link = Link::new(Token::new("secret"), Intents::GUILDS);
        let mut reports = Vec::new();
        let outcome = run(&mut link, &mut connector, &mut world, &cancel, |r| {
            reports.push(r);
        });
        let lines = log.borrow().lines.clone();
        let waits = log.borrow().waits.clone();
        Run {
            outcome,
            lines,
            waits,
            reports,
            link,
        }
    }

    fn lines(run: &Run) -> Vec<&str> {
        run.lines.iter().map(String::as_str).collect()
    }

    const STANDARD: &str = "connect wss://gateway.discord.gg/?v=10&encoding=json";
    const RESUME: &str = "connect wss://resume.discord.gg/?v=10&encoding=json";

    #[test]
    fn a_session_identifies_beats_and_is_reported() {
        let run = run_script(
            vec![Some(vec![
                text(HELLO),
                text(&ready(1)),
                // Nothing for longer than the first beat (jitter 0.5: 20 s).
                Step::Text(Duration::from_secs(21), ACK.to_owned()),
                Step::Stop,
            ])],
            &[0.5, 0.5],
            false,
        );
        assert_eq!(run.outcome, Outcome::Cancelled);
        let lines = lines(&run);
        assert_eq!(lines[0], STANDARD);
        assert_eq!(&lines[1..3], ["sent 2", "sent 1"], "identify, then a beat");
        assert_eq!(
            *lines.last().unwrap(),
            "close 1000",
            "stopping ends the session"
        );
        assert!(matches!(run.reports[0], Report::Connecting));
        assert!(
            run.reports
                .iter()
                .any(|r| matches!(r, Report::Event(Event::Ready(_))))
        );
    }

    #[test]
    fn a_lost_connection_is_resumed_at_the_address_discord_gave() {
        let run = run_script(
            vec![
                Some(vec![text(HELLO), text(&ready(1)), Step::Closed(None)]),
                Some(vec![text(HELLO), Step::Stop]),
            ],
            &[0.5; 8],
            false,
        );
        assert_eq!(run.outcome, Outcome::Cancelled);
        let lines = lines(&run);
        assert_eq!(lines[0], STANDARD);
        assert!(lines.contains(&RESUME), "{lines:?}");
        // The second hello is answered with resume (opcode 6), not identify.
        let second = lines.iter().position(|l| *l == RESUME).unwrap();
        assert_eq!(lines[second + 1], "sent 6");
        assert!(run.reports.iter().any(|r| matches!(r, Report::Waiting(_))));
    }

    #[test]
    fn a_refused_credential_ends_the_loop_without_trying_again() {
        let run = run_script(
            vec![Some(vec![text(HELLO), Step::Closed(Some(4004))])],
            &[],
            false,
        );
        assert_eq!(run.outcome, Outcome::Stopped(Stop::AuthenticationFailed));
        assert_eq!(
            lines(&run)
                .iter()
                .filter(|l| l.starts_with("connect"))
                .count(),
            1
        );
    }

    #[test]
    fn failing_to_connect_backs_off_and_then_works() {
        // Full jitter (1.0) makes the waits the cap of each step: 1, 2, 4 s.
        let run = run_script(
            vec![None, None, None, Some(vec![Step::Closed(Some(4004))])],
            &[1.0, 1.0, 1.0, 1.0],
            false,
        );
        let waits: Vec<Duration> = run
            .reports
            .iter()
            .filter_map(|r| match r {
                Report::Waiting(wait) => Some(*wait),
                _ => None,
            })
            .collect();
        assert_eq!(
            waits,
            [
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::from_secs(4)
            ]
        );
        assert_eq!(run.outcome, Outcome::Stopped(Stop::AuthenticationFailed));
    }

    #[test]
    fn waits_are_slept_in_short_steps() {
        let run = run_script(
            vec![None, Some(vec![Step::Closed(Some(4004))])],
            &[1.0],
            false,
        );
        let sleeps: Vec<&str> = lines(&run)
            .into_iter()
            .filter(|l| l.starts_with("sleep"))
            .collect();
        assert_eq!(sleeps, ["sleep 250ms"; 4], "one second in quarter seconds");
    }

    #[test]
    fn asking_to_stop_during_a_wait_returns_at_once() {
        let cancel = Cancel::new();
        let mut env = SystemEnvironment;
        cancel.cancel();
        assert!(!pause(&mut env, &cancel, Duration::from_secs(3600)));
    }

    #[test]
    fn a_heartbeat_nobody_answered_drops_the_connection_and_resumes() {
        let run = run_script(
            vec![
                Some(vec![
                    text(HELLO),
                    text(&ready(7)),
                    // No ack for the first beat, then the next beat is due.
                    Step::Text(Duration::from_secs(21), "{\"op\":99}".to_owned()),
                    Step::Text(Duration::from_secs(41), "{\"op\":99}".to_owned()),
                ]),
                Some(vec![Step::Stop]),
            ],
            &[0.5; 8],
            false,
        );
        assert_eq!(run.outcome, Outcome::Cancelled);
        let lines = lines(&run);
        assert!(lines.contains(&"close 4000"), "{lines:?}");
        assert!(lines.contains(&RESUME), "the session is kept: {lines:?}");
    }

    #[test]
    fn a_message_that_makes_no_sense_is_skipped_not_fatal() {
        let run = run_script(
            vec![Some(vec![
                text("not json"),
                text(HELLO),
                text("{\"op\":0}"),
                text(&ready(1)),
                Step::Stop,
            ])],
            &[0.5; 4],
            false,
        );
        assert_eq!(run.outcome, Outcome::Cancelled);
        assert!(
            run.reports
                .iter()
                .any(|r| matches!(r, Report::Event(Event::Ready(_))))
        );
    }

    #[test]
    fn a_broken_connection_or_a_failed_write_is_a_lost_connection() {
        let broken = run_script(
            vec![
                Some(vec![text(HELLO), text(&ready(1)), Step::Fail]),
                Some(vec![Step::Stop]),
            ],
            &[0.5; 8],
            false,
        );
        assert!(lines(&broken).contains(&RESUME));

        // Every write fails: the identify cannot be sent, and the loop keeps
        // trying with growing waits instead of spinning.
        let unwritable = run_script(
            vec![
                Some(vec![text(HELLO)]),
                Some(vec![text(HELLO)]),
                Some(vec![Step::Stop]),
            ],
            &[1.0, 1.0],
            true,
        );
        assert_eq!(unwritable.outcome, Outcome::Cancelled);
        let connects = lines(&unwritable)
            .iter()
            .filter(|l| l.starts_with("connect"))
            .count();
        assert_eq!(connects, 3);
    }

    #[test]
    fn a_connection_that_is_ready_and_drops_at_once_keeps_backing_off() {
        // Ready, then closed straight away, three times: the waits grow.
        let flapping = || Some(vec![text(HELLO), text(&ready(1)), Step::Closed(None)]);
        let run = run_script(
            vec![
                flapping(),
                flapping(),
                flapping(),
                Some(vec![Step::Closed(Some(4004))]),
            ],
            &[1.0; 12],
            false,
        );
        let waits: Vec<Duration> = run
            .reports
            .iter()
            .filter_map(|r| match r {
                Report::Waiting(wait) => Some(*wait),
                _ => None,
            })
            .collect();
        assert_eq!(
            waits,
            [
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::from_secs(4)
            ]
        );
    }

    #[test]
    fn a_connection_that_lasted_starts_the_backoff_again() {
        let long = |n: u64| {
            Some(vec![
                text(HELLO),
                text(&ready(n)),
                Step::Text(Duration::from_secs(60), ACK.to_owned()),
                Step::Closed(None),
            ])
        };
        let run = run_script(
            vec![
                None,
                None,
                long(1),
                None,
                Some(vec![Step::Closed(Some(4004))]),
            ],
            &[1.0; 16],
            false,
        );
        let waits: Vec<Duration> = run
            .reports
            .iter()
            .filter_map(|r| match r {
                Report::Waiting(wait) => Some(*wait),
                _ => None,
            })
            .collect();
        // Two failures (1 s, 2 s), a long session (no wait of its own), then a
        // failure that starts again from 1 s.
        assert_eq!(
            waits,
            [
                Duration::from_secs(1),
                Duration::from_secs(2),
                Duration::ZERO,
                Duration::from_secs(1),
            ]
        );
    }

    #[test]
    fn the_wait_the_link_asks_for_is_not_cut_short_by_the_backoff() {
        // Told to slow down (4008): five seconds, though the backoff says one.
        let run = run_script(
            vec![
                Some(vec![text(HELLO), text(&ready(1)), Step::Closed(Some(4008))]),
                Some(vec![Step::Closed(Some(4004))]),
            ],
            &[1.0; 8],
            false,
        );
        let waits: Vec<Duration> = run
            .reports
            .iter()
            .filter_map(|r| match r {
                Report::Waiting(wait) => Some(*wait),
                _ => None,
            })
            .collect();
        assert_eq!(waits, [Duration::from_secs(5)]);
    }

    #[test]
    fn reads_wait_until_the_next_beat_but_never_longer_than_a_poll() {
        let run = run_script(
            vec![Some(vec![
                text(HELLO),
                // The first beat is due at 20 s (jitter 0.5): 100 ms from now.
                Step::Text(Duration::from_millis(19_900), ACK.to_owned()),
                Step::Stop,
            ])],
            &[0.5],
            false,
        );
        let ms: Vec<u128> = run.waits.iter().map(Duration::as_millis).collect();
        // Before hello there is no beat to wait for; before the ack it is far
        // off; after it the heartbeat is 100 ms away.
        assert_eq!(ms, [250, 250, 100]);
        assert!(run.waits.iter().all(|wait| !wait.is_zero()));
    }

    #[test]
    fn a_link_that_was_stopped_is_left_stopped() {
        let run = run_script(
            vec![Some(vec![text(HELLO), Step::Closed(Some(4013))])],
            &[],
            false,
        );
        assert_eq!(run.outcome, Outcome::Stopped(Stop::InvalidIntents));
        assert!(!run.link.is_ready());
    }

    #[test]
    fn backoff_grows_is_capped_jittered_and_resets() {
        let mut backoff = Backoff::default();
        let waits: Vec<u64> = (0..9).map(|_| backoff.failed(1.0).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        backoff.succeeded();
        assert_eq!(backoff.failed(1.0), Backoff::BASE);

        // The jitter takes off at most half, and bad numbers are safe.
        let mut fresh = Backoff::default();
        assert_eq!(fresh.failed(0.0), Backoff::BASE / 2);
        let mut fresh = Backoff::default();
        assert_eq!(fresh.failed(f64::NAN), Backoff::BASE / 2);
        let mut fresh = Backoff::default();
        assert_eq!(fresh.failed(7.0), Backoff::BASE);
        let mut many = Backoff::default();
        for _ in 0..1000 {
            assert!(many.failed(1.0) <= Backoff::MAX);
        }
    }

    #[test]
    fn the_system_jitter_is_a_fraction_that_varies() {
        let mut env = SystemEnvironment;
        let values: Vec<f64> = (0..32).map(|_| env.jitter()).collect();
        assert!(values.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(
            values
                .windows(2)
                .any(|pair| pair[0].to_bits() != pair[1].to_bits())
        );
    }

    #[test]
    fn the_cancel_request_is_shared_between_clones() {
        let cancel = Cancel::new();
        let other = cancel.clone();
        assert!(!other.is_cancelled());
        cancel.cancel();
        assert!(other.is_cancelled());
    }

    #[test]
    fn socket_errors_show_only_their_reason() {
        let error = SocketError::new("connection reset");
        assert_eq!(error.to_string(), "connection reset");
    }
}
