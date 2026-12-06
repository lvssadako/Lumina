//! Signing in with Discord's official tier, from the window's side.
//!
//! [`lumina_discord::oauth`] holds the rules and [`lumina_net`] the network;
//! this module is what sits between them and the window:
//!
//! - [`Flow`], the order of the steps: open Discord's page, wait for the
//!   browser to come back, trade the code for tokens, ask who the user is; or,
//!   for a user who stayed signed in, trade the token kept by the last run for
//!   new ones. The network is behind two small traits ([`Listener`],
//!   [`Discord`]), so the order, and what happens when a step fails, are tested
//!   with fakes.
//! - [`start`], which runs a [`Flow`] on a thread of its own and reports back
//!   as a stream of [`Progress`], so the window never waits on the network or on
//!   the credential store. The tokens Discord grants are given to the
//!   [`Keeper`] on that thread, the moment they arrive, and never reach the
//!   window.
//! - [`SignIn`], what the window knows about it and may do next.
//! - [`Stop`], the words for why a sign-in did not happen.
//!
//! Nothing here keeps a credential longer than it has to: the access token is
//! used for the account request and dropped; the one token that can end the
//! grant is handed to the caller in the [`Account`], and the refresh token goes
//! to the credential store only if the user asked to stay signed in.

use std::future::Future;
use std::thread;
use std::time::Duration;

use iced::futures::{Stream, StreamExt as _, channel::mpsc, stream};
use lumina_discord::connection::Cancel;
use lumina_discord::oauth::{self, CallbackError, Login, TokenError, Tokens};
use lumina_discord::rest::RestError;
use lumina_discord::{Guild, Snowflake, Token, User};
use lumina_net::{CallbackServer, HttpError, HttpsClient, SignInError, WaitError};

use crate::blocking::in_thread;
use crate::keep::Keeper;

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

    /// Trades the refresh token kept by an earlier run for new tokens.
    fn refresh(&self, client: Snowflake, refresh: &Token) -> Result<Tokens, SignInError>;

    /// Who the user is and which servers they are in.
    fn account(&self, access: &Token) -> Result<(User, Vec<Guild>), SignInError>;

    /// Ends the grant behind `token`.
    fn revoke(&self, client: Snowflake, token: &Token) -> Result<(), SignInError>;
}

impl Discord for HttpsClient {
    fn exchange(&self, login: &Login, code: &Token) -> Result<Tokens, SignInError> {
        Self::exchange(self, login, code)
    }

    fn refresh(&self, client: Snowflake, refresh: &Token) -> Result<Tokens, SignInError> {
        Self::refresh(self, client, refresh)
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
    /// A sign-in was to be restored and none is kept. Not a problem either.
    NothingSaved,
    /// The kept sign-in is no longer good: it expired, or the user removed
    /// Lumina in Discord. Whatever was kept is gone.
    Expired,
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

    /// Why a kept sign-in could not be restored. Only Discord saying no ends
    /// it; a network problem leaves it for the next try.
    fn restoring(error: &SignInError) -> Self {
        match error {
            SignInError::Token(TokenError::Refused(_))
            | SignInError::Rest(RestError::Unauthorized | RestError::Refused(400 | 401 | 403)) => {
                Self::Expired
            }
            other => match Self::asking(other) {
                Self::Failed(text) => Self::Failed(format!(
                    "{text} Your saved sign-in is kept, so you can try again."
                )),
                stop => stop,
            },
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
    /// Discord granted this refresh token. Meant for the thread's [`Keeper`]
    /// and turned into [`Progress::NotKept`] or nothing before it goes further.
    Granted(Token),
    /// The sign-in worked but could not be kept for next time, in these words.
    NotKept(String),
    /// It is over.
    Finished(Result<Account, Stop>),
    /// The stream ended. Always the last item: if the sign-in is still shown as
    /// running when it arrives, its thread died without saying why.
    Ended,
}

/// The order of the steps, with the pieces they use.
pub(crate) struct Flow<'a, D> {
    pub client: Snowflake,
    pub discord: &'a D,
    pub cancel: &'a Cancel,
    pub timeout: Duration,
}

impl<D: Discord> Flow<'_, D> {
    /// Runs the sign-in. `random` must come from the operating system's random
    /// source. `open` is given the address to show the user, `say` is told how
    /// far it got.
    pub(crate) fn run<L: Listener>(
        &self,
        listener: &L,
        random: [u8; 48],
        open: impl FnOnce(&str),
        mut say: impl FnMut(Progress),
    ) -> Result<Account, Stop> {
        let login = Login::new(self.client, listener.port(), random)
            .map_err(|error| Stop::failed(format!("The sign-in could not start: {error}.")))?;
        let address = login.url();
        say(Progress::Address(address.clone()));
        open(&address);

        let code = listener
            .wait(&login, self.timeout, self.cancel)
            .map_err(Stop::waiting)?;
        say(Progress::Returned);

        let tokens = self
            .discord
            .exchange(&login, &code)
            .map_err(|error| Stop::asking(&error))?;
        self.finish(tokens, &mut say)
    }

    /// Signs in again with the refresh token `saved`, which Discord accepts
    /// once: the tokens it gives back are reported at once, before anything
    /// else is asked of them.
    pub(crate) fn restore(
        &self,
        saved: &Token,
        mut say: impl FnMut(Progress),
    ) -> Result<Account, Stop> {
        let tokens = self
            .discord
            .refresh(self.client, saved)
            .map_err(|error| Stop::restoring(&error))?;
        self.finish(tokens, &mut say)
    }

    /// The last step of both: reports the refresh token and asks who the user
    /// is.
    fn finish(&self, tokens: Tokens, say: &mut impl FnMut(Progress)) -> Result<Account, Stop> {
        // Before the account is asked for: if that fails the refresh token must
        // not be lost, for the one it replaces is no longer good.
        if let Some(refresh) = &tokens.refresh {
            say(Progress::Granted(refresh.clone()));
        }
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

/// `say`, but for the tokens Discord grants, which are given to `keeper` and
/// go no further: the window learns only whether they could be kept.
fn handing_tokens_to<'a>(
    keeper: &'a Keeper,
    mut say: impl FnMut(Progress) + 'a,
) -> impl FnMut(Progress) + 'a {
    move |progress| match progress {
        Progress::Granted(token) => {
            if let Some(words) = keeper.granted(&token) {
                say(Progress::NotKept(words));
            }
        }
        other => say(other),
    }
}

/// Restores the sign-in kept by an earlier run: reads it, trades it for new
/// tokens and asks who the user is. A kept sign-in that Discord no longer
/// accepts is removed.
pub(crate) fn restore_saved<D: Discord>(
    flow: &Flow<'_, D>,
    keeper: &Keeper,
    say: impl FnMut(Progress),
) -> Result<Account, Stop> {
    let saved = match keeper.saved() {
        Ok(Some(token)) => token,
        Ok(None) => return Err(Stop::NothingSaved),
        Err(words) => return Err(Stop::Failed(words)),
    };
    let result = flow.restore(&saved, handing_tokens_to(keeper, say));
    if matches!(result, Err(Stop::Expired)) {
        // Nothing more to do if that fails too: the dead token is overwritten
        // by the next sign-in, and the store said why in the log.
        let _ = keeper.forget();
    }
    result
}

/// Opens `address` in the user's browser. If that is not possible the address
/// is on screen anyway, so the failure is only logged (without the address,
/// which holds the sign-in's `state`, or is a link from somebody's message).
pub(crate) fn open_in_browser(address: &str) {
    if let Err(error) = open::that_detached(address) {
        tracing::warn!(%error, "could not open the browser");
    }
}

/// How a sign-in begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum How {
    /// Through Discord's page in the browser.
    InBrowser,
    /// With the token an earlier run kept.
    FromSaved,
}

/// Starts a sign-in as `client` on a thread of its own and reports on it.
///
/// Nothing happens until the stream is polled, and the last item is always
/// [`Progress::Ended`].
pub(crate) fn start(
    client: Snowflake,
    cancel: Cancel,
    how: How,
    keeper: Keeper,
) -> impl Stream<Item = Progress> + Send {
    stream::once(async move { run_in_thread(client, cancel, how, keeper) })
        .flatten()
        .chain(stream::once(async { Progress::Ended }))
}

fn run_in_thread(
    client: Snowflake,
    cancel: Cancel,
    how: How,
    keeper: Keeper,
) -> impl Stream<Item = Progress> + Send {
    let (sender, receiver) = mpsc::unbounded();
    let early = sender.clone();
    let spawned = thread::Builder::new()
        .name("lumina-sign-in".to_owned())
        .spawn(move || {
            let result = run_for_real(client, &cancel, how, &keeper, |progress| {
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
    how: How,
    keeper: &Keeper,
    say: impl FnMut(Progress),
) -> Result<Account, Stop> {
    let discord = HttpsClient::new();
    let flow = Flow {
        client,
        discord: &discord,
        cancel,
        timeout: TIMEOUT,
    };
    match how {
        How::InBrowser => {
            let listener = CallbackServer::bind()
                .map_err(|error| Stop::failed(format!("The sign-in could not start: {error}.")))?;
            let random = lumina_net::random_bytes::<48>().map_err(|error| {
                Stop::failed(format!(
                    "The sign-in could not start, no secure random numbers: {error}."
                ))
            })?;
            flow.run(
                &listener,
                random,
                open_in_browser,
                handing_tokens_to(keeper, say),
            )
        }
        How::FromSaved => restore_saved(&flow, keeper, say),
    }
}

/// Signs out: removes the kept sign-in and tells Discord to end the grant behind
/// `token`, off the interface thread. `Err` has words for the user.
pub(crate) fn sign_out(
    client: Snowflake,
    token: Token,
    keeper: Keeper,
) -> impl Future<Output = Result<(), String>> {
    let work = in_thread("lumina-sign-out", move || {
        sign_out_with(&HttpsClient::new(), &keeper, client, &token)
    });
    async move { work.await.unwrap_or_else(|| Err(REVOKE_FAILED.to_owned())) }
}

/// Removes the kept sign-in, off the interface thread. `Err` has words for the
/// user.
pub(crate) fn forget_saved(keeper: Keeper) -> impl Future<Output = Result<(), String>> {
    let work = in_thread("lumina-forget", move || keeper.forget());
    async move {
        work.await.unwrap_or_else(|| {
            Err("Lumina could not remove the saved sign-in from the credential store.".to_owned())
        })
    }
}

/// The local copy goes first: it is Lumina's to remove whatever Discord says.
fn sign_out_with(
    discord: &impl Discord,
    keeper: &Keeper,
    client: Snowflake,
    token: &Token,
) -> Result<(), String> {
    let forgotten = keeper.forget();
    let revoked = revoke_with(discord, client, token);
    match (forgotten, revoked) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(words), Ok(())) | (Ok(()), Err(words)) => Err(words),
        (Err(local), Err(remote)) => Err(format!("{local} {remote}")),
    }
}

fn revoke_with(discord: &impl Discord, client: Snowflake, token: &Token) -> Result<(), String> {
    discord.revoke(client, token).map_err(|error| {
        tracing::warn!(%error, "could not revoke the sign-in");
        REVOKE_FAILED.to_owned()
    })
}

/// What the user is told when the kept sign-in is no longer good.
pub(crate) const EXPIRED: &str = "Your saved sign-in is no longer valid: it may have expired, \
     or you removed Lumina in Discord. Sign in again.";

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
    /// The sign-in kept by the last run is being restored.
    Restoring,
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
        matches!(
            self,
            Self::Waiting { .. } | Self::Working | Self::Restoring | Self::Stopping
        )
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

    /// Notes that the sign-in kept by the last run is being restored. `false`
    /// if one cannot start now.
    pub(crate) fn begin_restore(&mut self) -> bool {
        let can = self.can_start();
        if can {
            *self = Self::Restoring;
        }
        can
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
                if matches!(self, Self::Waiting { .. } | Self::Working | Self::Restoring) {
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
                        Stop::Expired if !matches!(self, Self::Stopping) => {
                            Self::Failed(EXPIRED.to_owned())
                        }
                        Stop::Cancelled | Stop::NothingSaved | Stop::Failed(_) | Stop::Expired => {
                            Self::Idle
                        }
                    };
                }
                Next::Nothing
            }
            // The keeper's business, not the state's.
            Progress::Granted(_) | Progress::NotKept(_) => Next::Nothing,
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
    use std::sync::{Arc, Mutex};

    use lumina_discord::{Access, CredentialStore, StoreError};

    use super::*;
    use crate::keep::{Vault, tests::Flaky};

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
            threads: Vec::new(),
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
        refresh: Mutex<Option<Result<Tokens, SignInError>>>,
        account: Mutex<Option<AccountAnswer>>,
        calls: Mutex<Vec<String>>,
        revoke_fails: bool,
    }

    impl FakeDiscord {
        fn new(exchange: Result<Tokens, SignInError>, account: AccountAnswer) -> Self {
            Self {
                exchange: Mutex::new(Some(exchange)),
                refresh: Mutex::new(None),
                account: Mutex::new(Some(account)),
                calls: Mutex::new(Vec::new()),
                revoke_fails: false,
            }
        }

        /// Discord answers a refresh with `answer`.
        fn refreshing(self, answer: Result<Tokens, SignInError>) -> Self {
            *self.refresh.lock().unwrap() = Some(answer);
            self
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

        fn refresh(&self, _client: Snowflake, refresh: &Token) -> Result<Tokens, SignInError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("refresh {}", refresh.expose()));
            self.refresh.lock().unwrap().take().expect("asked once")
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
            discord: &discord,
            cancel,
            timeout: Duration::from_secs(9),
        }
        .run(
            &listener,
            [7; 48],
            |address| opened.push(address.to_owned()),
            |progress| {
                said.push(match progress {
                    Progress::Address(_) => "address".to_owned(),
                    Progress::Returned => "returned".to_owned(),
                    Progress::Granted(token) => format!("granted {}", token.expose()),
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
        // The refresh token is reported before the account is asked for.
        assert_eq!(
            run.said,
            ["address", "returned", "granted the-refresh-secret"]
        );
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

    // Staying signed in.

    fn vault(store: &Arc<Flaky>) -> Vault {
        Arc::clone(store) as Vault
    }

    fn keeper(store: &Arc<Flaky>) -> Keeper {
        Keeper::new(Some(vault(store)), true)
    }

    fn kept(store: &Flaky) -> Option<String> {
        store
            .load(Access::Official)
            .unwrap()
            .map(|token| token.expose().to_owned())
    }

    fn tokens_for(access: &str, refresh: &str) -> Tokens {
        Tokens {
            access: Token::new(access),
            refresh: Some(Token::new(refresh)),
            expires_in: Duration::from_hours(168),
        }
    }

    /// Restores with what `discord` says, as the thread does, and notes what the
    /// window would hear.
    fn restoring(
        store: &Arc<Flaky>,
        discord: &FakeDiscord,
    ) -> (Result<Account, Stop>, Vec<String>) {
        let mut heard = Vec::new();
        let cancel = Cancel::new();
        let flow = Flow {
            client: id(1_234),
            discord,
            cancel: &cancel,
            timeout: TIMEOUT,
        };
        let result = restore_saved(&flow, &keeper(store), |progress| {
            heard.push(match progress {
                Progress::NotKept(words) => format!("not kept: {words}"),
                other => format!("{other:?}"),
            });
        });
        (result, heard)
    }

    fn saved_in(store: &Flaky, token: &str) {
        store.save(Access::Official, &Token::new(token)).unwrap();
    }

    fn discord_for_restore(refresh: Result<Tokens, SignInError>) -> FakeDiscord {
        FakeDiscord::new(
            Err(HttpError::TooLarge.into()),
            Ok((user(), vec![guild(7)])),
        )
        .refreshing(refresh)
    }

    #[test]
    fn a_kept_sign_in_is_restored_and_replaced_by_the_new_token_before_anything_else() {
        let store = Arc::new(Flaky::default());
        saved_in(&store, "the-old-refresh");
        let discord = discord_for_restore(Ok(tokens_for("new-access", "the-new-refresh")));
        let (result, heard) = restoring(&store, &discord);

        let account = result.unwrap();
        assert_eq!(account.user.display_name(), "Ada");
        assert_eq!(account.revocable.expose(), "the-new-refresh");
        assert_eq!(
            discord.calls(),
            ["refresh the-old-refresh", "account new-access"]
        );
        assert_eq!(kept(&store).as_deref(), Some("the-new-refresh"));
        assert!(heard.is_empty(), "the window hears nothing: {heard:?}");
    }

    #[test]
    fn the_new_token_is_kept_even_if_the_account_cannot_be_asked_for() {
        let store = Arc::new(Flaky::default());
        saved_in(&store, "the-old-refresh");
        let discord = FakeDiscord::new(
            Err(HttpError::TooLarge.into()),
            Err(HttpError::Network("down".to_owned()).into()),
        )
        .refreshing(Ok(tokens_for("new-access", "the-new-refresh")));
        let (result, _) = restoring(&store, &discord);
        assert!(matches!(result, Err(Stop::Failed(_))));
        // The old token is spent; losing the new one would mean signing in
        // again for nothing.
        assert_eq!(kept(&store).as_deref(), Some("the-new-refresh"));
    }

    #[test]
    fn with_nothing_kept_nothing_is_asked_of_discord() {
        let store = Arc::new(Flaky::default());
        let discord = discord_for_restore(Err(HttpError::TooLarge.into()));
        let (result, _) = restoring(&store, &discord);
        assert_eq!(result.unwrap_err(), Stop::NothingSaved);
        discord.assert_untouched();
    }

    #[test]
    fn a_sign_in_discord_no_longer_accepts_is_forgotten() {
        for refusal in [
            SignInError::Token(TokenError::Refused("invalid_grant".to_owned())),
            SignInError::Rest(RestError::Refused(400)),
            SignInError::Rest(RestError::Refused(401)),
            SignInError::Rest(RestError::Unauthorized),
        ] {
            let store = Arc::new(Flaky::default());
            saved_in(&store, "the-old-refresh");
            let discord = discord_for_restore(Err(refusal));
            let (result, _) = restoring(&store, &discord);
            assert_eq!(result.unwrap_err(), Stop::Expired);
            assert_eq!(kept(&store), None, "the dead token is removed");
            assert_eq!(discord.calls(), ["refresh the-old-refresh"]);
        }
    }

    #[test]
    fn a_network_problem_keeps_the_sign_in_for_the_next_try() {
        for problem in [
            SignInError::Http(HttpError::Network("down".to_owned())),
            SignInError::Rest(RestError::Server(503)),
            SignInError::Rest(RestError::RateLimited(Duration::from_secs(3))),
        ] {
            let store = Arc::new(Flaky::default());
            saved_in(&store, "the-old-refresh");
            let discord = discord_for_restore(Err(problem));
            let (result, _) = restoring(&store, &discord);
            let Err(Stop::Failed(text)) = result else {
                panic!("expected a failure");
            };
            assert!(text.contains("kept"), "{text}");
            assert_eq!(kept(&store).as_deref(), Some("the-old-refresh"));
        }
    }

    #[test]
    fn a_store_that_cannot_be_read_is_a_failure_and_discord_is_not_asked() {
        let store = Arc::new(Flaky::failing(StoreError::Unavailable("no bus".to_owned())));
        let discord = discord_for_restore(Err(HttpError::TooLarge.into()));
        let (result, _) = restoring(&store, &discord);
        let Err(Stop::Failed(text)) = result else {
            panic!("expected a failure");
        };
        assert!(text.contains("no bus"), "{text}");
        discord.assert_untouched();
    }

    #[test]
    fn a_new_token_that_cannot_be_kept_is_reported_to_the_window() {
        // Reading works, writing does not.
        struct ReadOnly(Flaky);
        impl CredentialStore for ReadOnly {
            fn load(&self, access: Access) -> Result<Option<Token>, StoreError> {
                self.0.load(access)
            }
            fn save(&self, _: Access, _: &Token) -> Result<(), StoreError> {
                Err(StoreError::Refused("read only".to_owned()))
            }
            fn forget(&self, access: Access) -> Result<(), StoreError> {
                self.0.forget(access)
            }
        }
        let inner = Flaky::default();
        saved_in(&inner, "the-old-refresh");
        let keeper = Keeper::new(Some(Arc::new(ReadOnly(inner))), true);
        let discord = discord_for_restore(Ok(tokens_for("new-access", "the-new-refresh")));
        let cancel = Cancel::new();
        let flow = Flow {
            client: id(1_234),
            discord: &discord,
            cancel: &cancel,
            timeout: TIMEOUT,
        };
        let mut heard = Vec::new();
        let result = restore_saved(&flow, &keeper, |progress| heard.push(progress));
        assert!(result.is_ok(), "the user is signed in all the same");
        let [Progress::NotKept(words)] = heard.as_slice() else {
            panic!("expected one report: {heard:?}");
        };
        assert!(words.contains("read only"), "{words}");
        assert!(!words.contains("the-new-refresh"), "{words}");
    }

    #[test]
    fn granted_tokens_never_reach_the_window() {
        let store = Arc::new(Flaky::default());
        let keeper = keeper(&store);
        let mut heard = Vec::new();
        {
            let mut say = handing_tokens_to(&keeper, |progress| heard.push(progress));
            say(Progress::Address("a".to_owned()));
            say(Progress::Granted(Token::new("the-refresh-secret")));
            say(Progress::Returned);
        }
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert!(!format!("{heard:?}").contains("Granted"));
        assert_eq!(kept(&store).as_deref(), Some("the-refresh-secret"));
    }

    #[test]
    fn a_fresh_sign_in_keeps_its_token_when_asked_and_drops_the_old_one_when_not() {
        for (keep, expected) in [(true, Some("the-refresh-secret")), (false, None)] {
            let store = Arc::new(Flaky::default());
            saved_in(&store, "from-an-earlier-run");
            let keeper = Keeper::new(Some(vault(&store)), keep);
            let run = {
                let discord = FakeDiscord::new(
                    Ok(tokens(Some("the-refresh-secret"))),
                    Ok((user(), vec![guild(7)])),
                );
                let listener = FakeListener::new(Ok(Token::new("the-code")));
                let cancel = Cancel::new();
                Flow {
                    client: id(1_234),
                    discord: &discord,
                    cancel: &cancel,
                    timeout: TIMEOUT,
                }
                .run(
                    &listener,
                    [7; 48],
                    |_| {},
                    handing_tokens_to(&keeper, |_| {}),
                )
            };
            assert!(run.is_ok());
            assert_eq!(kept(&store).as_deref(), expected, "keep = {keep}");
        }
    }

    #[test]
    fn a_sign_in_without_a_refresh_token_has_nothing_to_keep() {
        let store = Arc::new(Flaky::default());
        let keeper = keeper(&store);
        let run = run(
            FakeListener::new(Ok(Token::new("the-code"))),
            FakeDiscord::new(Ok(tokens(None)), Ok((user(), vec![guild(7)]))),
            &Cancel::new(),
        );
        assert_eq!(run.said, ["address", "returned"]);
        assert_eq!(kept(&store), None);
        drop(keeper);
    }

    #[test]
    fn signing_out_forgets_the_kept_token_even_when_discord_cannot_be_reached() {
        let store = Arc::new(Flaky::default());
        saved_in(&store, "the-refresh-secret");
        let mut discord = FakeDiscord::new(
            Err(HttpError::TooLarge.into()),
            Err(HttpError::TooLarge.into()),
        );
        discord.revoke_fails = true;
        let result = sign_out_with(
            &discord,
            &keeper(&store),
            id(1_234),
            &Token::new("the-refresh-secret"),
        );
        assert_eq!(result, Err(REVOKE_FAILED.to_owned()));
        assert_eq!(kept(&store), None, "the local copy is gone");
        assert_eq!(discord.calls(), ["revoke the-refresh-secret"]);
    }

    #[test]
    fn signing_out_that_works_says_nothing() {
        let store = Arc::new(Flaky::default());
        saved_in(&store, "the-refresh-secret");
        let discord = FakeDiscord::new(
            Err(HttpError::TooLarge.into()),
            Err(HttpError::TooLarge.into()),
        );
        assert_eq!(
            sign_out_with(&discord, &keeper(&store), id(1_234), &Token::new("t")),
            Ok(())
        );
        assert_eq!(kept(&store), None);
    }

    #[test]
    fn a_store_that_cannot_forget_is_told_to_the_user_with_or_without_discord() {
        let store = Arc::new(Flaky::failing(StoreError::Refused("denied".to_owned())));
        let discord = FakeDiscord::new(
            Err(HttpError::TooLarge.into()),
            Err(HttpError::TooLarge.into()),
        );
        let words =
            sign_out_with(&discord, &keeper(&store), id(1_234), &Token::new("t")).unwrap_err();
        assert!(words.contains("denied"), "{words}");
        assert!(!words.contains(REVOKE_FAILED), "Discord did revoke it");

        let mut discord = FakeDiscord::new(
            Err(HttpError::TooLarge.into()),
            Err(HttpError::TooLarge.into()),
        );
        discord.revoke_fails = true;
        let words =
            sign_out_with(&discord, &keeper(&store), id(1_234), &Token::new("t")).unwrap_err();
        assert!(
            words.contains("denied") && words.contains(REVOKE_FAILED),
            "{words}"
        );
    }

    #[test]
    fn without_a_store_signing_out_only_asks_discord() {
        let discord = FakeDiscord::new(
            Err(HttpError::TooLarge.into()),
            Err(HttpError::TooLarge.into()),
        );
        let keeper = Keeper::new(None, true);
        assert_eq!(
            sign_out_with(&discord, &keeper, id(1_234), &Token::new("t")),
            Ok(())
        );
        assert_eq!(discord.calls(), ["revoke t"]);
    }

    #[test]
    fn only_discords_refusal_ends_a_kept_sign_in() {
        assert_eq!(
            Stop::restoring(&SignInError::Token(TokenError::Refused("x".to_owned()))),
            Stop::Expired
        );
        assert_eq!(
            Stop::restoring(&RestError::Unauthorized.into()),
            Stop::Expired
        );
        assert_eq!(
            Stop::restoring(&RestError::Refused(403).into()),
            Stop::Expired
        );
        assert!(matches!(
            Stop::restoring(&RestError::Refused(404).into()),
            Stop::Failed(_)
        ));
        assert!(matches!(
            Stop::restoring(&TokenError::Malformed.into()),
            Stop::Failed(_)
        ));
        assert!(matches!(
            Stop::restoring(&RestError::Malformed.into()),
            Stop::Failed(_)
        ));
    }

    // The state, restoring.

    #[test]
    fn restoring_can_start_from_rest_and_from_a_failure_only() {
        let mut state = SignIn::default();
        assert!(state.begin_restore());
        assert!(matches!(state, SignIn::Restoring));
        assert!(state.is_busy());
        assert!(!state.begin_restore(), "one at a time");
        assert!(state.begin().is_none());

        let mut failed = SignIn::Failed("x".to_owned());
        assert!(failed.begin_restore());
        for mut state in [SignIn::Working, SignIn::Stopping, SignIn::SignedIn] {
            assert!(!state.begin_restore());
        }
    }

    #[test]
    fn a_restored_sign_in_ends_signed_in() {
        let mut state = SignIn::Restoring;
        let Next::SignIn(account) = state.progress(Progress::Finished(Ok(account()))) else {
            panic!("expected the account");
        };
        assert_eq!(account.user.id, id(42));
        assert!(state.is_signed_in());
    }

    #[test]
    fn nothing_kept_is_not_a_failure_but_an_expired_sign_in_is_said() {
        let mut state = SignIn::Restoring;
        let _ = state.progress(Progress::Finished(Err(Stop::NothingSaved)));
        assert!(matches!(state, SignIn::Idle));

        let mut state = SignIn::Restoring;
        let _ = state.progress(Progress::Finished(Err(Stop::Expired)));
        assert!(matches!(&state, SignIn::Failed(text) if text == EXPIRED));
        assert!(state.can_start(), "and the user can sign in again");

        let mut state = SignIn::Restoring;
        let _ = state.progress(Progress::Finished(Err(Stop::Failed("down".to_owned()))));
        assert!(matches!(&state, SignIn::Failed(text) if text == "down"));
    }

    #[test]
    fn a_restoring_thread_that_dies_leaves_a_failure() {
        let mut state = SignIn::Restoring;
        let _ = state.progress(Progress::Ended);
        assert!(matches!(state, SignIn::Failed(_)));
    }

    #[test]
    fn what_only_the_keeper_hears_changes_nothing_in_the_state() {
        for mut state in [SignIn::Restoring, SignIn::SignedIn, SignIn::Idle] {
            let before = format!("{state:?}");
            let _ = state.progress(Progress::Granted(Token::new("t")));
            let _ = state.progress(Progress::NotKept("words".to_owned()));
            assert_eq!(format!("{state:?}"), before);
        }
    }

    #[test]
    fn forgetting_the_session_tier_removes_its_token_and_not_the_official_one() {
        let store = Arc::new(Flaky::default());
        let vault: Vault = Arc::clone(&store) as Vault;
        store
            .save(Access::Official, &Token::new("official"))
            .unwrap();
        store.save(Access::Session, &Token::new("session")).unwrap();

        let keeper = Keeper::session(Some(vault), false);
        iced::futures::executor::block_on(forget_saved(keeper)).unwrap();

        assert!(store.load(Access::Session).unwrap().is_none());
        assert_eq!(
            store.load(Access::Official).unwrap().unwrap().expose(),
            "official"
        );
    }
}
