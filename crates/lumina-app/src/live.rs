//! The live connection of the session tier: Discord's chat, for the account the
//! user signed in to with their own credentials.
//!
//! - [`start`] runs [`lumina_discord::connection::run`] on a thread of its own
//!   and reports what happens as a stream of [`Report`], so the window never
//!   waits on the network. Nothing happens until the stream is read, and its
//!   last item is always [`Report::Ended`].
//! - [`Live`] is what the window knows of it: which run is current, how it is
//!   going ([`Status`]) and what to do with a report. Reports of a run that was
//!   stopped or replaced are ignored, so a late event cannot bring back an
//!   account the user signed out of.
//!
//! The events that arrive go through the same [`crate::app::Message::Gateway`]
//! as the made-up preview's, so the window has one way to show them.
//!
//! This is the session tier of ADR 0003: it is used only after the user's
//! consent and sign-in, and says in the window that it is unofficial. The
//! messages it receives are only shown; nothing is sent but the keep-alive of
//! the protocol, and nothing is answered automatically.
//!
//! Nothing here has been run against Discord's own servers yet.

use std::thread;
use std::time::Duration;

use iced::futures::channel::mpsc;
use iced::futures::{Stream, StreamExt as _, stream};
use lumina_discord::connection::{
    self, Cancel, Connector, Environment, Outcome, SystemEnvironment,
};
use lumina_discord::gateway::Event as GatewayEvent;
use lumina_discord::{Link, Stop, Token};

/// Something that happened on the connection.
#[derive(Clone, Debug)]
pub(crate) enum Report {
    /// A connection is being opened.
    Connecting,
    /// An event: the account is ready, a server, a message.
    Event(GatewayEvent),
    /// The connection was lost; the next try is after this long.
    Waiting(Duration),
    /// The connection ended for good: `Ok` if the user asked, `Err` with words
    /// for the user if Discord refused or the connection could not be made.
    Ended(Result<(), String>),
}

/// How the connection is going.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Status {
    /// There is none: nobody is signed in with their own account.
    #[default]
    Off,
    /// A connection is being opened.
    Connecting,
    /// The account is ready and events flow.
    Online,
    /// The connection was lost; another is tried after this long.
    Waiting(Duration),
    /// It stopped and will not be retried: the words say why.
    Stopped(String),
}

impl Status {
    /// What to tell the user, if anything.
    pub(crate) fn words(&self) -> Option<String> {
        match self {
            Self::Off => None,
            Self::Connecting => Some("Connecting to Discord's chat…".to_owned()),
            Self::Online => Some("Connected to Discord's chat.".to_owned()),
            Self::Waiting(wait) => Some(format!(
                "The connection to Discord's chat was lost. Trying again in {} seconds.",
                wait.as_secs().max(1)
            )),
            Self::Stopped(why) => Some(why.clone()),
        }
    }

    /// Whether the account is ready and events flow.
    pub(crate) fn is_online(&self) -> bool {
        matches!(self, Self::Online)
    }
}

/// The connection as the window keeps it.
#[derive(Debug, Default)]
pub(crate) struct Live {
    /// Counts the runs, so that a report says which run it is from.
    run: u64,
    cancel: Option<Cancel>,
    status: Status,
}

impl Live {
    /// How it is going.
    pub(crate) const fn status(&self) -> &Status {
        &self.status
    }

    /// The run in progress: what a request made now belongs to. Changes when
    /// the connection is started again or stopped.
    pub(crate) const fn run(&self) -> u64 {
        self.run
    }

    /// Starts a new run, after asking the one in progress to stop. Gives the
    /// number of the run and the way to stop it.
    pub(crate) fn begin(&mut self) -> (u64, Cancel) {
        self.stop();
        let cancel = Cancel::new();
        self.cancel = Some(cancel.clone());
        self.status = Status::Connecting;
        (self.run, cancel)
    }

    /// Asks the run in progress to stop, if there is one, and forgets it: what
    /// it still reports is ignored.
    pub(crate) fn stop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.run += 1;
        self.status = Status::Off;
    }

    /// Takes in a report of `run`. Gives the event to fold into the window's
    /// data, if the report carried one that is current.
    pub(crate) fn accept(&mut self, run: u64, report: Report) -> Option<GatewayEvent> {
        if run != self.run || self.cancel.is_none() {
            return None;
        }
        match report {
            Report::Connecting => self.status = Status::Connecting,
            Report::Event(event) => {
                if matches!(event, GatewayEvent::Ready(_) | GatewayEvent::Resumed) {
                    self.status = Status::Online;
                }
                return Some(event);
            }
            Report::Waiting(wait) => self.status = Status::Waiting(wait),
            Report::Ended(result) => {
                self.cancel = None;
                self.status = match result {
                    Ok(()) => Status::Off,
                    Err(why) => Status::Stopped(why),
                };
            }
        }
        None
    }
}

/// What the user is told when Discord closes the connection for good.
fn why_stopped(stop: Stop) -> String {
    match stop {
        Stop::AuthenticationFailed => "Discord did not accept the sign-in on the chat connection. \
             Sign out and sign in again."
            .to_owned(),
        Stop::InvalidIntents | Stop::DisallowedIntents => {
            "Discord refused the chat connection.".to_owned()
        }
        Stop::Unsupported(code) => format!(
            "Discord closed the chat connection with code {code}, and trying again would not help."
        ),
    }
}

/// Runs the connection of `token` until `cancel` or until Discord refuses for
/// good, and says what happens. Blocks.
///
/// Events that Lumina has no use for are not reported, so a busy account does
/// not wake the window for nothing.
fn run_with<C: Connector, E: Environment>(
    token: Token,
    connector: &mut C,
    env: &mut E,
    cancel: &Cancel,
    mut say: impl FnMut(Report),
) -> Result<(), String> {
    let mut link = Link::for_account(token);
    let outcome = connection::run(&mut link, connector, env, cancel, |report| match report {
        connection::Report::Connecting => say(Report::Connecting),
        connection::Report::Event(GatewayEvent::Other(_)) => {}
        connection::Report::Event(event) => say(Report::Event(event)),
        connection::Report::Waiting(wait) => say(Report::Waiting(wait)),
    });
    match outcome {
        Outcome::Cancelled => Ok(()),
        Outcome::Stopped(stop) => Err(why_stopped(stop)),
    }
}

/// The connector the thread uses: the real WebSocket.
#[cfg(not(test))]
fn connector() -> Result<lumina_net::WebSocketConnector, String> {
    lumina_net::WebSocketConnector::new().map_err(|error| {
        tracing::warn!(%error, "cannot set up the secure connection");
        "Lumina could not set up a secure connection.".to_owned()
    })
}

/// The connector a test of the window uses: one that is down, so that no test
/// ever reaches Discord with a made-up token.
#[cfg(test)]
#[allow(clippy::unnecessary_wraps)] // the same shape as the real one, which can fail
fn connector() -> Result<Down, String> {
    Ok(Down)
}

#[cfg(test)]
struct Down;

#[cfg(test)]
impl Connector for Down {
    type Socket = NoSocket;

    fn connect(
        &mut self,
        _: &lumina_discord::GatewayUrl,
    ) -> Result<NoSocket, connection::SocketError> {
        Err(connection::SocketError::new("offline in tests"))
    }
}

#[cfg(test)]
enum NoSocket {}

#[cfg(test)]
impl connection::Socket for NoSocket {
    fn read(&mut self, _: Duration) -> Result<connection::Received, connection::SocketError> {
        match *self {}
    }

    fn send(&mut self, _: &str) -> Result<(), connection::SocketError> {
        match *self {}
    }

    fn close(&mut self, _: u16) {
        match *self {}
    }
}

/// Starts the connection of `token` on a thread of its own and reports on it.
///
/// Nothing happens until the stream is polled, and the last item, and the only
/// one of its kind, is always [`Report::Ended`].
pub(crate) fn start(token: Token, cancel: Cancel) -> impl Stream<Item = Report> + Send {
    stream::once(async move { in_thread(token, cancel) })
        .flatten()
        .chain(stream::once(async {
            // Only reached by a thread that ended without saying how (it
            // panicked); the scan below drops it when the thread did say.
            Report::Ended(Err(
                "The connection to Discord's chat stopped unexpectedly.".to_owned(),
            ))
        }))
        .scan(false, |ended, report| {
            let after_the_end = *ended;
            *ended |= matches!(report, Report::Ended(_));
            // `None` closes the stream.
            async move { (!after_the_end).then_some(report) }
        })
}

fn in_thread(token: Token, cancel: Cancel) -> impl Stream<Item = Report> + Send {
    let (sender, receiver) = mpsc::unbounded();
    let early = sender.clone();
    let spawned = thread::Builder::new()
        .name("lumina-chat".to_owned())
        .spawn(move || {
            let result = match connector() {
                Ok(mut connector) => {
                    run_with(
                        token,
                        &mut connector,
                        &mut SystemEnvironment,
                        &cancel,
                        |report| {
                            // Nobody listening any more means the window is gone.
                            let _ = sender.unbounded_send(report);
                        },
                    )
                }
                Err(words) => Err(words),
            };
            let _ = sender.unbounded_send(Report::Ended(result));
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "cannot start the chat thread");
        let _ = early.unbounded_send(Report::Ended(Err(
            "Lumina could not start the connection to Discord's chat.".to_owned(),
        )));
    }
    receiver
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::time::Instant;

    use connection::{Received, Socket, SocketError};
    use iced::futures::executor::block_on;
    use lumina_discord::GatewayUrl;
    use lumina_discord::gateway::{Incoming, parse};

    use super::*;

    const HELLO: &str = r#"{"op":10,"d":{"heartbeat_interval":40000}}"#;

    fn dispatch(name: &str, sequence: u64, data: &str) -> String {
        format!(r#"{{"op":0,"s":{sequence},"t":"{name}","d":{data}}}"#)
    }

    fn ready_text() -> String {
        dispatch(
            "READY",
            1,
            r#"{"user":{"id":"7","username":"me"},"session_id":"s","guilds":[
                {"id":"10","name":"Workshop","channels":[{"id":"11","type":0,"name":"general"}]}]}"#,
        )
    }

    fn event(name: &str, data: &str) -> GatewayEvent {
        match parse(&dispatch(name, 2, data)).unwrap() {
            Incoming::Dispatch { event, .. } => event,
            other => panic!("{other:?}"),
        }
    }

    fn ready() -> GatewayEvent {
        match parse(&ready_text()).unwrap() {
            Incoming::Dispatch { event, .. } => event,
            other => panic!("{other:?}"),
        }
    }

    // The scripted world.

    /// What the scripted socket does when it is read.
    enum Script {
        Text(String),
        Closed(Option<u16>),
    }

    struct Scripted {
        steps: VecDeque<Script>,
        sent: Rc<RefCell<Vec<String>>>,
    }

    impl Socket for Scripted {
        fn read(&mut self, _: Duration) -> Result<Received, SocketError> {
            Ok(match self.steps.pop_front() {
                Some(Script::Text(text)) => Received::Text(text),
                Some(Script::Closed(code)) => Received::Closed(code),
                None => Received::Idle,
            })
        }

        fn send(&mut self, text: &str) -> Result<(), SocketError> {
            self.sent.borrow_mut().push(text.to_owned());
            Ok(())
        }

        fn close(&mut self, _: u16) {}
    }

    struct Scripts {
        connections: VecDeque<Vec<Script>>,
        sent: Rc<RefCell<Vec<String>>>,
        urls: Vec<String>,
    }

    impl Connector for Scripts {
        type Socket = Scripted;

        fn connect(&mut self, url: &GatewayUrl) -> Result<Scripted, SocketError> {
            self.urls.push(url.connect_to());
            match self.connections.pop_front() {
                Some(steps) => Ok(Scripted {
                    steps: steps.into(),
                    sent: Rc::clone(&self.sent),
                }),
                None => Err(SocketError::new("no more scripted connections")),
            }
        }
    }

    /// A clock that only moves when somebody sleeps.
    struct Clock {
        base: Instant,
        elapsed: Cell<Duration>,
    }

    impl Environment for Clock {
        fn now(&mut self) -> Instant {
            self.base + self.elapsed.get()
        }

        fn jitter(&mut self) -> f64 {
            0.0
        }

        fn sleep(&mut self, duration: Duration) {
            self.elapsed.set(self.elapsed.get() + duration);
        }
    }

    fn world(connections: Vec<Vec<Script>>) -> (Scripts, Clock) {
        (
            Scripts {
                connections: connections.into(),
                sent: Rc::default(),
                urls: Vec::new(),
            },
            Clock {
                base: Instant::now(),
                elapsed: Cell::new(Duration::ZERO),
            },
        )
    }

    fn collect(
        connections: Vec<Vec<Script>>,
        cancel: &Cancel,
    ) -> (Result<(), String>, Vec<Report>, Scripts) {
        let (mut connector, mut clock) = world(connections);
        let mut reports = Vec::new();
        let result = run_with(
            Token::new("user.token"),
            &mut connector,
            &mut clock,
            cancel,
            |report| reports.push(report),
        );
        (result, reports, connector)
    }

    // What the connection does.

    #[test]
    fn the_account_is_identified_without_intents_and_its_events_are_reported() {
        let (result, reports, connector) = collect(
            vec![vec![
                Script::Text(HELLO.to_owned()),
                Script::Text(ready_text()),
                Script::Text(dispatch("TYPING_START", 2, "{}")),
                Script::Text(dispatch(
                    "MESSAGE_CREATE",
                    3,
                    r#"{"id":"100","channel_id":"11","author":{"id":"2","username":"bo"},
                        "content":"hello","timestamp":"2021-03-04T05:06:07+00:00"}"#,
                )),
                Script::Closed(Some(4004)),
            ]],
            &Cancel::new(),
        );
        assert_eq!(
            result,
            Err(
                "Discord did not accept the sign-in on the chat connection. \
                 Sign out and sign in again."
                    .to_owned()
            )
        );
        let names: Vec<&str> = reports
            .iter()
            .map(|report| match report {
                Report::Connecting => "connecting",
                Report::Event(GatewayEvent::Ready(_)) => "ready",
                Report::Event(GatewayEvent::MessageCreate(_)) => "message",
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        // The typing notice changes nothing the window shows: not reported.
        assert_eq!(names, ["connecting", "ready", "message"]);
        let sent = connector.sent.borrow();
        let identify: serde_json::Value = serde_json::from_str(&sent[0]).unwrap();
        assert_eq!(identify["op"], 2);
        assert_eq!(identify["d"]["token"], "user.token");
        assert!(identify["d"].get("intents").is_none());
        assert_eq!(identify["d"]["properties"]["browser"], "lumina");
        assert_eq!(
            connector.urls,
            ["wss://gateway.discord.gg/?v=10&encoding=json"]
        );
    }

    #[test]
    fn a_lost_connection_is_reported_and_tried_again() {
        let (result, reports, connector) = collect(
            vec![
                vec![Script::Text(HELLO.to_owned()), Script::Closed(Some(4000))],
                vec![Script::Text(HELLO.to_owned()), Script::Closed(Some(4004))],
            ],
            &Cancel::new(),
        );
        assert!(result.is_err());
        assert_eq!(connector.urls.len(), 2);
        assert!(
            reports
                .iter()
                .any(|report| matches!(report, Report::Waiting(_))),
            "{reports:?}"
        );
    }

    #[test]
    fn a_stop_the_user_asked_for_is_not_an_error() {
        let cancel = Cancel::new();
        cancel.cancel();
        let (result, reports, connector) = collect(vec![vec![]], &cancel);
        assert_eq!(result, Ok(()));
        assert!(reports.is_empty());
        assert_eq!(connector.urls, Vec::<String>::new());
    }

    #[test]
    fn refusals_that_retrying_cannot_fix_have_words_without_a_credential() {
        for stop in [
            Stop::AuthenticationFailed,
            Stop::InvalidIntents,
            Stop::DisallowedIntents,
            Stop::Unsupported(4012),
        ] {
            let words = why_stopped(stop);
            assert_ne!(words, "");
            assert!(!words.contains("user.token"), "{words}");
        }
        assert!(why_stopped(Stop::Unsupported(4012)).contains("4012"));
    }

    // What the window keeps.

    #[test]
    fn a_new_run_is_connecting_and_stopping_it_is_off() {
        let mut live = Live::default();
        assert_eq!(live.status(), &Status::Off);
        let (run, cancel) = live.begin();
        assert_eq!(live.status(), &Status::Connecting);
        assert!(!cancel.is_cancelled());
        live.stop();
        assert!(cancel.is_cancelled(), "the thread is told to stop");
        assert_eq!(live.status(), &Status::Off);
        assert_ne!(live.run(), run);
    }

    #[test]
    fn starting_again_stops_the_run_before() {
        let mut live = Live::default();
        let (first, old) = live.begin();
        let (second, new) = live.begin();
        assert!(old.is_cancelled());
        assert!(!new.is_cancelled());
        assert_ne!(first, second);
        assert_eq!(live.run(), second);
    }

    #[test]
    fn ready_makes_it_online_and_hands_the_event_on() {
        let mut live = Live::default();
        let (run, _cancel) = live.begin();
        assert!(live.accept(run, Report::Connecting).is_none());
        let event = live.accept(run, Report::Event(ready()));
        assert!(matches!(event, Some(GatewayEvent::Ready(_))));
        assert!(live.status().is_online());
        // Other events keep the status and are handed on.
        let message = event_of_message();
        assert_eq!(
            live.accept(run, Report::Event(message.clone())),
            Some(message)
        );
        assert!(live.status().is_online());
        // Losing the connection, then resuming it.
        assert!(
            live.accept(run, Report::Waiting(Duration::from_secs(3)))
                .is_none()
        );
        assert_eq!(live.status(), &Status::Waiting(Duration::from_secs(3)));
        assert!(
            live.accept(run, Report::Event(GatewayEvent::Resumed))
                .is_some()
        );
        assert!(live.status().is_online());
    }

    fn event_of_message() -> GatewayEvent {
        event(
            "MESSAGE_CREATE",
            r#"{"id":"100","channel_id":"11","author":{"id":"2","username":"bo"},
                "content":"hi","timestamp":"2021-03-04T05:06:07+00:00"}"#,
        )
    }

    #[test]
    fn what_a_stopped_run_still_says_is_ignored() {
        let mut live = Live::default();
        let (run, _cancel) = live.begin();
        live.stop();
        assert!(live.accept(run, Report::Event(ready())).is_none());
        assert_eq!(live.status(), &Status::Off, "no account comes back");
        // Nor does a run that was replaced speak for the new one.
        let (old, _) = live.begin();
        let (new, _) = live.begin();
        assert!(live.accept(old, Report::Event(ready())).is_none());
        assert_eq!(live.status(), &Status::Connecting);
        assert!(live.accept(new, Report::Event(ready())).is_some());
    }

    #[test]
    fn how_it_ended_decides_what_the_user_is_told() {
        let mut live = Live::default();
        let (run, _cancel) = live.begin();
        assert!(
            live.accept(run, Report::Ended(Err("because".to_owned())))
                .is_none()
        );
        assert_eq!(live.status(), &Status::Stopped("because".to_owned()));
        assert_eq!(live.status().words().as_deref(), Some("because"));
        // Nothing more is taken from a run that ended.
        assert!(live.accept(run, Report::Event(ready())).is_none());
        // An end the user asked for says nothing.
        let (run, _cancel) = live.begin();
        let _ = live.accept(run, Report::Ended(Ok(())));
        assert_eq!(live.status(), &Status::Off);
        assert_eq!(live.status().words(), None);
    }

    #[test]
    fn each_status_has_words_that_say_the_wait_in_whole_seconds() {
        assert!(Status::Connecting.words().unwrap().contains("Connecting"));
        assert!(Status::Online.words().unwrap().contains("Connected"));
        assert!(
            Status::Waiting(Duration::from_millis(100))
                .words()
                .unwrap()
                .contains("1 seconds")
        );
        assert!(
            Status::Waiting(Duration::from_secs(12))
                .words()
                .unwrap()
                .contains("12 seconds")
        );
    }

    // The thread.

    #[test]
    fn the_stream_ends_with_one_ended_and_a_test_never_reaches_discord() {
        let cancel = Cancel::new();
        let stopper = cancel.clone();
        let reports: Vec<Report> = block_on(async {
            let mut stream = Box::pin(start(Token::new("user.token"), cancel));
            let mut seen = Vec::new();
            while let Some(report) = stream.next().await {
                // The connector of a test is down, so it connects, fails and
                // waits; the user stops it at the first sign of that.
                if matches!(report, Report::Waiting(_)) {
                    stopper.cancel();
                }
                seen.push(report);
            }
            seen
        });
        assert!(matches!(reports.first(), Some(Report::Connecting)));
        assert!(matches!(reports.last(), Some(Report::Ended(Ok(())))));
        assert_eq!(
            reports
                .iter()
                .filter(|report| matches!(report, Report::Ended(_)))
                .count(),
            1
        );
    }
}
