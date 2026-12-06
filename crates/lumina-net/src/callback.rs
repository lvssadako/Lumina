use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use lumina_discord::Token;
use lumina_discord::connection::Cancel;
use lumina_discord::oauth::{self, CallbackError, Login, REDIRECT_PORTS};
use thiserror::Error;

/// How long one browser connection may take to say its first line.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);
/// How often the listener looks for a new connection or a request to stop.
const POLL: Duration = Duration::from_millis(50);

/// Why the listener could not be opened.
#[derive(Debug, Error)]
pub enum BindError {
    /// Every registered port is taken by something else.
    #[error("none of the ports Lumina signs in on is free")]
    NoFreePort,
}

/// Why waiting for the browser ended without a code.
#[derive(Debug, Error)]
pub enum WaitError {
    /// The user closed the sign-in.
    #[error("sign-in was cancelled")]
    Cancelled,
    /// The browser did not come back in time.
    #[error("the browser did not come back in time")]
    TimedOut,
    /// The browser came back without a code: the user said no, or Discord could
    /// not go on.
    #[error(transparent)]
    Refused(#[from] CallbackError),
    /// The listening socket failed.
    #[error("the listening socket failed: {0}")]
    Io(String),
}

/// A listener for the browser's return from Discord's login page, on this
/// computer's loopback address and nowhere else.
#[derive(Debug)]
pub struct CallbackServer {
    listener: TcpListener,
    port: u16,
}

impl CallbackServer {
    /// Listens on the first free port of [`REDIRECT_PORTS`], on `127.0.0.1`
    /// only: nothing outside this computer can reach it.
    ///
    /// # Errors
    ///
    /// [`BindError::NoFreePort`] if every one is taken.
    pub fn bind() -> Result<Self, BindError> {
        for port in REDIRECT_PORTS {
            if let Ok(server) = Self::bind_to(port) {
                return Ok(server);
            }
        }
        Err(BindError::NoFreePort)
    }

    fn bind_to(port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener, port })
    }

    /// The port that is open: the one to make the [`Login`] with.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Waits for the browser to bring back the code of `login`.
    ///
    /// Requests that are not the real return (a browser asking for an icon,
    /// something probing the port, an answer with the wrong `state`) are turned
    /// away and the wait goes on: only the user can end the sign-in, by
    /// answering Discord's page, by `cancel` or by `timeout`.
    ///
    /// # Errors
    ///
    /// [`WaitError`] if the user cancelled, the time ran out, Discord's page
    /// came back without a code, or the socket failed.
    pub fn wait(
        &self,
        login: &Login,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Result<Token, WaitError> {
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.is_cancelled() {
                return Err(WaitError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(WaitError::TimedOut);
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(outcome) = answer(stream, login) {
                        return outcome;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(POLL);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(WaitError::Io(error.to_string())),
            }
        }
    }
}

/// Reads the first line from one browser connection and answers it. `Some` if
/// that ends the sign-in.
fn answer(mut stream: TcpStream, login: &Login) -> Option<Result<Token, WaitError>> {
    // Accepted sockets can inherit the listener's non-blocking mode.
    if stream.set_nonblocking(false).is_err()
        || stream.set_read_timeout(Some(CLIENT_TIMEOUT)).is_err()
        || stream.set_write_timeout(Some(CLIENT_TIMEOUT)).is_err()
    {
        return None;
    }
    let line = read_line(&stream);
    let result = login.accept(&line);
    let (status, page, outcome) = match result {
        Ok(code) => (
            "200 OK",
            "Signed in. You can close this tab and go back to Lumina.",
            Some(Ok(code)),
        ),
        Err(CallbackError::NotTheCallback) => ("404 Not Found", "Not found.", None),
        // Someone else's answer: not this sign-in's to end.
        Err(CallbackError::WrongState) => {
            ("400 Bad Request", "This answer is not for Lumina.", None)
        }
        Err(refusal) => (
            "400 Bad Request",
            "Sign-in was not completed. You can close this tab and go back to Lumina.",
            Some(Err(WaitError::Refused(refusal))),
        ),
    };
    respond(&mut stream, status, page);
    outcome
}

/// The first line of the request, up to [`oauth::MAX_REQUEST_LINE`] bytes. An
/// unreadable line is empty, which is not the callback.
fn read_line(stream: &TcpStream) -> String {
    let limit = u64::try_from(oauth::MAX_REQUEST_LINE + 1).unwrap_or(u64::MAX);
    let mut line = String::new();
    let mut reader = BufReader::new(stream).take(limit);
    match reader.read_line(&mut line) {
        Ok(_) => line,
        Err(_) => String::new(),
    }
}

/// Sends a small page that loads nothing and is kept out of caches, then closes
/// the connection nicely.
fn respond(stream: &mut TcpStream, status: &str, message: &str) {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Lumina</title>\
         <body style=\"font-family:sans-serif;margin:3em\"><p>{message}</p>"
    );
    let head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    if stream.write_all(head.as_bytes()).is_err() || stream.write_all(body.as_bytes()).is_err() {
        return;
    }
    let _ = stream.flush();
    // Closing with unread request data would reset the connection, and the
    // browser could show an error instead of the page.
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let mut sink = [0_u8; 4096];
    let _ = stream.read(&mut sink);
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard};
    use std::thread;

    use lumina_discord::Snowflake;

    use super::*;

    /// The ports are shared by everything in the process, and one test takes
    /// them all, so the tests that open them take turns.
    fn serial() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn login(server: &CallbackServer) -> Login {
        Login::new(
            Snowflake::new(1_234_567_890_123_456_789).unwrap(),
            server.port(),
            [3; 48],
        )
        .unwrap()
    }

    /// What a browser does: connect, send a request line, read the answer.
    fn browser(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        answer
    }

    /// The state of the login, read back out of its address.
    fn state_of(login: &Login) -> String {
        let url = login.url();
        let start = url.find("state=").unwrap() + "state=".len();
        url[start..].split('&').next().unwrap().to_owned()
    }

    fn real_return(login: &Login) -> String {
        format!(
            "GET /callback?code=the-code&state={}&iss=https%3A%2F%2Fdiscord.com HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            state_of(login)
        )
    }

    #[test]
    fn it_listens_on_the_loopback_address_only() {
        let _serial = serial();
        let server = CallbackServer::bind().unwrap();
        let address = server.listener.local_addr().unwrap();
        assert!(address.ip().is_loopback());
        assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
        assert!(REDIRECT_PORTS.contains(&server.port()));
    }

    #[test]
    fn a_taken_port_is_skipped_and_when_all_are_taken_it_says_so() {
        let _serial = serial();
        // Other tests may hold some of these ports for a moment: take what is
        // free, and check the rule with what we hold.
        let mut held = Vec::new();
        while let Ok(server) = CallbackServer::bind() {
            held.push(server);
        }
        assert!(matches!(CallbackServer::bind(), Err(BindError::NoFreePort)));
        let ports: Vec<u16> = held.iter().map(CallbackServer::port).collect();
        let mut sorted = ports.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ports.len(), "no port is given out twice");
        assert!(ports.iter().all(|port| REDIRECT_PORTS.contains(port)));
    }

    #[test]
    fn the_real_return_gives_the_code_and_a_page_that_loads_nothing() {
        let _serial = serial();
        let server = CallbackServer::bind().unwrap();
        let login = login(&server);
        let port = server.port();
        let request = real_return(&login);
        let page = thread::spawn(move || browser(port, &request));
        let code = server
            .wait(&login, Duration::from_secs(10), &Cancel::new())
            .unwrap();
        assert_eq!(code.expose(), "the-code");
        let page = page.join().unwrap();
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.contains("Signed in"));
        assert!(page.contains("Cache-Control: no-store"));
        assert!(page.contains("Referrer-Policy: no-referrer"));
        assert!(page.contains("default-src 'none'"));
        assert!(!page.contains("the-code"), "the code is not echoed back");
    }

    #[test]
    fn requests_that_are_not_the_return_do_not_end_the_wait() {
        let _serial = serial();
        let server = CallbackServer::bind().unwrap();
        let login = login(&server);
        let port = server.port();
        let real = real_return(&login);
        let browser_side = thread::spawn(move || {
            let icon = browser(port, "GET /favicon.ico HTTP/1.1\r\n\r\n");
            let junk = browser(port, "\u{0}\u{1}garbage\r\n");
            let long = browser(
                port,
                &format!("GET /callback?{} HTTP/1.1\r\n", "a".repeat(10_000)),
            );
            let stranger = browser(
                port,
                "GET /callback?code=evil&state=not-ours HTTP/1.1\r\n\r\n",
            );
            let page = browser(port, &real);
            (icon, junk, long, stranger, page)
        });
        let code = server
            .wait(&login, Duration::from_secs(10), &Cancel::new())
            .unwrap();
        assert_eq!(code.expose(), "the-code");
        let (icon, junk, long, stranger, page) = browser_side.join().unwrap();
        assert!(icon.starts_with("HTTP/1.1 404"));
        assert!(junk.starts_with("HTTP/1.1 404"));
        assert!(long.starts_with("HTTP/1.1 404"));
        assert!(stranger.starts_with("HTTP/1.1 400"));
        assert!(page.starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn saying_no_ends_the_wait_with_a_refusal_and_a_polite_page() {
        let _serial = serial();
        let server = CallbackServer::bind().unwrap();
        let login = login(&server);
        let port = server.port();
        let request = format!(
            "GET /callback?error=access_denied&state={} HTTP/1.1\r\n\r\n",
            state_of(&login)
        );
        let page = thread::spawn(move || browser(port, &request));
        let error = server
            .wait(&login, Duration::from_secs(10), &Cancel::new())
            .unwrap_err();
        assert!(
            matches!(&error, WaitError::Refused(CallbackError::Refused(why)) if why == "access_denied"),
            "{error:?}"
        );
        let page = page.join().unwrap();
        assert!(
            page.starts_with("HTTP/1.1 400") && page.contains("not completed"),
            "{page}"
        );
    }

    #[test]
    fn a_silent_connection_does_not_block_the_real_one_for_long() {
        let _serial = serial();
        let server = CallbackServer::bind().unwrap();
        let login = login(&server);
        let port = server.port();
        let request = real_return(&login);
        let started = Instant::now();
        let client = thread::spawn(move || {
            // Something connects and says nothing.
            let _silent = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            thread::sleep(Duration::from_millis(100));
            browser(port, &request)
        });
        let code = server
            .wait(&login, Duration::from_secs(10), &Cancel::new())
            .unwrap();
        assert_eq!(code.expose(), "the-code");
        // The silent one is given up on after the client timeout, not waited
        // for forever, and the real one is answered.
        let page = client.join().unwrap();
        assert!(page.starts_with("HTTP/1.1 200"), "{page}");
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn nothing_coming_back_times_out_and_cancelling_stops_at_once() {
        let _serial = serial();
        let server = CallbackServer::bind().unwrap();
        let login = login(&server);
        let started = Instant::now();
        let error = server
            .wait(&login, Duration::from_millis(200), &Cancel::new())
            .unwrap_err();
        assert!(matches!(error, WaitError::TimedOut), "{error:?}");
        assert!(started.elapsed() < Duration::from_secs(2));

        let cancel = Cancel::new();
        let other = cancel.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            other.cancel();
        });
        let started = Instant::now();
        let error = server
            .wait(&login, Duration::from_secs(60), &cancel)
            .unwrap_err();
        assert!(matches!(error, WaitError::Cancelled), "{error:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
