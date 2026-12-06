//! Signing in with Discord's official tier, from the window's side.
//!
//! [`lumina_discord::oauth`] holds the rules and [`lumina_net`] the network;
//! this module is what sits between them and the window:
//!
//! - [`Flow`], the order of the steps: open Discord's page, wait for the
//!   browser to come back, trade the code for tokens, ask who the user is. The
//!   network is behind two small traits ([`Listener`], [`Discord`]), so the
//!   order, and what happens when a step fails, are tested with fakes.
//! - [`start`], which runs a [`Flow`] on a thread of its own and reports back
//!   as a stream of [`Progress`], so the window never waits on the network.
//! - [`SignIn`], what the window knows about it and may do next.
//! - [`Stop`], the words for why a sign-in did not happen.
//!
//! Nothing here keeps a credential longer than it has to: the access token is
//! used for the account request and dropped; the one token that can end the
//! grant is handed to the caller in the [`Account`].

use std::future::Future;
use std::thread;
use std::time::Duration;

use iced::futures::{Stream, StreamExt as _, channel::mpsc, channel::oneshot, stream};
use lumina_discord::connection::Cancel;
use lumina_discord::oauth::{self, CallbackError, Login, Tokens};
use lumina_discord::rest::RestError;
use lumina_discord::{Guild, Snowflake, Token, User};
use lumina_net::{CallbackServer, HttpError, HttpsClient, SignInError, WaitError};

/// How long the browser has to come back from Discord's page.
pub(crate) const TIMEOUT: Duration = Duration::from_mins(5);

/// Whether this build can sign in at all: the application that Discord needs
/// for it has to be registered, and its id put in `lumina_discord::oauth`.
pub(crate) fn available() -> bool {
    oauth::client_id().is_some()
}

/// The listener the browser comes back to.
pub(crate) trait Listener {
    /// The port it listens on.
    fn port(&self) -> u16;

    /// Waits for the browser to bring back the code of `login`.
    fn wait(&self, login: &Login, timeout: Duration, cancel: &Cancel) -> Result<Token, WaitError>;
}

impl Listener for CallbackServer {
    fn port(&self) -> u16 {
        Self::port(self)
    }

    fn wait(&self, login: &Login, timeout: Duration, cancel: &Cancel) -> Result<Token, WaitError> {
        Self::wait(self, login, timeout, cancel)
    }
}

/// What the sign-in asks of Discord over HTTPS.
pub(crate) trait Discord {
    /// Trades the code the browser brought back for tokens.
    fn exchange(&self, login: &Login, code: &Token) -> Result<Tokens, SignInError>;

    /// Who the user is and which servers they are in.
    fn account(&self, access: &Token) -> Result<(User, Vec<Guild>), SignInError>;

    /// Ends the grant behind `token`.
    fn revoke(&self, client: Snowflake, token: &Token) -> Result<(), SignInError>;
}

impl Discord for HttpsClient {
    fn exchange(&self, login: &Login, code: &Token) -> Result<Tokens, SignInError> {
        Self::exchange(self, login, code)
    }

    fn account(&self, access: &Token) -> Result<(User, Vec<Guild>), SignInError> {
        Self::account(self, access)
    }

    fn revoke(&self, client: Snowflake, token: &Token) -> Result<(), SignInError> {
        Self::revoke(self, client, token)
    }
}

/// Who signed in and what they can see.
#[derive(Clone, Debug)]
pub(crate) struct Account {
    pub user: User,
    pub guilds: Vec<Guild>,
    /// The token that ends the grant when the user signs out: the refresh token
    /// if Discord gave one, else the access token. Its `Debug` is redacted.
    pub revocable: Token,
}

/// Why a sign-in did not end with an [`Account`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The user cancelled. Not a problem, so nothing to show.
    Cancelled,
    /// Something went wrong; the text says what and is meant to be read by the
    /// user. It never holds a credential.
    Failed(String),
}

impl Stop {
    fn failed(text: impl Into<String>) -> Self {
        Self::Failed(text.into())
    }

    fn waiting(error: WaitError) -> Self {
        match error {
            WaitError::Cancelled => Self::Cancelled,
            WaitError::TimedOut => Self::failed(
                "The browser did not come back within five minutes, so the sign-in was \
                 stopped. You can try again.",
            ),
            WaitError::Refused(CallbackError::Refused(why)) => Self::failed(format!(
                "Discord did not complete the sign-in ({why}). Nothing was changed."
            )),
            WaitError::Refused(other) => Self::failed(format!("The sign-in failed: {other}.")),
            WaitError::Io(why) => Self::failed(format!(
                "Lumina could not listen for the browser on this computer: {why}."
            )),
        }
    }

    fn asking(error: &SignInError) -> Self {
        tracing::warn!(%error, "the sign-in could not be finished");
        Self::failed(match error {
            SignInError::Http(HttpError::Network(_)) => {
                "Lumina could not reach Discord. Check the connection and try again.".to_owned()
            }
            SignInError::Rest(RestError::RateLimited(wait)) => format!(
                "Discord asks to wait {} seconds before trying again.",
                wait.as_secs().max(1)
            ),
            SignInError::Rest(RestError::Server(status)) => {
                format!("Discord had a problem (status {status}). Try again later.")
            }
            other => format!("The sign-in failed: {other}."),
        })
    }
}

/// What a running sign-in reports.
#[derive(Clone, Debug)]
pub(crate) enum Progress {
    /// The browser is being sent to this address. Shown as well, to copy, in
    /// case the browser could not be opened.
    Address(String),
    /// The browser came back; the tokens are being asked for.
    Returned,
    /// It is over.
    Finished(Result<Account, Stop>),
    /// The stream ended. Always the last item: if the sign-in is still shown as
    /// running when it arrives, its thread died without saying why.
    Ended,
}

/// The order of the steps, with the pieces they use.
pub(crate) struct Flow<'a, L, D> {
    pub client: Snowflake,
    pub listener: &'a L,
    pub discord: &'a D,
    pub cancel: &'a Cancel,
    pub timeout: Duration,
}

impl<L: Listener, D: Discord> Flow<'_, L, D> {
    /// Runs the sign-in. `random` must come from the operating system's random
    /// source. `open` is given the address to show the user, `say` is told how
    /// far it got.
    pub(crate) fn run(
        &self,
        random: [u8; 48],
        open: impl FnOnce(&str),
        mut say: impl FnMut(Progress),
    ) -> Result<Account, Stop> {
        let login = Login::new(self.client, self.listener.port(), random)
            .map_err(|error| Stop::failed(format!("The sign-in could not start: {error}.")))?;
        let address = login.url();
        say(Progress::Address(address.clone()));
        open(&address);

        let code = self
            .listener
            .wait(&login, self.timeout, self.cancel)
            .map_err(Stop::waiting)?;
        say(Progress::Returned);

        let tokens = self
            .discord
            .exchange(&login, &code)
            .map_err(|error| Stop::asking(&error))?;
        let (user, guilds) = self
            .discord
            .account(&tokens.access)
            .map_err(|error| Stop::asking(&error))?;
        Ok(Account {
            user,
            guilds,
            revocable: tokens.refresh.unwrap_or(tokens.access),
        })
    }
}

/// Opens `address` in the user's browser. If that is not possible the address
/// is on screen anyway, so the failure is only logged (without the address,
/// which holds the sign-in's `state`).
fn open_in_browser(address: &str) {
    if let Err(error) = open::that_detached(address) {
        tracing::warn!(%error, "could not open the browser");
    }
}

/// Starts a sign-in as `client` on a thread of its own and reports on it.
///
/// Nothing happens until the stream is polled, and the last item is always
/// [`Progress::Ended`].
pub(crate) fn start(client: Snowflake, cancel: Cancel) -> impl Stream<Item = Progress> + Send {
    stream::once(async move { run_in_thread(client, cancel) })
        .flatten()
        .chain(stream::once(async { Progress::Ended }))
}

fn run_in_thread(client: Snowflake, cancel: Cancel) -> impl Stream<Item = Progress> + Send {
    let (sender, receiver) = mpsc::unbounded();
    let early = sender.clone();
    let spawned = thread::Builder::new()
        .name("lumina-sign-in".to_owned())
        .spawn(move || {
            let result = run_for_real(client, &cancel, |progress| {
                // Nobody listening any more means the window is gone.
                let _ = sender.unbounded_send(progress);
            });
            let _ = sender.unbounded_send(Progress::Finished(result));
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "cannot start the sign-in thread");
        let _ = early.unbounded_send(Progress::Finished(Err(Stop::failed(
            "Lumina could not start the sign-in.",
        ))));
    }
    receiver
}

fn run_for_real(
    client: Snowflake,
    cancel: &Cancel,
    say: impl FnMut(Progress),
) -> Result<Account, Stop> {
    let listener = CallbackServer::bind()
        .map_err(|error| Stop::failed(format!("The sign-in could not start: {error}.")))?;
    let random = lumina_net::random_bytes::<48>().map_err(|error| {
        Stop::failed(format!(
            "The sign-in could not start, no secure random numbers: {error}."
        ))
    })?;
    Flow {
        client,
        listener: &listener,
        discord: &HttpsClient::new(),
        cancel,
        timeout: TIMEOUT,
    }
    .run(random, open_in_browser, say)
}

/// Tells Discord that the grant behind `token` is over, off the interface
/// thread. `Err` has words for the user.
pub(crate) fn revoke(client: Snowflake, token: Token) -> impl Future<Output = Result<(), String>> {
    let (sender, receiver) = oneshot::channel();
    let spawned = thread::Builder::new()
        .name("lumina-sign-out".to_owned())
        .spawn(move || {
            let _ = sender.send(revoke_with(&HttpsClient::new(), client, &token));
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "cannot start the sign-out thread");
    }
    async move {
        receiver
            .await
            .unwrap_or_else(|_| Err(REVOKE_FAILED.to_owned()))
    }
}

fn revoke_with(discord: &impl Discord, client: Snowflake, token: &Token) -> Result<(), String> {
    discord.revoke(client, token).map_err(|error| {
        tracing::warn!(%error, "could not revoke the sign-in");
        REVOKE_FAILED.to_owned()
    })
}

/// What the user is told when Discord could not be asked to end the grant.
pub(crate) const REVOKE_FAILED: &str = "You are signed out of Lumina, but Discord could not be \
     told to end the permission. You can remove Lumina yourself in Discord, under Settings, \
     Authorized Apps.";

/// What the window knows about signing in.
#[derive(Clone, Debug, Default)]
pub(crate) enum SignIn {
    /// Not signed in, and not trying.
    #[default]
    Idle,
    /// The browser has been sent to Discord's page.
    Waiting {
        /// The address of that page, once known.
        address: Option<String>,
        cancel: Cancel,
    },
    /// The browser came back and the tokens are being asked for.
    Working,
    /// The user cancelled and the thread is closing the listener.
    Stopping,
    /// The last try failed, in these words. Another can be started.
    Failed(String),
    /// Signed in.
    SignedIn,
}

/// What to do about a [`Progress`] the window was given.
#[derive(Debug)]
pub(crate) enum Next {
    Nothing,
    /// Show this account.
    SignIn(Box<Account>),
    /// A grant nobody wants any more (the user cancelled just as it was
    /// given): end it.
    Revoke(Token),
}

impl SignIn {
    /// Whether a sign-in is under way.
    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Waiting { .. } | Self::Working | Self::Stopping)
    }

    /// Whether the user is signed in.
    pub(crate) fn is_signed_in(&self) -> bool {
        matches!(self, Self::SignedIn)
    }

    /// Whether a new sign-in may be started.
    pub(crate) fn can_start(&self) -> bool {
        matches!(self, Self::Idle | Self::Failed(_))
    }

    /// Notes that a sign-in starts. `None` if one cannot start now; otherwise
    /// the request that stops it.
    pub(crate) fn begin(&mut self) -> Option<Cancel> {
        if !self.can_start() {
            return None;
        }
        let cancel = Cancel::new();
        *self = Self::Waiting {
            address: None,
            cancel: cancel.clone(),
        };
        Some(cancel)
    }

    /// Notes that no sign-in can be started, in these words.
    pub(crate) fn fail(&mut self, text: impl Into<String>) {
        if self.can_start() {
            *self = Self::Failed(text.into());
        }
    }

    /// The user cancelled the sign-in that is waiting for the browser.
    pub(crate) fn cancel(&mut self) {
        if let Self::Waiting { cancel, .. } = self {
            cancel.cancel();
            *self = Self::Stopping;
        }
    }

    /// The address of Discord's page, while the browser is being waited for.
    pub(crate) fn address(&self) -> Option<&str> {
        match self {
            Self::Waiting { address, .. } => address.as_deref(),
            _ => None,
        }
    }

    /// Takes in what the running sign-in reported.
    pub(crate) fn progress(&mut self, progress: Progress) -> Next {
        match progress {
            Progress::Address(found) => {
                if let Self::Waiting { address, .. } = self {
                    *address = Some(found);
                }
                Next::Nothing
            }
            Progress::Returned => {
                if matches!(self, Self::Waiting { .. }) {
                    *self = Self::Working;
                }
                Next::Nothing
            }
            Progress::Finished(Ok(account)) => {
                if matches!(self, Self::Waiting { .. } | Self::Working) {
                    *self = Self::SignedIn;
                    Next::SignIn(Box::new(account))
                } else {
                    // Cancelled while the answer was on its way, or a stray
                    // message: either way nobody is waiting for this account.
                    if matches!(self, Self::Stopping) {
                        *self = Self::Idle;
                    }
                    Next::Revoke(account.revocable)
                }
            }
            Progress::Finished(Err(stop)) => {
                if self.is_busy() {
                    *self = match stop {
                        Stop::Failed(text) if !matches!(self, Self::Stopping) => Self::Failed(text),
                        Stop::Cancelled | Stop::Failed(_) => Self::Idle,
                    };
                }
                Next::Nothing
            }
            Progress::Ended => {
                if matches!(self, Self::Stopping) {
                    *self = Self::Idle;
                } else if self.is_busy() {
                    *self = Self::Failed("The sign-in stopped without an answer.".to_owned());
                }
                Next::Nothing
            }
        }
    }

    /// The user signed out. `false` if they were not signed in.
    pub(crate) fn sign_out(&mut self) -> bool {
        let was = self.is_signed_in();
        if was {
            *self = Self::Idle;
        }
        was
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn id(number: u64) -> Snowflake {
        Snowflake::new(number).unwrap()
    }

    fn user() -> User {
        User {
            id: id(42),
            username: "ada".to_owned(),
            global_name: Some("Ada".to_owned()),
            avatar: None,
            bot: false,
        }
    }

    fn guild(number: u64) -> Guild {
        Guild {
            id: id(number),
            name: format!("Server {number}"),
            icon: None,
            channels: Vec::new(),
        }
    }

    fn account() -> Account {
        Account {
            user: user(),
            guilds: vec![guild(7)],
            revocable: Token::new("the-refresh-secret"),
        }
    }

    fn tokens(refresh: Option<&str>) -> Tokens {
        Tokens {
            access: Token::new("the-access-secret"),
            refresh: refresh.map(Token::new),
            expires_in: Duration::from_hours(168),
        }
    }

    /// A listener that answers with what it was given, and notes what it was asked.
    struct FakeListener {
        outcome: Mutex<Option<Result<Token, WaitError>>>,
        asked: Mutex<Vec<(Duration, bool)>>,
        port: u16,
    }

    impl FakeListener {
        fn new(outcome: Result<Token, WaitError>) -> Self {
            Self {
                outcome: Mutex::new(Some(outcome)),
                asked: Mutex::new(Vec::new()),
                port: oauth::REDIRECT_PORTS[0],
            }
        }
    }

    impl Listener for FakeListener {
        fn port(&self) -> u16 {
            self.port
        }

        fn wait(
            &self,
            _login: &Login,
            timeout: Duration,
            cancel: &Cancel,
        ) -> Result<Token, WaitError> {
            self.asked
                .lock()
                .unwrap()
                .push((timeout, cancel.is_cancelled()));
            self.outcome.lock().unwrap().take().expect("asked once")
        }
    }

    type AccountAnswer = Result<(User, Vec<Guild>), SignInError>;

    /// Discord, as scripted.
    struct FakeDiscord {
        exchange: Mutex<Option<Result<Tokens, SignInError>>>,
        account: Mutex<Option<AccountAnswer>>,
        calls: Mutex<Vec<String>>,
        revoke_fails: bool,
    }

    impl FakeDiscord {
        fn new(exchange: Result<Tokens, SignInError>, account: AccountAnswer) -> Self {
            Self {
                exchange: Mutex::new(Some(exchange)),
                account: Mutex::new(Some(account)),
                calls: Mutex::new(Vec::new()),
                revoke_fails: false,
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn assert_untouched(&self) {
            assert_eq!(
                self.calls(),
                Vec::<String>::new(),
                "Discord was asked something"
            );
        }
    }

    impl Discord for FakeDiscord {
        fn exchange(&self, _login: &Login, code: &Token) -> Result<Tokens, SignInError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("exchange {}", code.expose()));
            self.exchange.lock().unwrap().take().expect("asked once")
        }

        fn account(&self, access: &Token) -> Result<(User, Vec<Guild>), SignInError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("account {}", access.expose()));
            self.account.lock().unwrap().take().expect("asked once")
        }

        fn revoke(&self, _client: Snowflake, token: &Token) -> Result<(), SignInError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("revoke {}", token.expose()));
            if self.revoke_fails {
                Err(HttpError::Network("connection reset".to_owned()).into())
            } else {
                Ok(())
            }
        }
    }

    struct Run {
        result: Result<Account, Stop>,
        said: Vec<String>,
        opened: Vec<String>,
        listener: FakeListener,
        discord: FakeDiscord,
    }

    fn run(listener: FakeListener, discord: FakeDiscord, cancel: &Cancel) -> Run {
        let mut said = Vec::new();
        let mut opened = Vec::new();
        let result = Flow {
            client: id(1_234),
            listener: &listener,
            discord: &discord,
            cancel,
            timeout: Duration::from_secs(9),
        }
        .run(
            [7; 48],
            |address| opened.push(address.to_owned()),
            |progress| {
                said.push(match progress {
                    Progress::Address(_) => "address".to_owned(),
                    Progress::Returned => "returned".to_owned(),
                    other => format!("{other:?}"),
                });
            },
        );
        Run {
            result,
            said,
            opened,
            listener,
            discord,
        }
    }

    fn happy(refresh: Option<&str>) -> Run {
        run(
            FakeListener::new(Ok(Token::new("the-code"))),
            FakeDiscord::new(Ok(tokens(refresh)), Ok((user(), vec![guild(7), guild(8)]))),
            &Cancel::new(),
        )
    }

    // The flow.

    #[test]
    fn a_sign_in_goes_through_the_steps_in_order() {
        let run = happy(Some("the-refresh-secret"));
        let account = run.result.unwrap();
        assert_eq!(account.user.display_name(), "Ada");
        assert_eq!(account.guilds.len(), 2);
        assert_eq!(run.said, ["address", "returned"]);
        assert_eq!(
            run.discord.calls(),
            ["exchange the-code", "account the-access-secret"]
        );
    }

    #[test]
    fn the_browser_is_sent_to_discord_with_the_listeners_port() {
        let run = happy(None);
        let [address] = run.opened.as_slice() else {
            panic!("expected one address: {:?}", run.opened);
        };
        assert!(address.starts_with("https://discord.com/oauth2/authorize?"));
        assert!(address.contains("client_id=1234"));
        let port = run.listener.port;
        assert!(
            address.contains(&format!("127.0.0.1%3A{port}")),
            "the redirect is on port {port}: {address}"
        );
    }

    #[test]
    fn the_timeout_and_the_cancel_request_reach_the_listener() {
        let cancel = Cancel::new();
        cancel.cancel();
        let run = run(
            FakeListener::new(Err(WaitError::Cancelled)),
            FakeDiscord::new(
                Err(HttpError::TooLarge.into()),
                Err(HttpError::TooLarge.into()),
            ),
            &cancel,
        );
        assert_eq!(
            *run.listener.asked.lock().unwrap(),
            [(Duration::from_secs(9), true)]
        );
    }

    #[test]
    fn the_refresh_token_is_the_one_kept_to_end_the_grant() {
        let with = happy(Some("the-refresh-secret")).result.unwrap();
        assert_eq!(with.revocable.expose(), "the-refresh-secret");
        let without = happy(None).result.unwrap();
        assert_eq!(without.revocable.expose(), "the-access-secret");
    }

    #[test]
    fn the_account_never_prints_a_token() {
        let text = format!("{:?} {:#?}", account(), Progress::Finished(Ok(account())));
        assert!(!text.contains("the-refresh-secret"), "{text}");
    }

    #[test]
    fn cancelling_while_waiting_is_not_a_failure() {
        let run = run(
            FakeListener::new(Err(WaitError::Cancelled)),
            FakeDiscord::new(
                Err(HttpError::TooLarge.into()),
                Err(HttpError::TooLarge.into()),
            ),
            &Cancel::new(),
        );
        assert_eq!(run.result.unwrap_err(), Stop::Cancelled);
        // Discord was never asked anything.
        run.discord.assert_untouched();
        assert_eq!(run.said, ["address"]);
    }

    #[test]
    fn a_browser_that_never_comes_back_says_so() {
        let run = run(
            FakeListener::new(Err(WaitError::TimedOut)),
            FakeDiscord::new(
                Err(HttpError::TooLarge.into()),
                Err(HttpError::TooLarge.into()),
            ),
            &Cancel::new(),
        );
        let Err(Stop::Failed(text)) = run.result else {
            panic!("expected a failure");
        };
        assert!(text.contains("five minutes"), "{text}");
        run.discord.assert_untouched();
    }

    #[test]
    fn saying_no_on_discords_page_is_reported_as_such() {
        let run = run(
            FakeListener::new(Err(WaitError::Refused(CallbackError::Refused(
                "access_denied".to_owned(),
            )))),
            FakeDiscord::new(
                Err(HttpError::TooLarge.into()),
                Err(HttpError::TooLarge.into()),
            ),
            &Cancel::new(),
        );
        let Err(Stop::Failed(text)) = run.result else {
            panic!("expected a failure");
        };
        assert!(text.contains("access_denied"), "{text}");
        assert!(text.contains("Nothing was changed"), "{text}");
    }

    #[test]
    fn an_answer_that_is_not_discords_is_not_trusted() {
        for error in [
            CallbackError::WrongState,
            CallbackError::WrongIssuer,
            CallbackError::NoCode,
        ] {
            let run = run(
                FakeListener::new(Err(WaitError::Refused(error))),
                FakeDiscord::new(
                    Err(HttpError::TooLarge.into()),
                    Err(HttpError::TooLarge.into()),
                ),
                &Cancel::new(),
            );
            assert!(matches!(run.result, Err(Stop::Failed(_))));
            run.discord.assert_untouched();
        }
    }

    #[test]
    fn a_listener_that_fails_is_reported() {
        let run = run(
            FakeListener::new(Err(WaitError::Io("broken pipe".to_owned()))),
            FakeDiscord::new(
                Err(HttpError::TooLarge.into()),
                Err(HttpError::TooLarge.into()),
            ),
            &Cancel::new(),
        );
        let Err(Stop::Failed(text)) = run.result else {
            panic!("expected a failure");
        };
        assert!(text.contains("broken pipe"), "{text}");
    }

    #[test]
    fn a_refused_code_ends_the_sign_in_before_the_account_is_asked() {
        let run = run(
            FakeListener::new(Ok(Token::new("the-code"))),
            FakeDiscord::new(
                Err(oauth::TokenError::Refused("invalid_grant".to_owned()).into()),
                Err(HttpError::TooLarge.into()),
            ),
            &Cancel::new(),
        );
        let Err(Stop::Failed(text)) = run.result else {
            panic!("expected a failure");
        };
        assert!(text.contains("invalid_grant"), "{text}");
        assert_eq!(run.discord.calls(), ["exchange the-code"]);
        assert_eq!(run.said, ["address", "returned"]);
    }

    #[test]
    fn a_failed_account_request_is_a_failed_sign_in() {
        let run = run(
            FakeListener::new(Ok(Token::new("the-code"))),
            FakeDiscord::new(Ok(tokens(None)), Err(RestError::Unauthorized.into())),
            &Cancel::new(),
        );
        assert!(matches!(run.result, Err(Stop::Failed(_))));
    }

    #[test]
    fn network_problems_are_put_in_plain_words_without_the_detail() {
        let Stop::Failed(text) = Stop::asking(&SignInError::Http(HttpError::Network(
            "tls handshake eof".to_owned(),
        ))) else {
            panic!("expected a failure");
        };
        assert!(text.contains("could not reach Discord"), "{text}");
        assert!(!text.contains("handshake"), "{text}");
    }

    #[test]
    fn a_rate_limit_says_how_long_to_wait() {
        let Stop::Failed(text) =
            Stop::asking(&RestError::RateLimited(Duration::from_secs(12)).into())
        else {
            panic!("expected a failure");
        };
        assert!(text.contains("12 seconds"), "{text}");
        let Stop::Failed(text) = Stop::asking(&RestError::RateLimited(Duration::ZERO).into())
        else {
            panic!("expected a failure");
        };
        assert!(text.contains("1 seconds"), "{text}");
    }

    #[test]
    fn a_server_error_asks_to_try_later() {
        let Stop::Failed(text) = Stop::asking(&RestError::Server(503).into()) else {
            panic!("expected a failure");
        };
        assert!(text.contains("503") && text.contains("later"), "{text}");
    }

    #[test]
    fn signing_out_asks_discord_to_end_the_grant_behind_the_token() {
        let discord = FakeDiscord::new(
            Err(HttpError::TooLarge.into()),
            Err(HttpError::TooLarge.into()),
        );
        assert_eq!(
            revoke_with(&discord, id(1_234), &Token::new("the-refresh-secret")),
            Ok(())
        );
        assert_eq!(discord.calls(), ["revoke the-refresh-secret"]);
    }

    #[test]
    fn a_grant_that_cannot_be_ended_is_reported_in_words_without_the_detail() {
        let mut discord = FakeDiscord::new(
            Err(HttpError::TooLarge.into()),
            Err(HttpError::TooLarge.into()),
        );
        discord.revoke_fails = true;
        let result = revoke_with(&discord, id(1_234), &Token::new("the-refresh-secret"));
        assert_eq!(result, Err(REVOKE_FAILED.to_owned()));
        assert!(!REVOKE_FAILED.contains("connection reset"));
        assert!(REVOKE_FAILED.contains("Authorized Apps"));
    }

    // The state.

    #[test]
    fn a_sign_in_can_start_from_rest_and_from_a_failure_only() {
        let mut state = SignIn::default();
        assert!(state.can_start());
        assert!(state.begin().is_some());
        assert!(state.is_busy());
        assert!(state.begin().is_none(), "one at a time");

        let mut state = SignIn::Failed("no".to_owned());
        assert!(state.begin().is_some());

        for mut state in [SignIn::Working, SignIn::Stopping, SignIn::SignedIn] {
            assert!(state.begin().is_none());
        }
    }

    #[test]
    fn the_address_shows_only_while_waiting() {
        let mut state = SignIn::default();
        assert_eq!(state.address(), None);
        state.begin().unwrap();
        assert_eq!(state.address(), None, "not known yet");
        let _ = state.progress(Progress::Address("https://example.test/".to_owned()));
        assert_eq!(state.address(), Some("https://example.test/"));
        let _ = state.progress(Progress::Returned);
        assert_eq!(state.address(), None);
    }

    #[test]
    fn a_complete_sign_in_ends_signed_in_with_the_account() {
        let mut state = SignIn::default();
        state.begin().unwrap();
        let _ = state.progress(Progress::Address("a".to_owned()));
        assert!(matches!(state.progress(Progress::Returned), Next::Nothing));
        assert!(matches!(state, SignIn::Working));
        let Next::SignIn(account) = state.progress(Progress::Finished(Ok(account()))) else {
            panic!("expected the account");
        };
        assert_eq!(account.user.id, id(42));
        assert!(state.is_signed_in());
        assert!(!state.is_busy());
        // The stream's end changes nothing.
        let _ = state.progress(Progress::Ended);
        assert!(state.is_signed_in());
    }

    #[test]
    fn cancelling_asks_the_thread_to_stop_and_ends_quietly() {
        let mut state = SignIn::default();
        let cancel = state.begin().unwrap();
        state.cancel();
        assert!(cancel.is_cancelled());
        assert!(matches!(state, SignIn::Stopping));
        assert!(state.begin().is_none(), "not until the thread is done");

        let _ = state.progress(Progress::Finished(Err(Stop::Cancelled)));
        assert!(matches!(state, SignIn::Idle));
    }

    #[test]
    fn cancelling_does_nothing_unless_waiting_for_the_browser() {
        for mut state in [
            SignIn::Idle,
            SignIn::Working,
            SignIn::SignedIn,
            SignIn::Failed("x".to_owned()),
        ] {
            state.cancel();
            assert!(!matches!(state, SignIn::Stopping));
        }
    }

    #[test]
    fn a_grant_that_arrives_after_cancelling_is_ended_not_used() {
        let mut state = SignIn::default();
        state.begin().unwrap();
        state.cancel();
        let Next::Revoke(token) = state.progress(Progress::Finished(Ok(account()))) else {
            panic!("expected the grant to be revoked");
        };
        assert_eq!(token.expose(), "the-refresh-secret");
        assert!(matches!(state, SignIn::Idle));
    }

    #[test]
    fn an_account_nobody_asked_for_is_ended_too() {
        for mut state in [
            SignIn::Idle,
            SignIn::SignedIn,
            SignIn::Failed("x".to_owned()),
        ] {
            let was_signed_in = state.is_signed_in();
            assert!(matches!(
                state.progress(Progress::Finished(Ok(account()))),
                Next::Revoke(_)
            ));
            assert_eq!(state.is_signed_in(), was_signed_in, "state is not touched");
        }
    }

    #[test]
    fn a_failure_is_shown_and_can_be_retried() {
        let mut state = SignIn::default();
        state.begin().unwrap();
        let _ = state.progress(Progress::Finished(Err(Stop::Failed("because".to_owned()))));
        assert!(matches!(&state, SignIn::Failed(text) if text == "because"));
        assert!(state.can_start());
    }

    #[test]
    fn a_failure_after_cancelling_is_not_shown() {
        let mut state = SignIn::default();
        state.begin().unwrap();
        state.cancel();
        let _ = state.progress(Progress::Finished(Err(Stop::Failed("late".to_owned()))));
        assert!(matches!(state, SignIn::Idle));
    }

    #[test]
    fn a_stray_failure_does_not_undo_a_sign_in() {
        let mut state = SignIn::SignedIn;
        let _ = state.progress(Progress::Finished(Err(Stop::Failed("late".to_owned()))));
        let _ = state.progress(Progress::Address("a".to_owned()));
        let _ = state.progress(Progress::Returned);
        assert!(state.is_signed_in());
    }

    #[test]
    fn a_thread_that_dies_leaves_a_failure_not_a_spinner() {
        for mut state in [
            SignIn::Working,
            SignIn::Waiting {
                address: None,
                cancel: Cancel::new(),
            },
        ] {
            let _ = state.progress(Progress::Ended);
            assert!(matches!(state, SignIn::Failed(_)), "{state:?}");
        }
        let mut stopping = SignIn::Stopping;
        let _ = stopping.progress(Progress::Ended);
        assert!(matches!(stopping, SignIn::Idle));
        let mut idle = SignIn::Idle;
        let _ = idle.progress(Progress::Ended);
        assert!(matches!(idle, SignIn::Idle));
    }

    #[test]
    fn failing_to_start_is_only_shown_when_nothing_is_going_on() {
        let mut state = SignIn::default();
        state.fail("not registered");
        assert!(matches!(&state, SignIn::Failed(text) if text == "not registered"));
        let mut busy = SignIn::Working;
        busy.fail("not registered");
        assert!(matches!(busy, SignIn::Working));
        let mut signed = SignIn::SignedIn;
        signed.fail("not registered");
        assert!(signed.is_signed_in());
    }

    #[test]
    fn signing_out_needs_a_sign_in() {
        let mut state = SignIn::SignedIn;
        assert!(state.sign_out());
        assert!(matches!(state, SignIn::Idle));
        assert!(!state.sign_out());
        let mut failed = SignIn::Failed("x".to_owned());
        assert!(!failed.sign_out());
        assert!(matches!(failed, SignIn::Failed(_)), "left alone");
    }
}
