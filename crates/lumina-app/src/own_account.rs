//! Signing in to the session tier with the account's own credentials, from the
//! window's side ([ADR 0003](../../../docs/adr/0003-discord-access-model.md)).
//!
//! The rules and the requests are in [`lumina_discord::login`] and the network
//! in [`lumina_net`]; this module is what sits between them and the window:
//!
//! - [`OwnAccount`], what the window knows and may do next: a form for the
//!   email and the password, a code if the account has a second factor, then
//!   the account. It is a state machine with no I/O, so every step, and every
//!   way a step can fail, is tested.
//! - [`Job`] and [`run`]: the one network request a step needs, on a thread of
//!   its own, so the window never waits on the network. The password and the
//!   code are moved into the job, used to write the request, and overwritten
//!   when it is done.
//! - [`finish`] and [`restore`]: what follows a token (look at the account,
//!   keep the token) and what a kept token is good for at the next start.
//!
//! Nothing here is on until the user has accepted the notice: the window only
//! offers the form once it holds a [`lumina_discord::Consent`]
//! (`session`). The typed text is a [`Typed`]: it prints as nothing and is
//! overwritten when dropped. The password is taken out of the form when it is
//! sent, so it is not kept to be tried again: a wrong one is typed again.
//!
//! A captcha is never solved here: it ends the attempt, in words.

use std::fmt;
use std::future::Future;

use lumina_discord::login::{
    Challenge, Identifier, InputError, LoginError, Method, Outcome, Password, SecondFactorCode,
};
use lumina_discord::rest::RestError;
use lumina_discord::write::{Method as Verb, Write};
use lumina_discord::{Guild, Message, Snowflake, Token, User};
use lumina_net::{HttpError, HttpsClient, SessionError};
use zeroize::Zeroizing;

use crate::account::Stop;
use crate::blocking::in_thread;
use crate::compose::Failure;
use crate::keep::Keeper;

/// Text the user typed that may be a secret. It prints as nothing, so no
/// message that carries it can leak it into a log, and it is overwritten when
/// dropped.
#[derive(Clone, Default)]
pub(crate) struct Typed(Zeroizing<String>);

impl Typed {
    pub(crate) fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    fn take(&mut self) -> String {
        // The text moves out whole, so no copy is left behind in the form; what
        // is left in its place is empty.
        std::mem::take(&mut *self.0)
    }
}

impl fmt::Debug for Typed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Typed(<redacted>)")
    }
}

/// A field of the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    /// The email address or phone number.
    Identifier,
    /// The password.
    Password,
    /// The second-factor code.
    Code,
}

/// What a code is being asked for, once Discord wants one.
#[derive(Clone, Debug)]
pub(crate) struct Code {
    challenge: Challenge,
    method: Method,
    /// The phone number a text message went to, as Discord shows it, once one
    /// was sent.
    texted: Option<String>,
}

impl Code {
    /// The way the code is given now.
    pub(crate) fn method(&self) -> Method {
        self.method
    }

    /// The ways the account can give one.
    pub(crate) fn methods(&self) -> Vec<Method> {
        self.challenge.methods().list()
    }

    /// The phone number the text message went to, if one was sent.
    pub(crate) fn texted(&self) -> Option<&str> {
        self.texted.as_deref()
    }
}

/// Where the sign-in is.
#[derive(Debug, Default)]
pub(crate) enum Step {
    /// Nothing under way.
    #[default]
    Idle,
    /// The form asks for the email and the password.
    Entering,
    /// Waiting for Discord's answer to the password.
    SigningIn,
    /// The form asks for the code.
    Code(Code),
    /// Waiting for Discord's answer to the code.
    Verifying(Code),
    /// Waiting for Discord to say that it sent a text message.
    Texting(Code),
    /// Discord gave a token; the account is being looked at.
    Opening,
    /// Signed in.
    SignedIn,
}

/// The one request a step needs. It holds what the user typed, so it prints as
/// nothing and is not [`Clone`].
pub(crate) enum Job {
    /// Send the credentials.
    SignIn(Identifier, Password),
    /// Send the code.
    Verify(Challenge, Method, SecondFactorCode),
    /// Ask for a text message.
    Text(Challenge),
}

impl fmt::Debug for Job {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SignIn(..) => "Job::SignIn(<redacted>)",
            Self::Verify(..) => "Job::Verify(<redacted>)",
            Self::Text(_) => "Job::Text(<redacted>)",
        })
    }
}

/// A signed-in account.
#[derive(Clone, Debug)]
pub(crate) struct Loaded {
    pub user: User,
    pub guilds: Vec<Guild>,
    /// The token, kept in memory to end the session at Discord when the user
    /// signs out. Its `Debug` is redacted.
    pub token: Token,
    /// Why the token could not be kept for next time, if it could not.
    pub not_kept: Option<String>,
}

/// What a request came to.
#[derive(Clone, Debug)]
pub(crate) enum Update {
    /// The answer to the password: a token, or a code to ask for.
    Answered(Result<Outcome, String>),
    /// The answer to the code.
    Verified(Result<Token, String>),
    /// The answer to the request for a text message: the phone it went to.
    Texted(Result<Option<String>, String>),
    /// The account behind a token, or why there is none.
    Loaded(Result<Box<Loaded>, Stop>),
}

/// What the window has to do after an [`Update`].
#[derive(Debug)]
pub(crate) enum Next {
    /// Nothing.
    Nothing,
    /// Look at the account behind this token and keep it ([`finish`]).
    Finish(Token),
    /// Signed in: show this account.
    Signed(Box<Loaded>),
}

/// The sign-in with the account's own credentials, as far as the window is
/// concerned.
#[derive(Debug, Default)]
pub(crate) struct OwnAccount {
    step: Step,
    identifier: Typed,
    password: Typed,
    code: Typed,
    /// What went wrong at the last step, in words for the user.
    problem: Option<String>,
    /// What Discord asks the user to do outside Lumina (change the password).
    notice: Option<String>,
    /// The token, once signed in.
    token: Option<Token>,
}

impl OwnAccount {
    /// Where the sign-in is.
    pub(crate) fn step(&self) -> &Step {
        &self.step
    }

    /// What is typed in `field`.
    pub(crate) fn field(&self, field: Field) -> &str {
        match field {
            Field::Identifier => self.identifier.as_str(),
            Field::Password => self.password.as_str(),
            Field::Code => self.code.as_str(),
        }
    }

    /// What went wrong at the last step.
    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// What Discord asked for outside Lumina.
    pub(crate) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Whether a request is out: nothing can be changed until it answers.
    pub(crate) fn is_busy(&self) -> bool {
        matches!(
            self.step,
            Step::SigningIn | Step::Verifying(_) | Step::Texting(_) | Step::Opening
        )
    }

    /// Whether the user is signed in with their own account.
    pub(crate) fn is_signed_in(&self) -> bool {
        matches!(self.step, Step::SignedIn)
    }

    /// The token of the account, while the user is signed in with it. It goes
    /// to the connection to Discord's chat and to nothing else.
    pub(crate) fn token(&self) -> Option<&Token> {
        self.token.as_ref().filter(|_| self.is_signed_in())
    }

    /// Whether anything is going on: the form is open, a request is out or the
    /// user is signed in.
    pub(crate) fn is_active(&self) -> bool {
        !matches!(self.step, Step::Idle)
    }

    /// Opens the form. Only from the start.
    pub(crate) fn begin(&mut self) -> bool {
        if !matches!(self.step, Step::Idle) {
            return false;
        }
        self.clear_form();
        self.problem = None;
        self.notice = None;
        self.step = Step::Entering;
        true
    }

    /// Opens "signing back in" for a token an earlier run kept. Only from the
    /// start.
    pub(crate) fn restoring(&mut self) -> bool {
        if !matches!(self.step, Step::Idle) {
            return false;
        }
        self.problem = None;
        self.notice = None;
        self.step = Step::Opening;
        true
    }

    fn clear_form(&mut self) {
        self.identifier = Typed::default();
        self.password = Typed::default();
        self.code = Typed::default();
    }

    /// The user typed in `field`. Only where the form asks for it, and not while
    /// a request is out.
    pub(crate) fn edit(&mut self, field: Field, text: Typed) {
        let allowed = matches!(
            (&self.step, field),
            (Step::Entering, Field::Identifier | Field::Password) | (Step::Code(_), Field::Code)
        );
        if !allowed {
            return;
        }
        match field {
            Field::Identifier => self.identifier = text,
            Field::Password => self.password = text,
            Field::Code => self.code = text,
        }
    }

    /// The user closed the form. Not while a request is out, and not once
    /// signed in.
    pub(crate) fn cancel(&mut self) {
        if matches!(self.step, Step::Entering | Step::Code(_)) {
            self.clear_form();
            self.problem = None;
            self.step = Step::Idle;
        }
    }

    /// The user pressed the button of the step: the request to send, if what
    /// is typed is good enough to send.
    pub(crate) fn submit(&mut self) -> Option<Job> {
        match std::mem::take(&mut self.step) {
            Step::Entering => self.submit_credentials(),
            Step::Code(code) => self.submit_code(code),
            other => {
                self.step = other;
                None
            }
        }
    }

    fn submit_credentials(&mut self) -> Option<Job> {
        self.problem = None;
        let identifier = Identifier::new(self.identifier.as_str());
        // The password leaves the form the moment it is read.
        let password = Password::new(self.password.take());
        match (identifier, password) {
            (Ok(identifier), Ok(password)) => {
                self.step = Step::SigningIn;
                Some(Job::SignIn(identifier, password))
            }
            (identifier, password) => {
                self.step = Step::Entering;
                self.problem = Some(
                    match (identifier.err(), password.err()) {
                        (Some(InputError::Empty), _) | (None, None) => {
                            "Type the email address or phone number of the account."
                        }
                        (Some(_), _) => "That is not an email address or a phone number.",
                        (None, Some(InputError::Empty)) => "Type the password.",
                        (None, Some(_)) => {
                            "That password cannot be right: Discord would refuse it."
                        }
                    }
                    .to_owned(),
                );
                None
            }
        }
    }

    fn submit_code(&mut self, code: Code) -> Option<Job> {
        self.problem = None;
        match SecondFactorCode::new(self.code.take()) {
            Ok(typed) => {
                let job = Job::Verify(code.challenge.clone(), code.method, typed);
                self.step = Step::Verifying(code);
                Some(job)
            }
            Err(error) => {
                self.problem = Some(
                    match error {
                        InputError::Empty => "Type the code.",
                        _ => "A code has only letters, digits and dashes.",
                    }
                    .to_owned(),
                );
                self.step = Step::Code(code);
                None
            }
        }
    }

    /// The user chose how to give the code. Only one the account has.
    pub(crate) fn choose(&mut self, method: Method) {
        if let Step::Code(code) = &mut self.step
            && code.methods().contains(&method)
        {
            code.method = method;
            self.problem = None;
        }
    }

    /// The user asked for a text message with the code: the request, if the
    /// account has that way and nothing else is going on.
    pub(crate) fn request_text(&mut self) -> Option<Job> {
        match std::mem::take(&mut self.step) {
            Step::Code(code) if code.methods().contains(&Method::Sms) => {
                self.problem = None;
                let job = Job::Text(code.challenge.clone());
                self.step = Step::Texting(code);
                Some(job)
            }
            other => {
                self.step = other;
                None
            }
        }
    }

    /// Takes in what a request came to.
    pub(crate) fn update(&mut self, update: Update) -> Next {
        match (std::mem::take(&mut self.step), update) {
            (Step::SigningIn, Update::Answered(answer)) => self.answered(answer),
            (Step::Verifying(code), Update::Verified(answer)) => match answer {
                Ok(token) => {
                    self.clear_form();
                    self.step = Step::Opening;
                    Next::Finish(token)
                }
                Err(words) => {
                    // The code is used up whether it was right or not.
                    self.code = Typed::default();
                    self.problem = Some(words);
                    self.step = Step::Code(code);
                    Next::Nothing
                }
            },
            (Step::Texting(mut code), Update::Texted(answer)) => {
                match answer {
                    Ok(phone) => {
                        code.method = Method::Sms;
                        code.texted = Some(phone.unwrap_or_default());
                    }
                    Err(words) => self.problem = Some(words),
                }
                self.step = Step::Code(code);
                Next::Nothing
            }
            (Step::Opening, Update::Loaded(answer)) => self.loaded(answer),
            // An answer nobody is waiting for changes nothing.
            (step, _) => {
                self.step = step;
                Next::Nothing
            }
        }
    }

    fn answered(&mut self, answer: Result<Outcome, String>) -> Next {
        match answer {
            Ok(Outcome::SignedIn(signed_in)) => {
                self.clear_form();
                if signed_in.must_change_password {
                    self.notice = Some(
                        "Discord asks you to change your password. Lumina does not do that: \
                         do it in Discord."
                            .to_owned(),
                    );
                }
                self.step = Step::Opening;
                Next::Finish(signed_in.token)
            }
            Ok(Outcome::SecondFactor(challenge)) => {
                let methods = challenge.methods().list();
                let Some(&method) = methods.first() else {
                    // `parse_login` never gives a challenge with no way to
                    // answer it; if one came, there is nothing to ask for.
                    self.problem = Some(LoginError::NoSupportedSecondFactor.to_string());
                    self.step = Step::Entering;
                    return Next::Nothing;
                };
                self.password = Typed::default();
                self.step = Step::Code(Code {
                    challenge,
                    method,
                    texted: None,
                });
                Next::Nothing
            }
            Err(words) => {
                self.problem = Some(words);
                self.step = Step::Entering;
                Next::Nothing
            }
        }
    }

    fn loaded(&mut self, answer: Result<Box<Loaded>, Stop>) -> Next {
        match answer {
            Ok(loaded) => {
                self.token = Some(loaded.token.clone());
                self.step = Step::SignedIn;
                Next::Signed(loaded)
            }
            // Nothing was kept, or the kept token has expired: back to the
            // start, with words only for the second.
            Err(Stop::Cancelled | Stop::NothingSaved) => Next::Nothing,
            Err(Stop::Expired) => {
                self.problem = Some(crate::account::EXPIRED.to_owned());
                Next::Nothing
            }
            Err(Stop::Failed(words)) => {
                self.problem = Some(words);
                Next::Nothing
            }
        }
    }

    /// The user signed out, or turned the tier off: back to the start. Gives
    /// the token, to end the session at Discord; `None` if not signed in.
    pub(crate) fn sign_out(&mut self) -> Option<Token> {
        if !self.is_signed_in() {
            return None;
        }
        self.clear_form();
        self.problem = None;
        self.notice = None;
        self.step = Step::Idle;
        self.token.take()
    }

    /// Starts over from the beginning, whatever was going on (the tier was
    /// turned off). Gives the token, if there was one.
    pub(crate) fn reset(&mut self) -> Option<Token> {
        self.clear_form();
        self.problem = None;
        self.notice = None;
        self.step = Step::Idle;
        self.token.take()
    }
}

/// What the user is told for something that went wrong. The words never hold a
/// credential or anything the server said.
pub(crate) fn words(error: &SessionError) -> String {
    tracing::warn!(%error, "the session tier's request did not work");
    match error {
        SessionError::Http(HttpError::Network(_)) => {
            "Lumina could not reach Discord. Check the connection and try again.".to_owned()
        }
        SessionError::Login(LoginError::RateLimited(wait))
        | SessionError::Rest(RestError::RateLimited(wait)) => format!(
            "Discord asks to wait {} seconds before trying again.",
            wait.as_secs().max(1)
        ),
        SessionError::Rest(RestError::Refused(403)) => {
            "Your account may not read this channel.".to_owned()
        }
        SessionError::Rest(RestError::Refused(404)) => {
            "This channel does not exist any more.".to_owned()
        }
        other => format!("{other}."),
    }
}

/// The network, for the steps. [`HttpsClient`] is the real one.
pub(crate) trait Network {
    fn sign_in(
        &self,
        identifier: &Identifier,
        password: &Password,
    ) -> Result<Outcome, SessionError>;
    fn second_factor(
        &self,
        challenge: &Challenge,
        method: Method,
        code: &SecondFactorCode,
    ) -> Result<Token, SessionError>;
    fn text(&self, challenge: &Challenge) -> Result<Option<String>, SessionError>;
    fn account(&self, token: &Token) -> Result<(User, Vec<Guild>), SessionError>;
    fn sign_out(&self, token: &Token) -> Result<(), SessionError>;
    fn history(
        &self,
        token: &Token,
        channel: Snowflake,
        before: Option<Snowflake>,
    ) -> Result<Vec<Message>, SessionError>;
    fn write(&self, token: &Token, change: &Write) -> Result<Option<Message>, SessionError>;
}

impl Network for HttpsClient {
    fn sign_in(
        &self,
        identifier: &Identifier,
        password: &Password,
    ) -> Result<Outcome, SessionError> {
        Self::sign_in(self, identifier, password)
    }

    fn second_factor(
        &self,
        challenge: &Challenge,
        method: Method,
        code: &SecondFactorCode,
    ) -> Result<Token, SessionError> {
        Self::second_factor(self, challenge, method, code)
    }

    fn text(&self, challenge: &Challenge) -> Result<Option<String>, SessionError> {
        self.send_code_by_text(challenge)
    }

    fn account(&self, token: &Token) -> Result<(User, Vec<Guild>), SessionError> {
        self.session_account(token)
    }

    fn sign_out(&self, token: &Token) -> Result<(), SessionError> {
        Self::sign_out(self, token)
    }

    fn history(
        &self,
        token: &Token,
        channel: Snowflake,
        before: Option<Snowflake>,
    ) -> Result<Vec<Message>, SessionError> {
        self.channel_history(token, channel, before)
    }

    fn write(&self, token: &Token, change: &Write) -> Result<Option<Message>, SessionError> {
        Self::write(self, token, change)
    }
}

/// The network the threads use: Discord's.
#[cfg(not(test))]
fn network() -> HttpsClient {
    HttpsClient::new()
}

/// The network the threads use in a test: one that is down, so that no test of
/// the window ever reaches Discord with a made-up token.
#[cfg(test)]
fn network() -> Offline {
    Offline
}

#[cfg(test)]
struct Offline;

#[cfg(test)]
impl Offline {
    fn down() -> SessionError {
        SessionError::Http(HttpError::Network("offline in tests".to_owned()))
    }
}

#[cfg(test)]
impl Network for Offline {
    fn sign_in(&self, _: &Identifier, _: &Password) -> Result<Outcome, SessionError> {
        Err(Self::down())
    }

    fn second_factor(
        &self,
        _: &Challenge,
        _: Method,
        _: &SecondFactorCode,
    ) -> Result<Token, SessionError> {
        Err(Self::down())
    }

    fn text(&self, _: &Challenge) -> Result<Option<String>, SessionError> {
        Err(Self::down())
    }

    fn account(&self, _: &Token) -> Result<(User, Vec<Guild>), SessionError> {
        Err(Self::down())
    }

    fn sign_out(&self, _: &Token) -> Result<(), SessionError> {
        Err(Self::down())
    }

    fn history(
        &self,
        _: &Token,
        _: Snowflake,
        _: Option<Snowflake>,
    ) -> Result<Vec<Message>, SessionError> {
        Err(Self::down())
    }

    fn write(&self, _: &Token, _: &Write) -> Result<Option<Message>, SessionError> {
        Err(Self::down())
    }
}

/// Sends the request of a step. The job, with what the user typed, is dropped
/// (and overwritten) when this returns.
fn send(network: &impl Network, job: Job) -> Update {
    match job {
        Job::SignIn(identifier, password) => Update::Answered(
            network
                .sign_in(&identifier, &password)
                .map_err(|error| words(&error)),
        ),
        Job::Verify(challenge, method, code) => Update::Verified(
            network
                .second_factor(&challenge, method, &code)
                .map_err(|error| words(&error)),
        ),
        Job::Text(challenge) => {
            Update::Texted(network.text(&challenge).map_err(|error| words(&error)))
        }
    }
}

/// The newest messages of a channel, for a channel that is opened, or the ones
/// just older than `before`, with the token of the signed-in account.
fn history_with(
    network: &impl Network,
    token: &Token,
    channel: Snowflake,
    before: Option<Snowflake>,
) -> Result<Vec<Message>, String> {
    network
        .history(token, channel, before)
        .map_err(|error| words(&error))
}

/// [`history_with`] on a thread of its own.
pub(crate) fn history(
    token: Token,
    channel: Snowflake,
    before: Option<Snowflake>,
) -> impl Future<Output = Result<Vec<Message>, String>> {
    let work = in_thread("lumina-history", move || {
        history_with(&network(), &token, channel, before)
    });
    async move {
        work.await
            .unwrap_or_else(|| Err("Lumina could not ask for the messages.".to_owned()))
    }
}

/// What the user is told when something they asked Discord to write did not
/// work. The words never hold a credential or anything the server said; a
/// message that may have arrived says so, so that it is looked for before it is
/// sent again.
pub(crate) fn failure(error: &SessionError, verb: Verb) -> Failure {
    tracing::warn!(%error, ?verb, "a write of the session tier did not work");
    let (words, wait) = match error {
        SessionError::Http(HttpError::Network(_)) if verb == Verb::Post => (
            "Lumina could not reach Discord. The message may have been sent: look at the \
             channel before sending it again."
                .to_owned(),
            None,
        ),
        SessionError::Http(HttpError::Network(_)) => (
            "Lumina could not reach Discord. Check the connection and try again.".to_owned(),
            None,
        ),
        SessionError::Rest(RestError::RateLimited(wait))
        | SessionError::Login(LoginError::RateLimited(wait)) => (
            format!(
                "Discord asks to wait {} seconds before anything more is sent.",
                wait.as_secs().max(1)
            ),
            Some(*wait),
        ),
        SessionError::Rest(RestError::Unauthorized) => (
            "Discord does not accept this sign-in any more. Sign out and sign in again.".to_owned(),
            None,
        ),
        SessionError::Rest(RestError::Server(_)) => (
            "Discord had a problem. Try again in a moment.".to_owned(),
            None,
        ),
        SessionError::Rest(RestError::Refused(403)) => (
            "Discord does not let your account do this here.".to_owned(),
            None,
        ),
        SessionError::Rest(RestError::Refused(404)) => (
            "That message or channel does not exist any more.".to_owned(),
            None,
        ),
        SessionError::Rest(RestError::Refused(400)) => {
            ("Discord did not accept this.".to_owned(), None)
        }
        SessionError::Rest(RestError::Malformed | RestError::TooLarge) => (
            "Discord answered, but Lumina could not read the answer. Look at the channel to \
             see whether it worked."
                .to_owned(),
            None,
        ),
        other => (format!("{other}."), None),
    };
    Failure { words, wait }
}

/// Makes the request, once, and says what came of it.
fn write_with(
    network: &impl Network,
    token: &Token,
    change: &Write,
) -> Result<Option<Message>, Failure> {
    network
        .write(token, change)
        .map_err(|error| failure(&error, change.method()))
}

/// [`write_with`] on a thread of its own. The request is made once: nothing here
/// tries again.
pub(crate) fn write(
    token: Token,
    change: Write,
) -> impl Future<Output = Result<Option<Message>, Failure>> {
    let work = in_thread("lumina-write", move || {
        write_with(&network(), &token, &change)
    });
    async move {
        work.await.unwrap_or_else(|| {
            Err(Failure {
                words: "Lumina could not start the request.".to_owned(),
                wait: None,
            })
        })
    }
}

/// Runs a [`Job`] on a thread of its own.
pub(crate) fn run(job: Job) -> impl Future<Output = Update> {
    let work = in_thread("lumina-own-account", move || send(&network(), job));
    async move {
        work.await.unwrap_or_else(|| {
            Update::Answered(Err("Lumina could not start the sign-in.".to_owned()))
        })
    }
}

/// Looks at the account behind a fresh token and keeps the token, if the user
/// wants that. A token that does not open the account is ended at Discord and
/// not kept.
fn finish_with(network: &impl Network, keeper: &Keeper, token: Token) -> Result<Box<Loaded>, Stop> {
    match network.account(&token) {
        Ok((user, guilds)) => {
            let not_kept = keeper.granted(&token);
            Ok(Box::new(Loaded {
                user,
                guilds,
                token,
                not_kept,
            }))
        }
        Err(error) => {
            // Signed in at Discord, but nothing can be shown: do not leave a
            // session behind that the user cannot see or end.
            let _ = network.sign_out(&token);
            Err(Stop::Failed(format!(
                "You were signed in, but the account could not be read, so Lumina signed \
                 out again. {}",
                words(&error)
            )))
        }
    }
}

/// [`finish_with`] on a thread of its own, for a token that just arrived.
pub(crate) fn finish(token: Token, keeper: Keeper) -> impl Future<Output = Update> {
    let work = in_thread("lumina-own-account", move || {
        finish_with(&network(), &keeper, token)
    });
    async move {
        Update::Loaded(work.await.unwrap_or_else(|| {
            Err(Stop::Failed(
                "Lumina could not open the account.".to_owned(),
            ))
        }))
    }
}

/// What a token kept by an earlier run is good for.
fn restore_with(network: &impl Network, keeper: &Keeper) -> Result<Box<Loaded>, Stop> {
    let token = match keeper.saved() {
        Ok(Some(token)) => token,
        Ok(None) => return Err(Stop::NothingSaved),
        Err(words) => return Err(Stop::Failed(words)),
    };
    match network.account(&token) {
        Ok((user, guilds)) => Ok(Box::new(Loaded {
            user,
            guilds,
            token,
            not_kept: None,
        })),
        // Only Discord saying no ends it; a network problem leaves the token
        // for the next try.
        Err(SessionError::Rest(RestError::Unauthorized | RestError::Refused(400 | 401 | 403))) => {
            let _ = keeper.forget();
            Err(Stop::Expired)
        }
        Err(error) => Err(Stop::Failed(format!(
            "{} Your saved sign-in is kept, so you can try again.",
            words(&error)
        ))),
    }
}

/// [`restore_with`] on a thread of its own.
pub(crate) fn restore(keeper: Keeper) -> impl Future<Output = Update> {
    let work = in_thread("lumina-own-account", move || {
        restore_with(&network(), &keeper)
    });
    async move {
        Update::Loaded(work.await.unwrap_or_else(|| {
            Err(Stop::Failed(
                "Lumina could not open the saved sign-in.".to_owned(),
            ))
        }))
    }
}

/// Signs out: removes the kept token and ends the session at Discord. The
/// local copy goes first: it is Lumina's to remove whatever Discord says.
/// `Err` has words for the user.
fn leave_with(
    network: &impl Network,
    keeper: &Keeper,
    token: Option<&Token>,
) -> Result<(), String> {
    let forgotten = keeper.forget();
    let ended = token.map_or(Ok(()), |token| {
        network.sign_out(token).map_err(|error| {
            tracing::warn!(%error, "could not end the session at Discord");
            "You are signed out of Lumina, but Discord could not be told to end the session. \
             You can end it in Discord's settings, under Devices."
                .to_owned()
        })
    });
    match (forgotten, ended) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(words), Ok(())) | (Ok(()), Err(words)) => Err(words),
        (Err(local), Err(remote)) => Err(format!("{local} {remote}")),
    }
}

/// [`leave_with`] on a thread of its own.
pub(crate) fn leave(
    token: Option<Token>,
    keeper: Keeper,
) -> impl Future<Output = Result<(), String>> {
    let work = in_thread("lumina-own-account", move || {
        leave_with(&network(), &keeper, token.as_ref())
    });
    async move {
        work.await.unwrap_or_else(|| {
            Err("Lumina could not end the session or remove what it kept.".to_owned())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use lumina_discord::login::{parse_login, parse_second_factor};
    use lumina_discord::{Access, CredentialStore, MemoryStore};

    use super::*;
    use crate::keep::Vault;

    fn typed(text: &str) -> Typed {
        Typed::new(text.to_owned())
    }

    fn challenge(body: &str) -> Challenge {
        match parse_login(200, None, body).unwrap() {
            Outcome::SecondFactor(challenge) => challenge,
            Outcome::SignedIn(_) => panic!("expected a challenge"),
        }
    }

    fn both() -> Challenge {
        challenge(r#"{"ticket":"t.t","totp":true,"sms":true,"login_instance_id":"i"}"#)
    }

    fn token_answer() -> Outcome {
        parse_login(200, None, r#"{"token":"a.b.c","user_id":"1"}"#).unwrap()
    }

    fn user() -> User {
        serde_json::from_str(r#"{"id":"10","username":"nelly","global_name":"Nelly"}"#).unwrap()
    }

    fn loaded() -> Box<Loaded> {
        Box::new(Loaded {
            user: user(),
            guilds: Vec::new(),
            token: Token::new("a.b.c"),
            not_kept: None,
        })
    }

    /// A form with good credentials typed in.
    fn entering() -> OwnAccount {
        let mut own = OwnAccount::default();
        assert!(own.begin());
        own.edit(Field::Identifier, typed("me@example.invalid"));
        own.edit(Field::Password, typed("a password"));
        own
    }

    /// A sign-in that is asking for a code.
    fn asking() -> OwnAccount {
        let mut own = entering();
        assert!(own.submit().is_some());
        assert!(matches!(
            own.update(Update::Answered(Ok(Outcome::SecondFactor(both())))),
            Next::Nothing
        ));
        assert!(matches!(own.step(), Step::Code(_)));
        own
    }

    #[test]
    fn nothing_is_going_on_at_first_and_the_form_opens_once() {
        let mut own = OwnAccount::default();
        assert!(!own.is_active() && !own.is_busy() && !own.is_signed_in());
        assert!(own.begin());
        assert!(matches!(own.step(), Step::Entering));
        assert!(own.is_active() && !own.is_busy());
        assert!(!own.begin(), "already open");
    }

    #[test]
    fn typing_counts_only_where_the_form_asks_for_it() {
        let mut own = OwnAccount::default();
        own.edit(Field::Identifier, typed("nobody asked"));
        assert_eq!(own.field(Field::Identifier), "", "no form, no typing");
        own.begin();
        own.edit(Field::Identifier, typed("a@b.example"));
        own.edit(Field::Password, typed("pw"));
        own.edit(Field::Code, typed("123456"));
        assert_eq!(own.field(Field::Identifier), "a@b.example");
        assert_eq!(own.field(Field::Password), "pw");
        assert_eq!(own.field(Field::Code), "", "no code is asked for yet");
        // While the request is out, the form is frozen.
        let _ = own.submit();
        own.edit(Field::Identifier, typed("changed"));
        assert_eq!(own.field(Field::Identifier), "a@b.example");
    }

    #[test]
    fn sending_the_credentials_takes_the_password_out_of_the_form() {
        let mut own = entering();
        let job = own.submit().expect("a request");
        assert!(matches!(own.step(), Step::SigningIn));
        assert!(own.is_busy());
        assert_eq!(own.field(Field::Password), "", "not kept to be tried again");
        assert_eq!(own.field(Field::Identifier), "me@example.invalid");
        let Job::SignIn(identifier, password) = job else {
            panic!("expected the credentials");
        };
        assert_eq!(identifier.expose(), "me@example.invalid");
        assert_eq!(password.expose(), "a password");
        assert!(own.submit().is_none(), "nothing to send while it is out");
    }

    #[test]
    fn credentials_that_cannot_be_right_are_not_sent() {
        for (id, pw, words) in [
            ("", "pw", "email address or phone number of the account"),
            ("  ", "pw", "email address or phone number of the account"),
            ("a\nb", "pw", "not an email address"),
            ("a@b.example", "", "Type the password"),
            ("a@b.example", "pass\nword", "cannot be right"),
        ] {
            let mut own = OwnAccount::default();
            own.begin();
            own.edit(Field::Identifier, typed(id));
            own.edit(Field::Password, typed(pw));
            assert!(own.submit().is_none(), "{id:?} {pw:?}");
            assert!(matches!(own.step(), Step::Entering));
            assert!(
                own.problem().unwrap().contains(words),
                "{:?}",
                own.problem()
            );
            assert_eq!(own.field(Field::Password), "", "never left in the form");
        }
    }

    #[test]
    fn a_wrong_password_comes_back_to_the_form_with_words() {
        let mut own = entering();
        let _ = own.submit();
        let next = own.update(Update::Answered(Err(
            "Discord does not accept this email or password.".to_owned(),
        )));
        assert!(matches!(next, Next::Nothing));
        assert!(matches!(own.step(), Step::Entering));
        assert!(own.problem().unwrap().contains("email or password"));
        assert_eq!(own.field(Field::Identifier), "me@example.invalid");
    }

    #[test]
    fn an_account_without_a_second_factor_goes_straight_to_its_token() {
        let mut own = entering();
        let _ = own.submit();
        let Next::Finish(token) = own.update(Update::Answered(Ok(token_answer()))) else {
            panic!("expected the token");
        };
        assert_eq!(token.expose(), "a.b.c");
        assert!(matches!(own.step(), Step::Opening));
        assert!(own.is_busy());
        assert_eq!(own.field(Field::Identifier), "", "the form is emptied");
        assert!(own.notice().is_none());
    }

    #[test]
    fn a_password_change_asked_for_is_told_not_done() {
        let mut own = entering();
        let _ = own.submit();
        let answer = parse_login(
            200,
            None,
            r#"{"token":"a.b.c","required_actions":["update_password"]}"#,
        )
        .unwrap();
        let _ = own.update(Update::Answered(Ok(answer)));
        assert!(own.notice().unwrap().contains("change your password"));
        assert!(own.notice().unwrap().contains("do it in Discord"));
    }

    #[test]
    fn a_second_factor_asks_for_the_code_and_forgets_the_password() {
        let own = asking();
        let Step::Code(code) = own.step() else {
            panic!()
        };
        assert_eq!(code.method(), Method::Totp, "the best way first");
        assert_eq!(code.methods(), vec![Method::Totp, Method::Sms]);
        assert_eq!(own.field(Field::Password), "");
        assert!(code.texted().is_none());
    }

    #[test]
    fn the_way_to_give_the_code_is_chosen_among_those_the_account_has() {
        let mut own = asking();
        own.choose(Method::Sms);
        let Step::Code(code) = own.step() else {
            panic!()
        };
        assert_eq!(code.method(), Method::Sms);
        own.choose(Method::Backup);
        let Step::Code(code) = own.step() else {
            panic!()
        };
        assert_eq!(
            code.method(),
            Method::Sms,
            "the account has no backup codes"
        );
    }

    #[test]
    fn a_code_is_sent_with_its_ticket_and_the_way_chosen() {
        let mut own = asking();
        own.edit(Field::Code, typed("123 456"));
        let Some(Job::Verify(challenge, method, code)) = own.submit() else {
            panic!("expected the code");
        };
        assert_eq!(method, Method::Totp);
        assert_eq!(code.expose(), "123456");
        assert_eq!(challenge.methods().list(), vec![Method::Totp, Method::Sms]);
        assert!(matches!(own.step(), Step::Verifying(_)));
        assert_eq!(own.field(Field::Code), "", "taken out of the form");
        assert!(own.is_busy());
    }

    #[test]
    fn a_code_that_is_empty_or_not_a_code_is_not_sent() {
        let mut own = asking();
        assert!(own.submit().is_none());
        assert!(own.problem().unwrap().contains("Type the code"));
        own.edit(Field::Code, typed("12;34"));
        assert!(own.submit().is_none());
        assert!(
            own.problem()
                .unwrap()
                .contains("letters, digits and dashes")
        );
        assert!(matches!(own.step(), Step::Code(_)), "still asking");
    }

    #[test]
    fn a_wrong_code_asks_again_and_a_right_one_goes_to_the_token() {
        let mut own = asking();
        own.edit(Field::Code, typed("000000"));
        let _ = own.submit();
        let next = own.update(Update::Verified(Err(
            "Discord does not accept this code.".to_owned()
        )));
        assert!(matches!(next, Next::Nothing));
        assert!(matches!(own.step(), Step::Code(_)));
        assert!(own.problem().unwrap().contains("code"));
        assert_eq!(own.field(Field::Code), "");

        own.edit(Field::Code, typed("111111"));
        let _ = own.submit();
        let token = parse_second_factor(200, None, r#"{"token":"x.y.z"}"#).unwrap();
        let Next::Finish(token) = own.update(Update::Verified(Ok(token))) else {
            panic!("expected the token");
        };
        assert_eq!(token.expose(), "x.y.z");
        assert!(matches!(own.step(), Step::Opening));
    }

    #[test]
    fn a_text_message_is_asked_for_only_if_the_account_has_that_way() {
        let mut own = asking();
        let Some(Job::Text(_)) = own.request_text() else {
            panic!("expected the request");
        };
        assert!(matches!(own.step(), Step::Texting(_)));
        assert!(own.request_text().is_none(), "one at a time");
        let _ = own.update(Update::Texted(Ok(Some("+*******0085".to_owned()))));
        let Step::Code(code) = own.step() else {
            panic!()
        };
        assert_eq!(code.method(), Method::Sms);
        assert_eq!(code.texted(), Some("+*******0085"));

        // An account with an authenticator app alone cannot be texted.
        let mut app_only = OwnAccount::default();
        app_only.begin();
        app_only.edit(Field::Identifier, typed("a@b.example"));
        app_only.edit(Field::Password, typed("pw"));
        let _ = app_only.submit();
        let one = challenge(r#"{"ticket":"t","totp":true}"#);
        let _ = app_only.update(Update::Answered(Ok(Outcome::SecondFactor(one))));
        assert!(app_only.request_text().is_none());
        assert!(matches!(app_only.step(), Step::Code(_)));
    }

    #[test]
    fn a_text_message_that_could_not_be_sent_says_so_and_asks_again() {
        let mut own = asking();
        let _ = own.request_text();
        let _ = own.update(Update::Texted(Err(
            "Discord asks to wait 3 seconds.".to_owned()
        )));
        assert!(matches!(own.step(), Step::Code(_)));
        assert!(own.problem().unwrap().contains("wait 3 seconds"));
    }

    #[test]
    fn the_account_that_opens_is_shown_and_its_token_kept_for_signing_out() {
        let mut own = entering();
        let _ = own.submit();
        let _ = own.update(Update::Answered(Ok(token_answer())));
        let Next::Signed(account) = own.update(Update::Loaded(Ok(loaded()))) else {
            panic!("expected the account");
        };
        assert_eq!(account.user.display_name(), "Nelly");
        assert!(own.is_signed_in());
        assert!(own.is_active() && !own.is_busy());
        let token = own.sign_out().expect("the token");
        assert_eq!(token.expose(), "a.b.c");
        assert!(matches!(own.step(), Step::Idle));
        assert!(own.sign_out().is_none(), "only once");
    }

    #[test]
    fn an_account_that_does_not_open_goes_back_to_the_start_with_words() {
        let mut own = entering();
        let _ = own.submit();
        let _ = own.update(Update::Answered(Ok(token_answer())));
        let next = own.update(Update::Loaded(Err(Stop::Failed("because".to_owned()))));
        assert!(matches!(next, Next::Nothing));
        assert!(matches!(own.step(), Step::Idle));
        assert_eq!(own.problem(), Some("because"));
        assert!(!own.is_signed_in());
    }

    #[test]
    fn restoring_has_its_own_ends() {
        let mut own = OwnAccount::default();
        assert!(own.restoring());
        assert!(own.is_busy());
        assert!(!own.restoring(), "once");
        let _ = own.update(Update::Loaded(Err(Stop::NothingSaved)));
        assert!(matches!(own.step(), Step::Idle));
        assert!(own.problem().is_none(), "nothing to say");

        own.restoring();
        let _ = own.update(Update::Loaded(Err(Stop::Expired)));
        assert!(own.problem().unwrap().contains("no longer valid"));

        own.restoring();
        let Next::Signed(_) = own.update(Update::Loaded(Ok(loaded()))) else {
            panic!("expected the account");
        };
        assert!(own.is_signed_in());
    }

    #[test]
    fn the_form_cannot_be_closed_while_a_request_is_out() {
        let mut own = entering();
        let _ = own.submit();
        own.cancel();
        assert!(matches!(own.step(), Step::SigningIn));
        let _ = own.update(Update::Answered(Err("no".to_owned())));
        own.cancel();
        assert!(matches!(own.step(), Step::Idle));
        assert_eq!(own.field(Field::Identifier), "", "the form is emptied");
        assert!(own.problem().is_none());
    }

    #[test]
    fn closing_the_code_step_goes_to_the_start() {
        let mut own = asking();
        own.cancel();
        assert!(matches!(own.step(), Step::Idle));
    }

    #[test]
    fn answers_nobody_is_waiting_for_change_nothing() {
        let mut own = OwnAccount::default();
        assert!(matches!(
            own.update(Update::Answered(Ok(token_answer()))),
            Next::Nothing
        ));
        assert!(matches!(own.step(), Step::Idle));
        let mut own = entering();
        assert!(matches!(
            own.update(Update::Loaded(Ok(loaded()))),
            Next::Nothing
        ));
        assert!(matches!(own.step(), Step::Entering));
        let mut own = asking();
        assert!(matches!(
            own.update(Update::Verified(Ok(Token::new("t")))),
            Next::Nothing
        ));
        assert!(matches!(own.step(), Step::Code(_)));
    }

    #[test]
    fn resetting_gives_the_token_whatever_was_going_on() {
        let mut own = entering();
        let _ = own.submit();
        let _ = own.update(Update::Answered(Ok(token_answer())));
        let _ = own.update(Update::Loaded(Ok(loaded())));
        assert!(own.reset().is_some());
        assert!(!own.is_active());
        let mut other = asking();
        assert!(other.reset().is_none());
        assert!(!other.is_active());
    }

    #[test]
    fn nothing_typed_prints() {
        let mut own = entering();
        own.edit(Field::Identifier, typed("someone@example.invalid"));
        let shown = format!("{own:?} {:?}", typed("hunter2"));
        assert!(
            !shown.contains("hunter2") && !shown.contains("someone@"),
            "{shown}"
        );
        let job = own.submit().unwrap();
        assert!(!format!("{job:?}").contains("a password"));
        let message = format!("{:?}", Update::Verified(Ok(Token::new("tok-secret"))));
        assert!(!message.contains("tok-secret"), "{message}");
        let message = format!("{:?}", loaded());
        assert!(!message.contains("a.b.c"), "{message}");
    }

    // ---- The network side, with a fake --------------------------------------

    type Account = (User, Vec<Guild>);

    #[derive(Default)]
    struct Fake {
        log: Mutex<Vec<String>>,
        sign_in: Mutex<Option<Result<Outcome, SessionError>>>,
        verify: Mutex<Option<Result<Token, SessionError>>>,
        account: Mutex<Option<Result<Account, SessionError>>>,
        sign_out: Mutex<Option<Result<(), SessionError>>>,
        history: Mutex<Option<Result<Vec<Message>, SessionError>>>,
        write: Mutex<Option<Result<Option<Message>, SessionError>>>,
    }

    impl Fake {
        fn said(&self, what: &str) {
            self.log.lock().unwrap().push(what.to_owned());
        }

        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    fn gone() -> SessionError {
        SessionError::Http(HttpError::Network("refused".to_owned()))
    }

    impl Network for Fake {
        fn sign_in(&self, _: &Identifier, _: &Password) -> Result<Outcome, SessionError> {
            self.said("sign_in");
            self.sign_in
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| Err(gone()))
        }

        fn second_factor(
            &self,
            _: &Challenge,
            method: Method,
            _: &SecondFactorCode,
        ) -> Result<Token, SessionError> {
            self.said(&format!("second_factor {method:?}"));
            self.verify
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| Err(gone()))
        }

        fn text(&self, _: &Challenge) -> Result<Option<String>, SessionError> {
            self.said("text");
            Ok(Some("+*******1".to_owned()))
        }

        fn account(&self, _: &Token) -> Result<Account, SessionError> {
            self.said("account");
            self.account
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| Err(gone()))
        }

        fn sign_out(&self, _: &Token) -> Result<(), SessionError> {
            self.said("sign_out");
            self.sign_out.lock().unwrap().take().unwrap_or(Ok(()))
        }

        fn history(
            &self,
            _: &Token,
            channel: Snowflake,
            before: Option<Snowflake>,
        ) -> Result<Vec<Message>, SessionError> {
            match before {
                Some(before) => self.said(&format!("history {channel} before {before}")),
                None => self.said(&format!("history {channel}")),
            }
            self.history
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| Err(gone()))
        }

        fn write(&self, _: &Token, change: &Write) -> Result<Option<Message>, SessionError> {
            self.said(&format!("write {}", change.method().as_str()));
            self.write
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| Err(gone()))
        }
    }

    fn store() -> (Arc<MemoryStore>, Vault) {
        let store = Arc::new(MemoryStore::default());
        let vault: Vault = Arc::clone(&store) as Vault;
        (store, vault)
    }

    #[test]
    fn each_job_sends_its_request_and_says_what_came_of_it() {
        let fake = Fake::default();
        *fake.sign_in.lock().unwrap() = Some(Ok(token_answer()));
        let job = Job::SignIn(
            Identifier::new("a@b.example").unwrap(),
            Password::new("pw".to_owned()).unwrap(),
        );
        assert!(matches!(
            send(&fake, job),
            Update::Answered(Ok(Outcome::SignedIn(_)))
        ));

        *fake.verify.lock().unwrap() = Some(Ok(Token::new("t")));
        let job = Job::Verify(
            both(),
            Method::Sms,
            SecondFactorCode::new("1".to_owned()).unwrap(),
        );
        assert!(matches!(send(&fake, job), Update::Verified(Ok(_))));
        assert!(matches!(
            send(&fake, Job::Text(both())),
            Update::Texted(Ok(Some(_)))
        ));
        assert_eq!(fake.log(), ["sign_in", "second_factor Sms", "text"]);
    }

    #[test]
    fn a_request_that_fails_gives_words_and_no_error_type() {
        let fake = Fake::default();
        let job = Job::SignIn(
            Identifier::new("a@b.example").unwrap(),
            Password::new("pw".to_owned()).unwrap(),
        );
        let Update::Answered(Err(said)) = send(&fake, job) else {
            panic!("expected words");
        };
        assert!(said.contains("could not reach Discord"), "{said}");
        let wait = words(&SessionError::Login(LoginError::RateLimited(
            std::time::Duration::from_millis(2500),
        )));
        assert!(
            wait.contains("2 seconds") || wait.contains("3 seconds"),
            "{wait}"
        );
        let captcha = words(&SessionError::Login(LoginError::CaptchaRequired));
        assert!(captcha.contains("does not solve captchas"), "{captcha}");
    }

    fn a_deletion() -> Write {
        Write::delete(Snowflake::new(1).unwrap(), Snowflake::new(2).unwrap())
    }

    #[test]
    fn a_write_is_made_once_and_what_came_of_it_is_handed_on() {
        let fake = Fake::default();
        *fake.write.lock().unwrap() = Some(Ok(None));
        assert_eq!(write_with(&fake, &Token::new("t"), &a_deletion()), Ok(None));
        // The next one finds nothing prepared: it fails, and it is not tried
        // again by itself.
        assert!(write_with(&fake, &Token::new("t"), &a_deletion()).is_err());
        assert_eq!(fake.log(), ["write DELETE", "write DELETE"]);
    }

    #[test]
    fn a_write_that_fails_says_so_in_words_with_nothing_from_the_server() {
        let down = SessionError::Http(HttpError::Network("secret.example:443 refused".to_owned()));
        let post = failure(&down, Verb::Post);
        assert!(post.words.contains("may have been sent"), "{}", post.words);
        assert!(!post.words.contains("secret.example"), "{}", post.words);
        let put = failure(&down, Verb::Put);
        assert!(!put.words.contains("may have been sent"), "{}", put.words);

        let limited = failure(
            &SessionError::Rest(RestError::RateLimited(std::time::Duration::from_secs(7))),
            Verb::Post,
        );
        assert!(limited.words.contains("7 seconds"), "{}", limited.words);
        assert_eq!(limited.wait, Some(std::time::Duration::from_secs(7)));

        for (error, expected) in [
            (RestError::Unauthorized, "Sign out and sign in again"),
            (RestError::Server(502), "Try again in a moment"),
            (RestError::Refused(403), "does not let your account"),
            (RestError::Refused(404), "does not exist any more"),
            (RestError::Refused(400), "did not accept"),
            (RestError::Malformed, "whether it worked"),
        ] {
            let said = failure(&SessionError::Rest(error), Verb::Patch);
            assert!(said.words.contains(expected), "{error:?}: {}", said.words);
            assert_eq!(said.wait, None);
        }
    }

    #[test]
    fn a_token_that_opens_the_account_is_kept_when_the_user_wants_it() {
        let (store, vault) = store();
        let fake = Fake::default();
        *fake.account.lock().unwrap() = Some(Ok((user(), Vec::new())));
        let keeper = Keeper::session(Some(vault), true);
        let account = finish_with(&fake, &keeper, Token::new("a.b.c")).unwrap();
        assert_eq!(account.user.display_name(), "Nelly");
        assert!(account.not_kept.is_none());
        assert_eq!(
            store.load(Access::Session).unwrap().unwrap().expose(),
            "a.b.c"
        );
        assert!(
            store.load(Access::Official).unwrap().is_none(),
            "its own entry"
        );
        assert_eq!(fake.log(), ["account"]);
    }

    #[test]
    fn a_token_is_not_kept_when_the_user_does_not_want_it() {
        let (store, vault) = store();
        store.save(Access::Session, &Token::new("old")).unwrap();
        let fake = Fake::default();
        *fake.account.lock().unwrap() = Some(Ok((user(), Vec::new())));
        let keeper = Keeper::session(Some(vault), false);
        finish_with(&fake, &keeper, Token::new("a.b.c")).unwrap();
        assert!(
            store.load(Access::Session).unwrap().is_none(),
            "the old one goes too"
        );
    }

    #[test]
    fn a_token_that_cannot_open_the_account_is_ended_and_not_kept() {
        let (store, vault) = store();
        let fake = Fake::default();
        let keeper = Keeper::session(Some(vault), true);
        let Err(Stop::Failed(words)) = finish_with(&fake, &keeper, Token::new("a.b.c")) else {
            panic!("expected words");
        };
        assert!(words.contains("signed out again"), "{words}");
        assert!(!words.contains("a.b.c"));
        assert_eq!(fake.log(), ["account", "sign_out"]);
        assert!(store.load(Access::Session).unwrap().is_none());
    }

    #[test]
    fn a_token_kept_by_an_earlier_run_opens_the_account_again() {
        let (store, vault) = store();
        store
            .save(Access::Session, &Token::new("kept.token"))
            .unwrap();
        let fake = Fake::default();
        *fake.account.lock().unwrap() = Some(Ok((user(), Vec::new())));
        let keeper = Keeper::session(Some(vault), true);
        let account = restore_with(&fake, &keeper).unwrap();
        assert_eq!(account.token.expose(), "kept.token");
        assert_eq!(fake.log(), ["account"], "nothing else is asked");
    }

    #[test]
    fn restoring_without_a_kept_token_is_not_a_problem() {
        let (_store, vault) = store();
        let fake = Fake::default();
        let keeper = Keeper::session(Some(vault), true);
        assert!(matches!(
            restore_with(&fake, &keeper),
            Err(Stop::NothingSaved)
        ));
        assert!(fake.log().is_empty(), "no request without a token");
        let no_store = Keeper::session(None, true);
        assert!(matches!(
            restore_with(&fake, &no_store),
            Err(Stop::NothingSaved)
        ));
    }

    #[test]
    fn a_kept_token_discord_no_longer_accepts_is_removed() {
        let (store, vault) = store();
        store
            .save(Access::Session, &Token::new("kept.token"))
            .unwrap();
        let fake = Fake::default();
        *fake.account.lock().unwrap() = Some(Err(SessionError::Rest(RestError::Unauthorized)));
        let keeper = Keeper::session(Some(vault), true);
        assert!(matches!(restore_with(&fake, &keeper), Err(Stop::Expired)));
        assert!(store.load(Access::Session).unwrap().is_none());
    }

    #[test]
    fn a_network_problem_leaves_the_kept_token_for_the_next_try() {
        let (store, vault) = store();
        store
            .save(Access::Session, &Token::new("kept.token"))
            .unwrap();
        let fake = Fake::default();
        let keeper = Keeper::session(Some(vault), true);
        let Err(Stop::Failed(words)) = restore_with(&fake, &keeper) else {
            panic!("expected words");
        };
        assert!(words.contains("saved sign-in is kept"), "{words}");
        assert!(store.load(Access::Session).unwrap().is_some());
    }

    fn old_message(id: u64) -> Message {
        serde_json::from_value(serde_json::json!({
            "id": id.to_string(), "channel_id": "77",
            "author": {"id": "2", "username": "bo"},
            "content": "before", "timestamp": "2021-03-04T05:06:07+00:00"
        }))
        .unwrap()
    }

    #[test]
    fn the_history_of_a_channel_is_asked_with_the_accounts_token() {
        let fake = Fake::default();
        *fake.history.lock().unwrap() = Some(Ok(vec![old_message(5), old_message(6)]));
        let channel = Snowflake::new(77).unwrap();
        let messages = history_with(&fake, &Token::new("a.b.c"), channel, None).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(fake.log(), ["history 77"]);
    }

    #[test]
    fn older_history_is_asked_for_before_a_message() {
        let fake = Fake::default();
        *fake.history.lock().unwrap() = Some(Ok(vec![old_message(3)]));
        let channel = Snowflake::new(77).unwrap();
        let before = Snowflake::new(5);
        let messages = history_with(&fake, &Token::new("a.b.c"), channel, before).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(fake.log(), ["history 77 before 5"]);
    }

    #[test]
    fn a_history_that_cannot_be_read_says_why_in_words() {
        let channel = Snowflake::new(77).unwrap();
        for (error, expected) in [
            (gone(), "could not reach Discord"),
            (
                SessionError::Rest(RestError::Refused(403)),
                "may not read this channel",
            ),
            (
                SessionError::Rest(RestError::Refused(404)),
                "does not exist any more",
            ),
            (
                SessionError::Rest(RestError::Unauthorized),
                "does not accept the sign-in",
            ),
        ] {
            let fake = Fake::default();
            *fake.history.lock().unwrap() = Some(Err(error));
            let words = history_with(&fake, &Token::new("a.b.c"), channel, None).unwrap_err();
            assert!(words.contains(expected), "{words}");
            assert!(!words.contains("a.b.c"), "{words}");
        }
    }

    #[test]
    fn signing_out_removes_the_kept_token_even_if_discord_cannot_be_reached() {
        let (store, vault) = store();
        store
            .save(Access::Session, &Token::new("kept.token"))
            .unwrap();
        store
            .save(Access::Official, &Token::new("official"))
            .unwrap();
        let fake = Fake::default();
        *fake.sign_out.lock().unwrap() = Some(Err(gone()));
        let keeper = Keeper::session(Some(vault), true);
        let Err(words) = leave_with(&fake, &keeper, Some(&Token::new("kept.token"))) else {
            panic!("expected words");
        };
        assert!(words.contains("Discord could not be told"), "{words}");
        assert!(
            store.load(Access::Session).unwrap().is_none(),
            "forgotten first"
        );
        assert!(
            store.load(Access::Official).unwrap().is_some(),
            "the other tier is not touched"
        );

        assert_eq!(leave_with(&fake, &keeper, Some(&Token::new("t"))), Ok(()));
        assert_eq!(leave_with(&fake, &keeper, None), Ok(()), "nothing to end");
        assert_eq!(fake.log(), ["sign_out", "sign_out"]);
    }
}
