use std::time::{Duration, Instant};

use thiserror::Error;

use super::incoming::{self, Event, FrameError, Incoming};
use super::intents::Intents;
use super::outgoing::{self, Outbound};
use super::url::GatewayUrl;
use crate::Token;

/// How long to wait after Discord says a session is invalid, at least.
const INVALID_SESSION_PAUSE: Duration = Duration::from_secs(1);
/// How much longer than that, at most.
const INVALID_SESSION_SPREAD: Duration = Duration::from_secs(4);
/// How long to wait after being told to slow down.
const RATE_LIMIT_PAUSE: Duration = Duration::from_secs(5);

/// What the code that owns the socket has to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Put this message on the socket.
    Send(Outbound),
    /// Something the rest of the program may want to know about. The session
    /// state has already been updated.
    Event(Event),
    /// Close the socket (with a code other than 1000 or 1001, which would end
    /// the session), wait, then open a new one.
    Reconnect(Retry),
}

/// How to come back after a connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retry {
    /// Whether the session can be picked up where it stopped. The next
    /// [`Link::url`] and the next hello already follow this choice.
    pub resume: bool,
    /// How long to wait before connecting. Backing off after *repeated*
    /// failures is up to the caller.
    pub wait: Duration,
}

/// Why a connection must not be retried.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum Stop {
    /// Close code 4004.
    #[error("Discord refused the credential")]
    AuthenticationFailed,
    /// Close code 4013.
    #[error("Discord does not accept the groups of events that were asked for")]
    InvalidIntents,
    /// Close code 4014.
    #[error(
        "a group of events that was asked for needs approval that this application \
         does not have; it can be enabled in Discord's developer portal"
    )]
    DisallowedIntents,
    /// Another code that retrying cannot fix.
    #[error("Discord closed the connection with code {0}, which reconnecting cannot fix")]
    Unsupported(u16),
}

/// Why a message broke the rules of the protocol.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum LinkError {
    /// The message could not be understood.
    #[error(transparent)]
    Frame(#[from] FrameError),
    /// A hello at a moment when none was expected.
    #[error("Discord sent hello when none was expected")]
    UnexpectedHello,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// No socket.
    Idle,
    /// A socket is open and the hello has not come.
    AwaitingHello,
    /// Identify or resume is sent.
    Authenticating,
    /// Ready or resumed came.
    Ready,
    /// Retrying cannot help.
    Stopped,
}

#[derive(Clone, Debug)]
struct Session {
    id: String,
    resume_url: Option<GatewayUrl>,
}

#[derive(Clone, Copy, Debug)]
struct Beat {
    interval: Duration,
    due: Instant,
    awaiting_ack: bool,
}

/// One gateway session, as a state machine without any I/O.
///
/// The code that owns the socket feeds it what happens (a message arrived, the
/// clock reached [`Link::next_deadline`], the socket closed) and carries out the
/// [`Action`]s it returns. The clock and the random numbers come from outside,
/// so every rule here is tested without a network or a wait.
///
/// It sends the heartbeat, answers hello with identify or resume, keeps the
/// sequence number and the session, and decides whether a lost connection can
/// resume.
///
/// ```
/// use std::time::Instant;
/// use lumina_discord::{Action, Intents, Link, Token};
///
/// let mut link = Link::new(Token::new("secret"), Intents::GUILDS);
/// link.on_open();
/// let now = Instant::now();
/// let hello = r#"{"op":10,"d":{"heartbeat_interval":41250}}"#;
/// let actions = link.handle(hello, now, 0.5).unwrap();
/// // The answer to hello is an identify message (opcode 2).
/// assert!(matches!(&actions[..], [Action::Send(m)] if m.op() == 2));
/// ```
#[derive(Debug)]
pub struct Link {
    token: Token,
    /// What a bot asks for; none for a user's own account.
    intents: Option<Intents>,
    phase: Phase,
    sequence: Option<u64>,
    session: Option<Session>,
    beat: Option<Beat>,
}

/// A random number as a fraction: NaN and values out of range become safe ones.
fn fraction(jitter: f64) -> f64 {
    if jitter.is_nan() {
        0.0
    } else {
        jitter.clamp(0.0, 1.0)
    }
}

impl Link {
    /// A link that has not connected yet.
    #[must_use]
    pub fn new(token: Token, intents: Intents) -> Self {
        Self::with(token, Some(intents))
    }

    /// A link for a user's own account (the session tier of ADR 0003). Such an
    /// account has no intents: Discord sends it what it may see. Lumina still
    /// says it is Lumina in the identify message.
    #[must_use]
    pub fn for_account(token: Token) -> Self {
        Self::with(token, None)
    }

    fn with(token: Token, intents: Option<Intents>) -> Self {
        Self {
            token,
            intents,
            phase: Phase::Idle,
            sequence: None,
            session: None,
            beat: None,
        }
    }

    /// The address to open next: where the session resumes, or the standard
    /// gateway.
    #[must_use]
    pub fn url(&self) -> GatewayUrl {
        self.session
            .as_ref()
            .and_then(|session| session.resume_url.clone())
            .unwrap_or_else(GatewayUrl::standard)
    }

    /// Whether the session is ready: the account is known and events flow.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.phase == Phase::Ready
    }

    /// Tells the link that a socket is open. Call it after every connect.
    pub fn on_open(&mut self) {
        if self.phase != Phase::Stopped {
            self.phase = Phase::AwaitingHello;
            self.beat = None;
        }
    }

    /// When [`Link::tick`] next has something to do, if it ever will.
    #[must_use]
    pub fn next_deadline(&self) -> Option<Instant> {
        self.beat.map(|beat| beat.due)
    }

    /// Handles one text message from the socket.
    ///
    /// `jitter` is a random number from 0 to 1 (anything else is clamped).
    ///
    /// # Errors
    ///
    /// [`LinkError`] if the message is not understood or breaks the protocol.
    /// The link is unchanged; the caller decides whether to carry on or
    /// reconnect.
    pub fn handle(
        &mut self,
        text: &str,
        now: Instant,
        jitter: f64,
    ) -> Result<Vec<Action>, LinkError> {
        if matches!(self.phase, Phase::Idle | Phase::Stopped) {
            return Ok(Vec::new());
        }
        let jitter = fraction(jitter);
        let actions = match incoming::parse(text)? {
            Incoming::Hello { heartbeat_interval } => {
                if self.phase != Phase::AwaitingHello {
                    return Err(LinkError::UnexpectedHello);
                }
                self.phase = Phase::Authenticating;
                self.beat = Some(Beat {
                    interval: heartbeat_interval,
                    due: now + heartbeat_interval.mul_f64(jitter),
                    awaiting_ack: false,
                });
                vec![Action::Send(self.authenticate())]
            }
            Incoming::HeartbeatAck => {
                if let Some(beat) = &mut self.beat {
                    beat.awaiting_ack = false;
                }
                Vec::new()
            }
            Incoming::Heartbeat => vec![Action::Send(outgoing::heartbeat(self.sequence))],
            Incoming::Reconnect => {
                vec![self.drop_connection(self.session.is_some(), Duration::ZERO)]
            }
            Incoming::InvalidSession { resumable } => {
                let resume = resumable && self.session.is_some();
                if !resume {
                    self.forget_session();
                }
                let wait = INVALID_SESSION_PAUSE + INVALID_SESSION_SPREAD.mul_f64(jitter);
                vec![self.drop_connection(resume, wait)]
            }
            Incoming::Dispatch { sequence, event } => {
                self.sequence = Some(sequence);
                match &event {
                    Event::Ready(ready) => {
                        self.session = Some(Session {
                            id: ready.session_id.clone(),
                            resume_url: ready.resume_url.clone(),
                        });
                        self.phase = Phase::Ready;
                    }
                    Event::Resumed => self.phase = Phase::Ready,
                    Event::GuildCreate(_)
                    | Event::MessageCreate(_)
                    | Event::ChannelCreate(_)
                    | Event::MessageUpdate(_)
                    | Event::MessageDelete { .. }
                    | Event::MessageDeleteBulk { .. }
                    | Event::ReactionAdd { .. }
                    | Event::ReactionRemove { .. }
                    | Event::ReactionRemoveAll { .. }
                    | Event::ReactionRemoveEmoji { .. }
                    | Event::ThreadChanged { .. }
                    | Event::ThreadDeleted { .. }
                    | Event::ThreadsSynced { .. }
                    | Event::Other(_) => {}
                }
                vec![Action::Event(event)]
            }
            Incoming::Unknown(op) => {
                tracing::debug!(op, "ignoring a gateway opcode this version does not know");
                Vec::new()
            }
        };
        Ok(actions)
    }

    /// Call when the clock reaches [`Link::next_deadline`]. Sends the heartbeat,
    /// or reconnects if the last one was never answered.
    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        let Some(beat) = &mut self.beat else {
            return Vec::new();
        };
        if now < beat.due {
            return Vec::new();
        }
        if beat.awaiting_ack {
            // No answer to the last heartbeat: the connection is dead.
            return vec![self.drop_connection(self.session.is_some(), Duration::ZERO)];
        }
        beat.awaiting_ack = true;
        beat.due = now + beat.interval;
        vec![Action::Send(outgoing::heartbeat(self.sequence))]
    }

    /// Call when the socket closed, with the close code if there was one.
    ///
    /// # Errors
    ///
    /// [`Stop`] when retrying cannot help; the link then ignores everything.
    pub fn closed(&mut self, code: Option<u16>) -> Result<Retry, Stop> {
        self.phase = Phase::Idle;
        self.beat = None;
        let retry = match code {
            Some(4004) => return Err(self.stop(Stop::AuthenticationFailed)),
            Some(4013) => return Err(self.stop(Stop::InvalidIntents)),
            Some(4014) => return Err(self.stop(Stop::DisallowedIntents)),
            Some(code @ (4010..=4012)) => return Err(self.stop(Stop::Unsupported(code))),
            // Closing with 1000 or 1001 ends a session for good, and these say
            // the session or the sequence number is no good.
            Some(1000 | 1001 | 4003 | 4005 | 4007 | 4009) => Retry {
                resume: false,
                wait: Duration::ZERO,
            },
            Some(4008) => Retry {
                resume: self.session.is_some(),
                wait: RATE_LIMIT_PAUSE,
            },
            // No close frame, or an error that leaves the session alone.
            _ => Retry {
                resume: self.session.is_some(),
                wait: Duration::ZERO,
            },
        };
        if !retry.resume {
            self.forget_session();
        }
        Ok(retry)
    }

    fn stop(&mut self, reason: Stop) -> Stop {
        self.phase = Phase::Stopped;
        self.forget_session();
        reason
    }

    fn forget_session(&mut self) {
        self.session = None;
        self.sequence = None;
    }

    fn drop_connection(&mut self, resume: bool, wait: Duration) -> Action {
        self.phase = Phase::Idle;
        self.beat = None;
        Action::Reconnect(Retry { resume, wait })
    }

    fn authenticate(&self) -> Outbound {
        match &self.session {
            Some(session) => outgoing::resume(&self.token, &session.id, self.sequence.unwrap_or(0)),
            None => outgoing::identify(&self.token, self.intents),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const HELLO: &str = r#"{"op":10,"d":{"heartbeat_interval":40000}}"#;
    const ACK: &str = r#"{"op":11}"#;
    const READY: &str = r#"{"op":0,"s":1,"t":"READY","d":{
        "user":{"id":"7","username":"lumina-bot","bot":true},
        "session_id":"sess-1","guilds":[],
        "resume_gateway_url":"wss://gateway-eu.discord.gg"}}"#;

    fn link() -> Link {
        let mut link = Link::new(Token::new("tok-secret"), Intents::GUILDS);
        link.on_open();
        link
    }

    fn sent(actions: &[Action]) -> Vec<Value> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::Send(message) => Some(serde_json::from_str(message.as_str()).unwrap()),
                _ => None,
            })
            .collect()
    }

    /// A link that has said hello, identified and got ready.
    fn ready_link(now: Instant) -> Link {
        let mut link = link();
        link.handle(HELLO, now, 0.0).unwrap();
        link.handle(READY, now, 0.0).unwrap();
        link
    }

    #[test]
    fn hello_is_answered_with_identify() {
        let mut link = link();
        let actions = link.handle(HELLO, Instant::now(), 0.5).unwrap();
        let messages = sent(&actions);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["op"], 2);
        assert_eq!(messages[0]["d"]["token"], "tok-secret");
        assert_eq!(messages[0]["d"]["intents"], 1);
        assert!(!link.is_ready());
    }

    #[test]
    fn a_users_account_identifies_without_intents() {
        let mut link = Link::for_account(Token::new("user.token"));
        link.on_open();
        let actions = link.handle(HELLO, Instant::now(), 0.5).unwrap();
        let messages = sent(&actions);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["op"], 2);
        assert_eq!(messages[0]["d"]["token"], "user.token");
        assert!(messages[0]["d"].get("intents").is_none());
        assert_eq!(messages[0]["d"]["properties"]["browser"], "lumina");
    }

    #[test]
    fn the_first_heartbeat_is_a_random_part_of_the_interval_away() {
        let now = Instant::now();
        for (jitter, expected) in [(0.0, 0), (0.5, 20_000), (1.0, 40_000)] {
            let mut link = link();
            link.handle(HELLO, now, jitter).unwrap();
            assert_eq!(
                link.next_deadline(),
                Some(now + Duration::from_millis(expected)),
                "jitter {jitter}"
            );
        }
    }

    #[test]
    fn a_nonsense_jitter_is_clamped_not_a_panic() {
        let now = Instant::now();
        for (jitter, expected) in [
            (f64::NAN, 0),
            (-3.0, 0),
            (7.0, 40_000),
            (f64::INFINITY, 40_000),
        ] {
            let mut link = link();
            link.handle(HELLO, now, jitter).unwrap();
            assert_eq!(
                link.next_deadline(),
                Some(now + Duration::from_millis(expected)),
                "jitter {jitter}"
            );
        }
    }

    #[test]
    fn nothing_is_sent_before_the_heartbeat_is_due() {
        let now = Instant::now();
        let mut link = link();
        link.handle(HELLO, now, 0.5).unwrap();
        assert_eq!(link.tick(now + Duration::from_millis(19_999)), []);
        let actions = link.tick(now + Duration::from_secs(20));
        assert_eq!(sent(&actions), [json!({"op": 1, "d": null})]);
    }

    #[test]
    fn heartbeats_repeat_every_interval_while_they_are_answered() {
        let now = Instant::now();
        let mut link = ready_link(now);
        let mut at = now;
        for round in 1..=3_u64 {
            let actions = link.tick(at);
            assert_eq!(sent(&actions), [json!({"op": 1, "d": 1})], "round {round}");
            link.handle(ACK, at, 0.0).unwrap();
            at += Duration::from_secs(40);
            assert_eq!(link.next_deadline(), Some(at));
        }
    }

    #[test]
    fn a_late_tick_does_not_make_a_burst_of_heartbeats() {
        let now = Instant::now();
        let mut link = link();
        link.handle(HELLO, now, 0.0).unwrap();
        let late = now + Duration::from_secs(500);
        assert_eq!(link.tick(late).len(), 1);
        assert_eq!(link.next_deadline(), Some(late + Duration::from_secs(40)));
    }

    #[test]
    fn a_heartbeat_with_no_answer_means_the_connection_is_dead() {
        let now = Instant::now();
        let mut link = ready_link(now);
        assert_eq!(link.tick(now).len(), 1);
        let later = now + Duration::from_secs(40);
        assert_eq!(
            link.tick(later),
            [Action::Reconnect(Retry {
                resume: true,
                wait: Duration::ZERO
            })]
        );
        // Dead links stop beating until the next socket says hello.
        assert_eq!(link.next_deadline(), None);
        assert_eq!(link.tick(later + Duration::from_secs(99)), []);
    }

    #[test]
    fn a_dead_link_without_a_session_starts_over() {
        let now = Instant::now();
        let mut link = link();
        link.handle(HELLO, now, 0.0).unwrap();
        link.tick(now);
        assert_eq!(
            link.tick(now + Duration::from_secs(40)),
            [Action::Reconnect(Retry {
                resume: false,
                wait: Duration::ZERO
            })]
        );
    }

    #[test]
    fn the_server_can_ask_for_a_heartbeat_at_once() {
        let now = Instant::now();
        let mut link = ready_link(now);
        let actions = link.handle(r#"{"op":1,"d":1}"#, now, 0.0).unwrap();
        assert_eq!(sent(&actions), [json!({"op": 1, "d": 1})]);
    }

    #[test]
    fn heartbeats_carry_the_latest_sequence() {
        let now = Instant::now();
        let mut link = ready_link(now);
        link.handle(r#"{"op":0,"s":2,"t":"TYPING_START","d":{}}"#, now, 0.0)
            .unwrap();
        link.handle(r#"{"op":0,"s":3,"t":"TYPING_START","d":{}}"#, now, 0.0)
            .unwrap();
        let actions = link.tick(now);
        assert_eq!(sent(&actions), [json!({"op": 1, "d": 3})]);
    }

    #[test]
    fn servers_and_messages_are_passed_on_and_counted() {
        let now = Instant::now();
        let mut link = ready_link(now);
        let guild = r#"{"op":0,"s":2,"t":"GUILD_CREATE","d":{"id":"10","name":"Workshop"}}"#;
        let message = r#"{"op":0,"s":3,"t":"MESSAGE_CREATE","d":{"id":"100","channel_id":"12",
            "author":{"id":"2","username":"bo"},"content":"hi",
            "timestamp":"2021-03-04T05:06:07+00:00"}}"#;
        let actions = link.handle(guild, now, 0.0).unwrap();
        assert!(
            matches!(&actions[..], [Action::Event(Event::GuildCreate(g))] if g.name == "Workshop")
        );
        let actions = link.handle(message, now, 0.0).unwrap();
        assert!(
            matches!(&actions[..], [Action::Event(Event::MessageCreate(m))] if m.content == "hi")
        );
        assert_eq!(sent(&link.tick(now)), [json!({"op": 1, "d": 3})]);
    }

    #[test]
    fn an_event_that_cannot_be_read_is_an_error_and_the_link_carries_on() {
        let now = Instant::now();
        let mut link = ready_link(now);
        let bad = r#"{"op":0,"s":2,"t":"MESSAGE_CREATE","d":{"id":"nope"}}"#;
        assert!(matches!(
            link.handle(bad, now, 0.0),
            Err(LinkError::Frame(FrameError::Malformed(_)))
        ));
        assert!(link.is_ready());
        // The sequence did not move, so a resume would deliver it again.
        assert_eq!(sent(&link.tick(now)), [json!({"op": 1, "d": 1})]);
    }

    #[test]
    fn ready_makes_the_link_ready_and_is_passed_on() {
        let now = Instant::now();
        let mut link = link();
        link.handle(HELLO, now, 0.0).unwrap();
        let actions = link.handle(READY, now, 0.0).unwrap();
        assert!(link.is_ready());
        match &actions[..] {
            [Action::Event(Event::Ready(ready))] => {
                assert_eq!(ready.user.username, "lumina-bot");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_dropped_connection_is_resumed_where_it_stopped() {
        let now = Instant::now();
        let mut link = ready_link(now);
        link.handle(r#"{"op":0,"s":2,"t":"TYPING_START","d":{}}"#, now, 0.0)
            .unwrap();
        assert_eq!(link.url().host(), "gateway-eu.discord.gg");
        assert_eq!(
            link.closed(None),
            Ok(Retry {
                resume: true,
                wait: Duration::ZERO
            })
        );
        assert!(!link.is_ready());
        link.on_open();
        let actions = link.handle(HELLO, now, 0.0).unwrap();
        assert_eq!(
            sent(&actions),
            [json!({"op": 6, "d": {"token": "tok-secret", "session_id": "sess-1", "seq": 2}})]
        );
    }

    #[test]
    fn a_resumed_session_is_ready_again() {
        let now = Instant::now();
        let mut link = ready_link(now);
        link.closed(None).unwrap();
        link.on_open();
        link.handle(HELLO, now, 0.0).unwrap();
        assert!(!link.is_ready());
        let actions = link
            .handle(r#"{"op":0,"s":3,"t":"RESUMED","d":{}}"#, now, 0.0)
            .unwrap();
        assert_eq!(actions, [Action::Event(Event::Resumed)]);
        assert!(link.is_ready());
    }

    #[test]
    fn codes_that_end_the_session_start_a_new_one() {
        for code in [1000, 1001, 4003, 4005, 4007, 4009] {
            let now = Instant::now();
            let mut link = ready_link(now);
            assert_eq!(
                link.closed(Some(code)),
                Ok(Retry {
                    resume: false,
                    wait: Duration::ZERO
                }),
                "code {code}"
            );
            assert_eq!(link.url(), GatewayUrl::standard(), "code {code}");
            link.on_open();
            let actions = link.handle(HELLO, now, 0.0).unwrap();
            assert_eq!(sent(&actions)[0]["op"], 2, "code {code}");
        }
    }

    #[test]
    fn codes_that_leave_the_session_alone_resume_it() {
        for code in [None, Some(1006), Some(4000), Some(4001), Some(4002)] {
            let mut link = ready_link(Instant::now());
            assert_eq!(
                link.closed(code),
                Ok(Retry {
                    resume: true,
                    wait: Duration::ZERO
                }),
                "code {code:?}"
            );
        }
    }

    #[test]
    fn being_rate_limited_resumes_after_a_pause() {
        let mut link = ready_link(Instant::now());
        assert_eq!(
            link.closed(Some(4008)),
            Ok(Retry {
                resume: true,
                wait: Duration::from_secs(5)
            })
        );
    }

    #[test]
    fn without_a_session_there_is_nothing_to_resume() {
        let mut link = link();
        assert_eq!(
            link.closed(None),
            Ok(Retry {
                resume: false,
                wait: Duration::ZERO
            })
        );
    }

    #[test]
    fn some_codes_mean_give_up() {
        let cases = [
            (4004, Stop::AuthenticationFailed),
            (4010, Stop::Unsupported(4010)),
            (4011, Stop::Unsupported(4011)),
            (4012, Stop::Unsupported(4012)),
            (4013, Stop::InvalidIntents),
            (4014, Stop::DisallowedIntents),
        ];
        for (code, reason) in cases {
            let now = Instant::now();
            let mut link = ready_link(now);
            assert_eq!(link.closed(Some(code)), Err(reason), "code {code}");
            // A stopped link is inert: no reconnecting, no messages.
            link.on_open();
            assert_eq!(link.handle(HELLO, now, 0.0), Ok(vec![]), "code {code}");
            assert_eq!(link.next_deadline(), None);
            assert_eq!(link.tick(now + Duration::from_secs(999)), []);
            assert_eq!(link.url(), GatewayUrl::standard());
        }
    }

    #[test]
    fn the_reasons_to_stop_never_mention_a_credential() {
        for reason in [
            Stop::AuthenticationFailed,
            Stop::InvalidIntents,
            Stop::DisallowedIntents,
            Stop::Unsupported(4011),
        ] {
            let text = format!("{reason} {reason:?}");
            assert!(!text.to_lowercase().contains("token"), "{text}");
        }
    }

    #[test]
    fn the_server_asking_to_reconnect_resumes_without_waiting() {
        let now = Instant::now();
        let mut link = ready_link(now);
        let actions = link.handle(r#"{"op":7,"d":null}"#, now, 0.9).unwrap();
        assert_eq!(
            actions,
            [Action::Reconnect(Retry {
                resume: true,
                wait: Duration::ZERO
            })]
        );
        assert_eq!(link.next_deadline(), None);
    }

    #[test]
    fn an_invalid_session_waits_one_to_five_seconds() {
        let now = Instant::now();
        for (jitter, wait) in [(0.0, 1), (0.5, 3), (1.0, 5)] {
            let mut link = ready_link(now);
            let actions = link.handle(r#"{"op":9,"d":true}"#, now, jitter).unwrap();
            assert_eq!(
                actions,
                [Action::Reconnect(Retry {
                    resume: true,
                    wait: Duration::from_secs(wait)
                })],
                "jitter {jitter}"
            );
        }
    }

    #[test]
    fn an_invalid_session_that_cannot_resume_forgets_the_session() {
        let now = Instant::now();
        let mut link = ready_link(now);
        let actions = link.handle(r#"{"op":9,"d":false}"#, now, 0.0).unwrap();
        assert_eq!(
            actions,
            [Action::Reconnect(Retry {
                resume: false,
                wait: Duration::from_secs(1)
            })]
        );
        assert_eq!(link.url(), GatewayUrl::standard());
        link.on_open();
        let actions = link.handle(HELLO, now, 0.0).unwrap();
        assert_eq!(sent(&actions)[0]["op"], 2);
    }

    #[test]
    fn a_resumable_invalid_session_without_a_session_starts_over() {
        let now = Instant::now();
        let mut link = link();
        link.handle(HELLO, now, 0.0).unwrap();
        let actions = link.handle(r#"{"op":9,"d":true}"#, now, 0.0).unwrap();
        assert!(matches!(
            &actions[..],
            [Action::Reconnect(Retry { resume: false, .. })]
        ));
    }

    #[test]
    fn a_second_hello_is_a_protocol_error() {
        let now = Instant::now();
        let mut link = link();
        link.handle(HELLO, now, 0.0).unwrap();
        assert_eq!(
            link.handle(HELLO, now, 0.0),
            Err(LinkError::UnexpectedHello)
        );
        // And it changed nothing: the heartbeat still runs.
        assert!(link.next_deadline().is_some());
    }

    #[test]
    fn messages_that_are_not_understood_are_errors_and_change_nothing() {
        let now = Instant::now();
        let mut link = ready_link(now);
        let before = link.next_deadline();
        assert!(matches!(
            link.handle("not json", now, 0.0),
            Err(LinkError::Frame(FrameError::Malformed(_)))
        ));
        assert_eq!(link.next_deadline(), before);
        assert!(link.is_ready());
    }

    #[test]
    fn unknown_opcodes_are_ignored() {
        let now = Instant::now();
        let mut link = ready_link(now);
        assert_eq!(link.handle(r#"{"op":42,"d":1}"#, now, 0.0), Ok(vec![]));
    }

    #[test]
    fn messages_before_a_socket_is_open_are_ignored() {
        let mut link = Link::new(Token::new("t"), Intents::none());
        assert_eq!(link.handle(HELLO, Instant::now(), 0.0), Ok(vec![]));
    }

    #[test]
    fn the_resume_address_comes_from_ready_and_a_bad_one_is_not_used() {
        let now = Instant::now();
        let mut link = link();
        link.handle(HELLO, now, 0.0).unwrap();
        link.handle(
            &READY.replace("gateway-eu.discord.gg", "evil.example.com"),
            now,
            0.0,
        )
        .unwrap();
        assert_eq!(link.url(), GatewayUrl::standard());
    }

    #[test]
    fn debug_output_never_contains_the_token() {
        let link = ready_link(Instant::now());
        let shown = format!("{link:?} {link:#?}");
        assert!(!shown.contains("tok-secret"), "{shown}");
    }
}
