use std::fmt;
use std::time::Duration;

use lumina_discord::login::{
    self, Challenge, Identifier, LoginError, Method, Outcome, Password, SecondFactorCode,
};
use lumina_discord::oauth::{self, Login, Tokens};
use lumina_discord::rest::{self, Authorization, Endpoint, RestError};
use lumina_discord::write::{self, Write as Change};
use lumina_discord::{Guild, Limits, Message, Snowflake, Token, User};
use thiserror::Error;
use ureq::Agent;
use ureq::tls::{TlsConfig, TlsProvider};

/// How long one request may take from start to end.
const TIMEOUT: Duration = Duration::from_secs(30);
/// How long connecting may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Why a request did not get an answer.
#[derive(Debug, Error)]
pub enum HttpError {
    /// The connection or the exchange failed. The text is for the log and has no
    /// credential in it.
    #[error("network problem: {0}")]
    Network(String),
    /// The answer is larger than [`rest::MAX_BODY_BYTES`].
    #[error("the answer is too large")]
    TooLarge,
}

/// Why signing in, or looking at the account, did not work.
#[derive(Debug, Error)]
pub enum SignInError {
    /// The network failed.
    #[error(transparent)]
    Http(#[from] HttpError),
    /// Discord's answer was a refusal or was not understood.
    #[error(transparent)]
    Rest(#[from] RestError),
    /// Discord did not grant the tokens.
    #[error(transparent)]
    Token(#[from] oauth::TokenError),
}

/// Why signing in with the account's own credentials did not work.
#[derive(Debug, Error)]
pub enum SessionError {
    /// The network failed.
    #[error(transparent)]
    Http(#[from] HttpError),
    /// Discord's answer was a refusal or was not understood.
    #[error(transparent)]
    Login(#[from] LoginError),
    /// A question asked with the token was refused or not understood.
    #[error(transparent)]
    Rest(#[from] RestError),
}

/// Why one of the two questions about the account did not get an answer; it
/// becomes the error of whichever sign-in asked.
enum AskError {
    Http(HttpError),
    Rest(RestError),
}

impl From<HttpError> for AskError {
    fn from(error: HttpError) -> Self {
        Self::Http(error)
    }
}

impl From<RestError> for AskError {
    fn from(error: RestError) -> Self {
        Self::Rest(error)
    }
}

impl From<AskError> for SignInError {
    fn from(error: AskError) -> Self {
        match error {
            AskError::Http(error) => Self::Http(error),
            AskError::Rest(error) => Self::Rest(error),
        }
    }
}

impl From<AskError> for SessionError {
    fn from(error: AskError) -> Self {
        match error {
            AskError::Http(error) => Self::Http(error),
            AskError::Rest(error) => Self::Rest(error),
        }
    }
}

/// What a request got back. The body may hold tokens, so it does not print.
pub struct Response {
    /// The status code.
    pub status: u16,
    /// The body, as text.
    pub body: String,
    /// The value of the `Retry-After` header, if any.
    pub retry_after: Option<String>,
    /// What the rate-limit headers say.
    pub limits: Limits,
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("body", &format_args!("{} bytes", self.body.len()))
            .finish_non_exhaustive()
    }
}

/// Makes the HTTPS requests of the official tier: who the user is, which
/// servers they are in, and the exchange of the sign-in's tokens.
///
/// It only ever talks to Discord (`https://discord.com`): the addresses come
/// from [`lumina_discord`], not from the caller, so a credential cannot be sent
/// anywhere else. It never follows a redirect (the `Authorization` header must
/// not go along), never speaks without TLS, limits how long and how large an
/// answer can be, and says "Lumina" in its `User-Agent`, not anything else.
pub struct HttpsClient {
    agent: Agent,
    /// What stands in for `https://discord.com`: only a test changes it.
    origin: String,
}

impl fmt::Debug for HttpsClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpsClient")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl Default for HttpsClient {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn agent(https_only: bool, timeout: Duration) -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(crate::tls::provider())
        .build();
    Agent::config_builder()
        .tls_config(tls)
        .https_only(https_only)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .timeout_connect(Some(CONNECT_TIMEOUT.min(timeout)))
        .user_agent(concat!(
            "Lumina/",
            env!("CARGO_PKG_VERSION"),
            " (unofficial client)"
        ))
        .build()
        .new_agent()
}

impl HttpsClient {
    /// A client for Discord.
    #[must_use]
    pub fn new() -> Self {
        Self {
            agent: agent(true, TIMEOUT),
            origin: oauth::ISSUER.to_owned(),
        }
    }

    /// A client for a server that stands in for Discord, without TLS.
    #[cfg(test)]
    fn local(origin: &str, timeout: Duration) -> Self {
        Self {
            agent: agent(false, timeout),
            origin: origin.to_owned(),
        }
    }

    /// Puts this client's origin in place of Discord's in an address.
    fn at(&self, url: &str) -> String {
        url.replacen(oauth::ISSUER, &self.origin, 1)
    }

    fn finish(
        result: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Response, HttpError> {
        let mut response = result.map_err(|error| match error {
            ureq::Error::BodyExceedsLimit(_) => HttpError::TooLarge,
            other => HttpError::Network(other.to_string()),
        })?;
        let status = response.status().as_u16();
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let retry_after = header("retry-after");
        let limits = {
            let headers = response.headers();
            Limits::from_headers(|name| headers.get(name).and_then(|value| value.to_str().ok()))
        };
        let limit = u64::try_from(rest::MAX_BODY_BYTES).unwrap_or(u64::MAX);
        let body = response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_string()
            .map_err(|error| match error {
                ureq::Error::BodyExceedsLimit(_) => HttpError::TooLarge,
                other => HttpError::Network(other.to_string()),
            })?;
        Ok(Response {
            status,
            body,
            retry_after,
            limits,
        })
    }

    fn get_url(&self, url: &str, authorization: &Authorization) -> Result<Response, HttpError> {
        let result = self
            .agent
            .get(self.at(url))
            .header("Authorization", authorization.as_str())
            .call();
        Self::finish(result)
    }

    /// Makes one write, with the token of a session-tier sign-in. No retry: the
    /// request is made once, and whatever happens is the answer.
    fn write_url(
        &self,
        change: &Change,
        authorization: &Authorization,
    ) -> Result<Response, HttpError> {
        let url = self.at(change.url());
        let json = "application/json";
        let result = match (change.method(), change.body()) {
            (write::Method::Post, Some(body)) => self
                .agent
                .post(url)
                .header("Authorization", authorization.as_str())
                .content_type(json)
                .send(body.as_bytes()),
            (write::Method::Patch, Some(body)) => self
                .agent
                .patch(url)
                .header("Authorization", authorization.as_str())
                .content_type(json)
                .send(body.as_bytes()),
            (write::Method::Post, None) => self
                .agent
                .post(url)
                .header("Authorization", authorization.as_str())
                .send_empty(),
            (write::Method::Patch, None) => self
                .agent
                .patch(url)
                .header("Authorization", authorization.as_str())
                .send_empty(),
            (write::Method::Put, _) => self
                .agent
                .put(url)
                .header("Authorization", authorization.as_str())
                .send_empty(),
            (write::Method::Delete, _) => self
                .agent
                .delete(url)
                .header("Authorization", authorization.as_str())
                .call(),
        };
        Self::finish(result)
    }

    fn post_json(
        &self,
        request: &login::Request,
        authorization: Option<&Authorization>,
    ) -> Result<Response, HttpError> {
        let mut builder = self
            .agent
            .post(self.at(&request.url))
            .content_type("application/json");
        if let Some(authorization) = authorization {
            builder = builder.header("Authorization", authorization.as_str());
        }
        Self::finish(builder.send(request.body.as_bytes()))
    }

    fn post_form_url(&self, url: &str, form: &oauth::Form) -> Result<Response, HttpError> {
        let result = self
            .agent
            .post(self.at(url))
            .content_type("application/x-www-form-urlencoded")
            .send(form.as_str());
        Self::finish(result)
    }

    /// Trades the code the browser brought back for tokens.
    ///
    /// # Errors
    ///
    /// [`SignInError`] if the network failed, Discord refused (for a code that
    /// was used or has expired, for example) or the answer was not a grant.
    pub fn exchange(&self, login: &Login, code: &Token) -> Result<Tokens, SignInError> {
        let form = login.token_request(code);
        self.tokens(&form)
    }

    /// Gets a new access token with a refresh token.
    ///
    /// # Errors
    ///
    /// [`SignInError`], as for [`HttpsClient::exchange`]. A refresh token that
    /// is no longer accepted shows as [`oauth::TokenError::Refused`]: the user
    /// has to sign in again.
    pub fn refresh(&self, client: Snowflake, refresh: &Token) -> Result<Tokens, SignInError> {
        let form = oauth::refresh_request(client, refresh);
        self.tokens(&form)
    }

    fn tokens(&self, form: &oauth::Form) -> Result<Tokens, SignInError> {
        let response = self.post_form_url(oauth::TOKEN_URL, form)?;
        match response.status {
            200..=299 => Ok(oauth::parse_tokens(&response.body)?),
            // Discord says why in the body, for example `invalid_grant`.
            400 | 401 => match oauth::parse_tokens(&response.body) {
                Err(refusal @ oauth::TokenError::Refused(_)) => Err(refusal.into()),
                _ => Err(RestError::Refused(response.status).into()),
            },
            status => Err(rest::check_status(status, response.retry_after.as_deref())
                .err()
                .unwrap_or(RestError::Refused(status))
                .into()),
        }
    }

    /// Ends the grant, when the user signs out. Tokens that cannot be revoked
    /// (the network is down) are still forgotten by the caller.
    ///
    /// # Errors
    ///
    /// [`SignInError`] if the request failed or Discord refused.
    pub fn revoke(&self, client: Snowflake, token: &Token) -> Result<(), SignInError> {
        let form = oauth::revoke_request(client, token);
        let response = self.post_form_url(oauth::REVOKE_URL, &form)?;
        rest::check_status(response.status, response.retry_after.as_deref())?;
        Ok(())
    }

    /// Signs in with the account's own credentials (the session tier): the
    /// account's token, or a ticket that a second-factor code goes with.
    ///
    /// The password is read here and nowhere else, to write the request; the
    /// request body is overwritten once it has been sent. A captcha is never
    /// solved: it comes back as [`LoginError::CaptchaRequired`].
    ///
    /// # Errors
    ///
    /// [`SessionError`] if the network failed or Discord did not sign the
    /// account in.
    pub fn sign_in(
        &self,
        identifier: &Identifier,
        password: &Password,
    ) -> Result<Outcome, SessionError> {
        let response = self.post_json(&login::login_request(identifier, password), None)?;
        Ok(login::parse_login(
            response.status,
            response.retry_after.as_deref(),
            &response.body,
        )?)
    }

    /// Sends the second-factor code with the ticket and gets the account's
    /// token.
    ///
    /// # Errors
    ///
    /// [`SessionError`]; a code that is not right is
    /// [`LoginError::InvalidCode`].
    pub fn second_factor(
        &self,
        challenge: &Challenge,
        method: Method,
        code: &SecondFactorCode,
    ) -> Result<Token, SessionError> {
        let request = login::second_factor_request(challenge, method, code);
        let response = self.post_json(&request, None)?;
        Ok(login::parse_second_factor(
            response.status,
            response.retry_after.as_deref(),
            &response.body,
        )?)
    }

    /// Has Discord send the second-factor code by text message. Gives the phone
    /// number it went to, most of it hidden, if Discord said.
    ///
    /// # Errors
    ///
    /// [`SessionError`].
    pub fn send_code_by_text(&self, challenge: &Challenge) -> Result<Option<String>, SessionError> {
        let response = self.post_json(&login::sms_request(challenge), None)?;
        Ok(login::parse_sms_sent(
            response.status,
            response.retry_after.as_deref(),
            &response.body,
        )?)
    }

    /// Ends the session at Discord, when the user turns the session tier off or
    /// signs out. The caller forgets the token whether or not this worked.
    ///
    /// # Errors
    ///
    /// [`SessionError`] if the request failed or Discord refused.
    pub fn sign_out(&self, token: &Token) -> Result<(), SessionError> {
        let authorization = rest::user_token(token);
        let response = self.post_json(&login::logout_request(), Some(&authorization))?;
        rest::check_status(response.status, response.retry_after.as_deref())?;
        Ok(())
    }

    /// Asks who the user is and which servers they are in, with the token of a
    /// session-tier sign-in.
    ///
    /// # Errors
    ///
    /// [`SessionError`]; a token that is no longer accepted is
    /// [`RestError::Unauthorized`]: the user has to sign in again.
    pub fn session_account(&self, token: &Token) -> Result<(User, Vec<Guild>), SessionError> {
        Ok(self.account_with(&rest::user_token(token))?)
    }

    /// Asks for the newest messages of a channel ([`rest::HISTORY_LIMIT`] of
    /// them, oldest first), or, with `before`, for the ones just older than that
    /// message, with the token of a session-tier sign-in. The official tier
    /// cannot read messages and has no use for this.
    ///
    /// # Errors
    ///
    /// [`SessionError`]; a token that is no longer accepted is
    /// [`RestError::Unauthorized`]. A channel the account may not read is
    /// [`RestError::Refused`] (403).
    pub fn channel_history(
        &self,
        token: &Token,
        channel: Snowflake,
        before: Option<Snowflake>,
    ) -> Result<Vec<Message>, SessionError> {
        let response = self
            .get_url(
                &rest::history_url(channel, before),
                &rest::user_token(token),
            )
            .map_err(AskError::from)?;
        rest::check_status(response.status, response.retry_after.as_deref())?;
        Ok(rest::parse_history(&response.body)?)
    }

    /// Writes something as the account (a message, an edit, a deletion, a
    /// reaction) with the token of a session-tier sign-in, once. Gives back the
    /// message Discord made or changed for a send and an edit, and `None` for
    /// the writes that answer with nothing.
    ///
    /// This is only ever called for something the user just did in the window:
    /// it is not repeated here if the network fails, because a repeat could
    /// post twice or undo what the user did next.
    ///
    /// # Errors
    ///
    /// [`SessionError`]; a token that is no longer accepted is
    /// [`RestError::Unauthorized`], a place or a message the account may not
    /// write to is [`RestError::Refused`] (403, 404), and "too many requests" is
    /// [`RestError::RateLimited`] with how long to wait. If the write was
    /// accepted but the answer is not a message, that is [`RestError::Malformed`]:
    /// the write may have happened.
    pub fn write(&self, token: &Token, change: &Change) -> Result<Option<Message>, SessionError> {
        let response = self
            .write_url(change, &rest::user_token(token))
            .map_err(AskError::from)?;
        rest::check_status(response.status, response.retry_after.as_deref())?;
        if response.body.trim().is_empty() {
            return Ok(None);
        }
        Ok(Some(rest::parse_message(&response.body)?))
    }

    /// Asks who the user is and which servers they are in.
    ///
    /// # Errors
    ///
    /// [`SignInError`] if a request failed, the token is not accepted
    /// ([`RestError::Unauthorized`]: refresh it) or an answer was not understood.
    pub fn account(&self, access: &Token) -> Result<(User, Vec<Guild>), SignInError> {
        Ok(self.account_with(&rest::bearer(access))?)
    }

    fn account_with(&self, authorization: &Authorization) -> Result<(User, Vec<Guild>), AskError> {
        let user = self.ask(Endpoint::CurrentUser, authorization)?;
        let guilds = self.ask(Endpoint::CurrentUserGuilds, authorization)?;
        Ok((rest::parse_user(&user)?, rest::parse_guilds(&guilds)?))
    }

    fn ask(&self, endpoint: Endpoint, authorization: &Authorization) -> Result<String, AskError> {
        let response = self.get_url(&endpoint.url(), authorization)?;
        rest::check_status(response.status, response.retry_after.as_deref())?;
        Ok(response.body)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    use lumina_discord::oauth::{REDIRECT_PORTS, TokenError};

    use super::*;

    /// A server that answers each connection in turn with the next canned
    /// response, then closes it, and gives back what it was asked.
    fn serve(responses: Vec<Vec<u8>>) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut seen = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                seen.push(read_request(&mut stream));
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            }
            seen
        });
        (origin, handle)
    }

    /// Reads one request: the head and, if it says so, the body.
    fn read_request(stream: &mut std::net::TcpStream) -> String {
        let mut data = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let read = stream.read(&mut chunk).unwrap();
            if read == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..read]);
            let text = String::from_utf8_lossy(&data).into_owned();
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text[..end]
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|n| n.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if data.len() >= end + 4 + length {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&data).into_owned()
    }

    fn reply(status: &str, headers: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn client(origin: &str) -> HttpsClient {
        HttpsClient::local(origin, Duration::from_secs(5))
    }

    const USER: &str = r#"{"id":"80351110224678912","username":"nelly","global_name":"Nelly"}"#;
    const GUILDS: &str = r#"[{"id":"1","name":"Workshop"},{"id":"2","name":"Lounge"}]"#;
    const GRANT: &str = r#"{"access_token":"at","token_type":"Bearer","expires_in":604800,
        "refresh_token":"rt","scope":"identify guilds"}"#;

    fn client_id() -> Snowflake {
        Snowflake::new(1_234_567_890_123_456_789).unwrap()
    }

    fn login() -> Login {
        Login::new(client_id(), REDIRECT_PORTS[0], [7; 48]).unwrap()
    }

    #[test]
    fn the_account_is_asked_for_with_the_token_as_a_bearer_and_lumina_as_the_agent() {
        let (origin, server) = serve(vec![
            reply("200 OK", "Content-Type: application/json\r\n", USER),
            reply("200 OK", "Content-Type: application/json\r\n", GUILDS),
        ]);
        let (user, guilds) = client(&origin).account(&Token::new("tok-123")).unwrap();
        assert_eq!(user.display_name(), "Nelly");
        let names: Vec<&str> = guilds.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Workshop", "Lounge"]);

        let seen = server.join().unwrap();
        assert!(
            seen[0].starts_with("GET /api/v10/users/@me HTTP/1.1\r\n"),
            "{}",
            seen[0]
        );
        assert!(seen[1].starts_with("GET /api/v10/users/@me/guilds HTTP/1.1\r\n"));
        for request in &seen {
            let lower = request.to_ascii_lowercase();
            assert!(
                lower.contains("authorization: bearer tok-123\r\n"),
                "{request}"
            );
            assert!(lower.contains("user-agent: lumina/"), "{request}");
            assert!(lower.contains("(unofficial client)"), "{request}");
            assert!(
                !lower.contains("discord"),
                "never says it is Discord: {request}"
            );
        }
    }

    #[test]
    fn the_code_is_exchanged_with_the_verifier_and_no_secret() {
        let (origin, server) = serve(vec![reply("200 OK", "", GRANT)]);
        let login = login();
        let tokens = client(&origin)
            .exchange(&login, &Token::new("the-code"))
            .unwrap();
        assert_eq!(tokens.access.expose(), "at");
        let request = server.join().unwrap().remove(0);
        assert!(
            request.starts_with("POST /api/v10/oauth2/token HTTP/1.1\r\n"),
            "{request}"
        );
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("content-type: application/x-www-form-urlencoded"));
        let body = request.split("\r\n\r\n").nth(1).unwrap();
        assert!(body.contains("grant_type=authorization_code"));
        assert!(body.contains("code=the-code"));
        assert!(body.contains("code_verifier="));
        assert!(!body.contains("client_secret"));
        assert!(
            !lower.contains("authorization:"),
            "no header to leak: {request}"
        );
    }

    #[test]
    fn refreshing_and_revoking_post_to_their_own_addresses() {
        let (origin, server) = serve(vec![reply("200 OK", "", GRANT), reply("200 OK", "", "{}")]);
        let client = client(&origin);
        client
            .refresh(client_id(), &Token::new("old-refresh"))
            .unwrap();
        client
            .revoke(client_id(), &Token::new("old-refresh"))
            .unwrap();
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("POST /api/v10/oauth2/token HTTP/1.1"));
        assert!(seen[0].contains("grant_type=refresh_token&refresh_token=old-refresh"));
        assert!(seen[1].starts_with("POST /api/v10/oauth2/token/revoke HTTP/1.1"));
        assert!(seen[1].contains("token=old-refresh"));
    }

    #[test]
    fn what_discord_refuses_is_told_apart() {
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (
                reply(
                    "401 Unauthorized",
                    "",
                    r#"{"message":"401: Unauthorized","code":0}"#,
                ),
                "Unauthorized",
            ),
            (
                reply("429 Too Many Requests", "Retry-After: 2.5\r\n", "{}"),
                "RateLimited(2.5s)",
            ),
            (
                reply("500 Internal Server Error", "", "<html>oops</html>"),
                "Server(500)",
            ),
            (reply("403 Forbidden", "", "{}"), "Refused(403)"),
        ];
        for (response, expected) in cases {
            let (origin, server) = serve(vec![response]);
            let error = client(&origin).account(&Token::new("t")).unwrap_err();
            assert!(
                matches!(&error, SignInError::Rest(rest) if format!("{rest:?}") == expected),
                "{error:?} vs {expected}"
            );
            server.join().unwrap();
        }
    }

    #[test]
    fn a_refused_code_says_why_and_other_failures_do_not_pretend() {
        let (origin, server) = serve(vec![
            reply(
                "400 Bad Request",
                "",
                r#"{"error":"invalid_grant","error_description":"Invalid \"code\""}"#,
            ),
            reply("401 Unauthorized", "", r#"{"error":"invalid_client"}"#),
            reply("400 Bad Request", "", "<html>nope</html>"),
            reply("200 OK", "", "not json"),
            reply("503 Service Unavailable", "", ""),
        ]);
        let client = client(&origin);
        let login = login();
        let code = Token::new("c");
        let first = client.exchange(&login, &code).unwrap_err();
        assert!(
            matches!(first, SignInError::Token(TokenError::Refused(ref why)) if why == "invalid_grant"),
            "{first:?}"
        );
        let unauthorized = client.exchange(&login, &code).unwrap_err();
        assert!(
            matches!(unauthorized, SignInError::Token(TokenError::Refused(ref why)) if why == "invalid_client"),
            "{unauthorized:?}"
        );
        let second = client.exchange(&login, &code).unwrap_err();
        assert!(
            matches!(second, SignInError::Rest(RestError::Refused(400))),
            "{second:?}"
        );
        let third = client.exchange(&login, &code).unwrap_err();
        assert!(
            matches!(third, SignInError::Token(TokenError::Malformed)),
            "{third:?}"
        );
        let fourth = client.exchange(&login, &code).unwrap_err();
        assert!(
            matches!(fourth, SignInError::Rest(RestError::Server(503))),
            "{fourth:?}"
        );
        server.join().unwrap();
    }

    #[test]
    fn a_redirect_is_not_followed_so_the_token_stays_put() {
        let (origin, server) = serve(vec![reply(
            "302 Found",
            "Location: http://127.0.0.1:1/steal\r\n",
            "",
        )]);
        let error = client(&origin).account(&Token::new("secret")).unwrap_err();
        assert!(
            matches!(error, SignInError::Rest(RestError::Refused(302))),
            "{error:?}"
        );
        assert_eq!(server.join().unwrap().len(), 1);
    }

    #[test]
    fn an_answer_over_the_cap_is_too_large_not_an_allocation() {
        let body = "x".repeat(rest::MAX_BODY_BYTES + 10);
        let (origin, server) = serve(vec![reply("200 OK", "", &body)]);
        let error = client(&origin).account(&Token::new("t")).unwrap_err();
        assert!(
            matches!(error, SignInError::Http(HttpError::TooLarge)),
            "{error:?}"
        );
        let _ = server.join();
    }

    #[test]
    fn a_server_that_never_answers_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let client = HttpsClient::local(&origin, Duration::from_millis(300));
        let started = std::time::Instant::now();
        let error = client.account(&Token::new("t")).unwrap_err();
        assert!(
            matches!(error, SignInError::Http(HttpError::Network(_))),
            "{error:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        drop(listener);
    }

    #[test]
    fn nobody_listening_is_a_network_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let error = client(&origin).account(&Token::new("t")).unwrap_err();
        assert!(
            matches!(error, SignInError::Http(HttpError::Network(_))),
            "{error:?}"
        );
    }

    #[test]
    fn the_real_client_never_speaks_without_tls() {
        // The real client asks for https only: a plain address is refused
        // before anything is sent, so the token never crosses in the clear.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/users/@me", listener.local_addr().unwrap());
        let real = HttpsClient::new();
        let header = rest::bearer(&Token::new("secret"));
        let result = real
            .agent
            .get(url.as_str())
            .header("Authorization", header.as_str())
            .call();
        assert!(result.is_err());
        assert!(listener.accept().is_err(), "no connection was made");
    }

    #[test]
    fn the_real_client_goes_to_discord_and_nowhere_else() {
        let real = HttpsClient::new();
        assert_eq!(real.at(oauth::TOKEN_URL), oauth::TOKEN_URL);
        assert!(
            real.at(&Endpoint::CurrentUser.url())
                .starts_with("https://discord.com/")
        );
        assert_eq!(
            format!("{real:?}"),
            r#"HttpsClient { origin: "https://discord.com", .. }"#
        );
    }

    #[test]
    fn a_response_never_prints_its_body() {
        let response = Response {
            status: 200,
            body: "{\"access_token\":\"leak\"}".to_owned(),
            retry_after: None,
            limits: Limits::default(),
        };
        let shown = format!("{response:?}");
        assert!(!shown.contains("leak") && shown.contains("200"), "{shown}");
    }

    fn identifier() -> Identifier {
        Identifier::new("me@example.invalid").unwrap()
    }

    fn password() -> Password {
        Password::new("pass-word-secret".to_owned()).unwrap()
    }

    const TICKET: &str = r#"{"user_id":"1","mfa":true,"totp":true,"sms":true,
        "ticket":"the-ticket","login_instance_id":"inst-1"}"#;

    #[test]
    fn signing_in_posts_json_with_no_authorization_and_says_it_is_lumina() {
        let (origin, server) = serve(vec![reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            r#"{"user_id":"1","token":"the.account.token"}"#,
        )]);
        let outcome = client(&origin).sign_in(&identifier(), &password()).unwrap();
        let Outcome::SignedIn(signed_in) = outcome else {
            panic!("expected a token");
        };
        assert_eq!(signed_in.token.expose(), "the.account.token");

        let request = server.join().unwrap().remove(0);
        assert!(
            request.starts_with("POST /api/v9/auth/login HTTP/1.1\r\n"),
            "{request}"
        );
        let lower = request.to_ascii_lowercase();
        assert!(
            lower.contains("content-type: application/json"),
            "{request}"
        );
        assert!(!lower.contains("authorization:"), "{request}");
        assert!(lower.contains("user-agent: lumina/"), "{request}");
        assert!(lower.contains("(unofficial client)"), "{request}");
        assert!(!lower.contains("x-super-properties"), "{request}");
        let body: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["login"], "me@example.invalid");
        assert_eq!(body["password"], "pass-word-secret");
        assert_eq!(body["undelete"], false);
    }

    #[test]
    fn a_second_factor_goes_with_the_ticket_and_gives_the_token() {
        let (origin, server) = serve(vec![
            reply("200 OK", "", TICKET),
            reply("200 OK", "", r#"{"phone":"+*******0085"}"#),
            reply("200 OK", "", r#"{"token":"the.account.token"}"#),
        ]);
        let client = client(&origin);
        let Outcome::SecondFactor(challenge) = client.sign_in(&identifier(), &password()).unwrap()
        else {
            panic!("expected a challenge");
        };
        assert_eq!(
            client.send_code_by_text(&challenge).unwrap().as_deref(),
            Some("+*******0085")
        );
        let code = SecondFactorCode::new("123 456".to_owned()).unwrap();
        let token = client
            .second_factor(&challenge, Method::Sms, &code)
            .unwrap();
        assert_eq!(token.expose(), "the.account.token");

        let seen = server.join().unwrap();
        assert!(seen[1].starts_with("POST /api/v9/auth/mfa/sms/send HTTP/1.1"));
        assert!(
            seen[2].starts_with("POST /api/v9/auth/mfa/sms HTTP/1.1"),
            "{}",
            seen[2]
        );
        let body: serde_json::Value =
            serde_json::from_str(seen[2].split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["code"], "123456");
        assert_eq!(body["ticket"], "the-ticket");
        assert_eq!(body["login_instance_id"], "inst-1");
    }

    #[test]
    fn what_discord_says_about_a_sign_in_is_told_apart() {
        let cases: Vec<(Vec<u8>, LoginError)> = vec![
            (
                reply(
                    "400 Bad Request",
                    "",
                    r#"{"captcha_key":["captcha-required"],"captcha_sitekey":"k","captcha_service":"hcaptcha"}"#,
                ),
                LoginError::CaptchaRequired,
            ),
            (
                reply(
                    "400 Bad Request",
                    "",
                    r#"{"errors":{"login":{"_errors":[{"code":"INVALID_LOGIN"}]}}}"#,
                ),
                LoginError::InvalidCredentials,
            ),
            (
                reply("429 Too Many Requests", "Retry-After: 7\r\n", "{}"),
                LoginError::RateLimited(Duration::from_secs(7)),
            ),
            (reply("502 Bad Gateway", "", ""), LoginError::Server(502)),
            (reply("200 OK", "", "not json"), LoginError::Malformed),
        ];
        for (response, expected) in cases {
            let (origin, server) = serve(vec![response]);
            let error = client(&origin)
                .sign_in(&identifier(), &password())
                .unwrap_err();
            assert!(
                matches!(&error, SessionError::Login(login) if *login == expected),
                "{error:?} vs {expected:?}"
            );
            // The words say nothing of the password or the answer.
            assert!(!error.to_string().contains("pass-word-secret"));
            server.join().unwrap();
        }
    }

    #[test]
    fn a_wrong_code_and_a_dead_network_are_errors_that_say_so() {
        let (origin, server) = serve(vec![
            reply("200 OK", "", TICKET),
            reply(
                "400 Bad Request",
                "",
                r#"{"code":60008,"message":"Invalid two-factor code"}"#,
            ),
        ]);
        let client = client(&origin);
        let Outcome::SecondFactor(challenge) = client.sign_in(&identifier(), &password()).unwrap()
        else {
            panic!("expected a challenge");
        };
        let code = SecondFactorCode::new("000000".to_owned()).unwrap();
        let error = client
            .second_factor(&challenge, Method::Totp, &code)
            .unwrap_err();
        assert!(matches!(
            error,
            SessionError::Login(LoginError::InvalidCode)
        ));
        server.join().unwrap();

        // Nothing listens there any more.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let gone = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let error = self::client(&gone)
            .sign_in(&identifier(), &password())
            .unwrap_err();
        assert!(
            matches!(error, SessionError::Http(HttpError::Network(_))),
            "{error:?}"
        );
    }

    #[test]
    fn signing_out_presents_the_bare_token_and_the_account_is_read_with_it() {
        let (origin, server) = serve(vec![
            reply("204 No Content", "", ""),
            reply("200 OK", "", USER),
            reply("200 OK", "", GUILDS),
            reply(
                "401 Unauthorized",
                "",
                r#"{"message":"401: Unauthorized","code":0}"#,
            ),
        ]);
        let client = client(&origin);
        let token = Token::new("the.account.token");
        client.sign_out(&token).unwrap();
        let (user, guilds) = client.session_account(&token).unwrap();
        assert_eq!(user.display_name(), "Nelly");
        assert_eq!(guilds.len(), 2);
        let error = client.session_account(&token).unwrap_err();
        assert!(
            matches!(error, SessionError::Rest(RestError::Unauthorized)),
            "{error:?}"
        );

        let seen = server.join().unwrap();
        assert!(
            seen[0].starts_with("POST /api/v9/auth/logout HTTP/1.1"),
            "{}",
            seen[0]
        );
        for request in &seen {
            let lower = request.to_ascii_lowercase();
            assert!(
                lower.contains("authorization: the.account.token\r\n"),
                "the token as it is, not a bearer: {request}"
            );
            assert!(!lower.contains("bearer"), "{request}");
        }
    }

    #[test]
    fn history_is_asked_for_with_the_bare_token_and_read() {
        let message = r#"{"id":"10","channel_id":"77","author":{"id":"2","username":"bo"},
            "content":"hello","timestamp":"2021-03-04T05:06:07+00:00"}"#;
        let (origin, server) = serve(vec![
            reply("200 OK", "", &format!("[{message}]")),
            reply(
                "403 Forbidden",
                "",
                r#"{"message":"Missing Access","code":50001}"#,
            ),
            reply("200 OK", "", "{\"not\":\"a list\"}"),
        ]);
        let client = client(&origin);
        let token = Token::new("the.account.token");
        let channel: Snowflake = "77".parse().unwrap();

        let messages = client.channel_history(&token, channel, None).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "hello");
        let error = client.channel_history(&token, channel, None).unwrap_err();
        assert!(
            matches!(error, SessionError::Rest(RestError::Refused(403))),
            "{error:?}"
        );
        let error = client
            .channel_history(&token, channel, Some(Snowflake::new(10).unwrap()))
            .unwrap_err();
        assert!(
            matches!(error, SessionError::Rest(RestError::Malformed)),
            "{error:?}"
        );

        let seen = server.join().unwrap();
        assert!(
            seen[0].starts_with("GET /api/v10/channels/77/messages?limit=50 HTTP/1.1"),
            "{}",
            seen[0]
        );
        assert!(
            seen[2].starts_with("GET /api/v10/channels/77/messages?limit=50&before=10 HTTP/1.1"),
            "older messages are asked for by the one they come before: {}",
            seen[2]
        );
        let lower = seen[0].to_ascii_lowercase();
        assert!(
            lower.contains("authorization: the.account.token\r\n"),
            "{lower}"
        );
        assert!(!lower.contains("bearer"), "{lower}");
    }

    const SENT: &str = r#"{"id":"900","channel_id":"77","author":{"id":"2","username":"bo"},
        "content":"hello there","timestamp":"2021-03-04T05:06:07+00:00","nonce":"42"}"#;

    fn id(number: u64) -> Snowflake {
        Snowflake::new(number).unwrap()
    }

    fn draft(text: &str) -> write::Draft {
        write::Draft::new(text).unwrap()
    }

    #[test]
    fn a_message_is_sent_once_with_the_bare_token_and_its_nonce() {
        let (origin, server) = serve(vec![reply("200 OK", "", SENT)]);
        let sent = client(&origin)
            .write(
                &Token::new("the.account.token"),
                &Change::send(
                    id(77),
                    &draft("hello there"),
                    Some(id(5)),
                    write::Nonce::new(42),
                ),
            )
            .unwrap()
            .expect("the message that was made");
        assert_eq!((sent.id.get(), sent.content.as_str()), (900, "hello there"));
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 1);
        let request = &seen[0];
        assert!(
            request.starts_with("POST /api/v10/channels/77/messages HTTP/1.1"),
            "{request}"
        );
        let lower = request.to_ascii_lowercase();
        assert!(
            lower.contains("authorization: the.account.token\r\n"),
            "{lower}"
        );
        assert!(!lower.contains("bearer"), "{lower}");
        assert!(lower.contains("content-type: application/json"), "{lower}");
        assert!(lower.contains("lumina/"), "it says what it is: {lower}");
        assert!(request.contains(r#""content":"hello there""#), "{request}");
        assert!(request.contains(r#""nonce":"42""#), "{request}");
        assert!(request.contains(r#""message_id":"5""#), "{request}");
    }

    #[test]
    fn an_edit_a_deletion_and_a_reaction_use_their_own_methods_and_addresses() {
        let (origin, server) = serve(vec![
            reply("200 OK", "", SENT),
            reply("204 No Content", "", ""),
            reply("204 No Content", "", ""),
            reply("204 No Content", "", ""),
        ]);
        let client = client(&origin);
        let token = Token::new("tok");
        let thumbs = lumina_discord::ReactionEmoji {
            id: None,
            name: Some("👍".to_owned()),
        };
        let edited = client
            .write(&token, &Change::edit(id(77), id(900), &draft("fixed")))
            .unwrap();
        assert!(edited.is_some());
        assert_eq!(
            client
                .write(&token, &Change::delete(id(77), id(900)))
                .unwrap(),
            None
        );
        assert_eq!(
            client
                .write(&token, &Change::react(id(77), id(900), &thumbs).unwrap())
                .unwrap(),
            None
        );
        assert_eq!(
            client
                .write(&token, &Change::unreact(id(77), id(900), &thumbs).unwrap())
                .unwrap(),
            None
        );
        let seen = server.join().unwrap();
        let heads: Vec<&str> = seen.iter().map(|r| r.lines().next().unwrap()).collect();
        assert_eq!(
            heads,
            [
                "PATCH /api/v10/channels/77/messages/900 HTTP/1.1",
                "DELETE /api/v10/channels/77/messages/900 HTTP/1.1",
                "PUT /api/v10/channels/77/messages/900/reactions/%F0%9F%91%8D/@me HTTP/1.1",
                "DELETE /api/v10/channels/77/messages/900/reactions/%F0%9F%91%8D/@me HTTP/1.1",
            ]
        );
        assert!(seen[0].contains(r#""content":"fixed""#));
    }

    #[test]
    fn a_refusal_a_wait_and_a_bad_answer_are_told_apart() {
        let (origin, server) = serve(vec![
            reply(
                "403 Forbidden",
                "",
                r#"{"message":"Missing Permissions","code":50013}"#,
            ),
            reply("404 Not Found", "", "{}"),
            reply("401 Unauthorized", "", "{}"),
            reply(
                "429 Too Many Requests",
                "Retry-After: 3\r\n",
                r#"{"retry_after":3}"#,
            ),
            reply("500 Internal Server Error", "", ""),
            reply("200 OK", "", r#"{"not":"a message"}"#),
        ]);
        let client = client(&origin);
        let token = Token::new("tok");
        let write = || client.write(&token, &Change::delete(id(77), id(900)));
        let rest_error = |result: Result<Option<Message>, SessionError>| match result {
            Err(SessionError::Rest(error)) => error,
            other => panic!("{other:?}"),
        };
        assert_eq!(rest_error(write()), RestError::Refused(403));
        assert_eq!(rest_error(write()), RestError::Refused(404));
        assert_eq!(rest_error(write()), RestError::Unauthorized);
        assert_eq!(
            rest_error(write()),
            RestError::RateLimited(Duration::from_secs(3))
        );
        assert_eq!(rest_error(write()), RestError::Server(500));
        assert_eq!(rest_error(write()), RestError::Malformed);
        assert_eq!(server.join().unwrap().len(), 6, "each was asked once");
    }

    #[test]
    fn a_write_that_fails_in_the_network_is_not_repeated() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let counter = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_millis(1500);
            let mut connections = 0;
            while std::time::Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        connections += 1;
                        stream.set_nonblocking(false).unwrap();
                        let _ = read_request(&mut stream);
                        // Close without answering.
                    }
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            }
            connections
        });
        let error = client(&origin)
            .write(
                &Token::new("tok"),
                &Change::send(id(77), &draft("once"), None, write::Nonce::new(1)),
            )
            .unwrap_err();
        assert!(
            matches!(error, SessionError::Http(HttpError::Network(_))),
            "{error:?}"
        );
        assert_eq!(counter.join().unwrap(), 1, "the request was made once");
        // The error says what went wrong and not what was being sent.
        assert!(!error.to_string().contains("once"));
    }

    #[test]
    fn a_write_is_never_followed_to_another_address() {
        let (origin, server) = serve(vec![reply(
            "307 Temporary Redirect",
            "Location: http://127.0.0.1:9/elsewhere\r\n",
            "",
        )]);
        let result = client(&origin).write(
            &Token::new("tok"),
            &Change::send(id(77), &draft("hi"), None, write::Nonce::new(1)),
        );
        // A redirect is a refusal, and the token did not go along.
        assert!(
            matches!(result, Err(SessionError::Rest(RestError::Refused(307)))),
            "{result:?}"
        );
        assert_eq!(server.join().unwrap().len(), 1);
    }
}
