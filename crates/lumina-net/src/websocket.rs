use std::io;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use lumina_discord::GatewayUrl;
use lumina_discord::connection::{Connector, Received, Socket, SocketError};
use lumina_discord::gateway::MAX_FRAME_BYTES;
use rustls::{ClientConfig, RootCertStore};
use thiserror::Error;
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Connector as TlsConnector, Error, Message, Utf8Bytes};

/// How long opening a connection (address lookup excluded) and writing may take.
const TIMEOUT: Duration = Duration::from_secs(15);

/// The TLS setup failed, which is a bug in this build rather than a network
/// problem.
#[derive(Debug, Error)]
#[error("could not set up TLS: {0}")]
pub struct TlsSetupError(#[from] rustls::Error);

/// Opens WebSocket connections to the gateway.
#[derive(Clone)]
pub struct WebSocketConnector {
    tls: Arc<ClientConfig>,
    timeout: Duration,
}

impl std::fmt::Debug for WebSocketConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebSocketConnector")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl WebSocketConnector {
    /// A connector that trusts the bundled Mozilla roots, over TLS 1.2 and 1.3.
    ///
    /// # Errors
    ///
    /// [`TlsSetupError`] if the TLS library rejects its own defaults, which a
    /// test of this crate would have caught.
    pub fn new() -> Result<Self, TlsSetupError> {
        Ok(Self {
            tls: tls_config()?,
            timeout: TIMEOUT,
        })
    }
}

// `rustls` deprecates its `ring` provider only because it has no post-quantum
// key exchange. Lumina still picks it over `aws-lc-rs` so that building needs
// no CMake or NASM on Windows; the connection is a normal, secure TLS 1.3 or 1.2
// one either way. Revisit when the build toolchain allows `aws-lc-rs`.
#[allow(deprecated, reason = "chosen on purpose, see the comment above")]
fn tls_config() -> Result<Arc<ClientConfig>, rustls::Error> {
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(Arc::new(config))
}

impl Connector for WebSocketConnector {
    type Socket = WebSocket;

    fn connect(&mut self, url: &GatewayUrl) -> Result<WebSocket, SocketError> {
        open(&url.connect_to(), &self.tls, self.timeout)
    }
}

/// Opens a connection to `address`, `wss://` or (in tests) `ws://`.
///
/// Errors are described with their `Display` text only: some of the library's
/// errors carry the message that failed to send, and its `Debug` would show it.
fn open(
    address: &str,
    tls: &Arc<ClientConfig>,
    timeout: Duration,
) -> Result<WebSocket, SocketError> {
    let request = address
        .into_client_request()
        .map_err(|error| SocketError::new(error.to_string()))?;
    let uri = request.uri().clone();
    let host = uri
        .host()
        .ok_or_else(|| SocketError::new("the address has no host"))?;
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("wss") {
            443
        } else {
            80
        });

    let addresses = (host, port)
        .to_socket_addrs()
        .map_err(|error| SocketError::new(format!("could not look up {host}: {error}")))?;
    let mut last = SocketError::new(format!("{host} has no address"));
    let mut stream = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, timeout) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(error) => last = SocketError::new(format!("could not connect to {host}: {error}")),
        }
    }
    let stream = stream.ok_or(last)?;
    let io_error = |error: io::Error| SocketError::new(error.to_string());
    // The handshake reads and writes under these limits too.
    stream.set_read_timeout(Some(timeout)).map_err(io_error)?;
    stream.set_write_timeout(Some(timeout)).map_err(io_error)?;
    stream.set_nodelay(true).map_err(io_error)?;

    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME_BYTES))
        .max_frame_size(Some(MAX_FRAME_BYTES));
    let (inner, _response) = tungstenite::client_tls_with_config(
        request,
        stream,
        Some(config),
        Some(TlsConnector::Rustls(Arc::clone(tls))),
    )
    .map_err(|error| SocketError::new(error.to_string()))?;
    Ok(WebSocket { inner })
}

/// An open WebSocket connection.
#[derive(Debug)]
pub struct WebSocket {
    inner: tungstenite::WebSocket<MaybeTlsStream<TcpStream>>,
}

impl WebSocket {
    /// The TCP stream under the WebSocket (and the TLS, if any).
    fn tcp(&self) -> Option<&TcpStream> {
        match self.inner.get_ref() {
            MaybeTlsStream::Plain(stream) => Some(stream),
            MaybeTlsStream::Rustls(stream) => Some(stream.get_ref()),
            _ => None,
        }
    }
}

/// Whether an error only says that the time ran out.
fn timed_out(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

impl Socket for WebSocket {
    fn read(&mut self, wait: Duration) -> Result<Received, SocketError> {
        // A zero timeout is an error for a socket, and zero means "just look".
        let wait = wait.max(Duration::from_millis(1));
        self.tcp()
            .ok_or_else(|| SocketError::new("unsupported connection type"))?
            .set_read_timeout(Some(wait))
            .map_err(|error| SocketError::new(error.to_string()))?;
        match self.inner.read() {
            Ok(Message::Text(text)) => Ok(Received::Text(text.as_str().to_owned())),
            Ok(Message::Close(frame)) => {
                Ok(Received::Closed(frame.map(|frame| u16::from(frame.code))))
            }
            Ok(Message::Binary(_)) => {
                // Discord sends text when asked for JSON without compression.
                tracing::debug!("ignoring a binary message from the gateway");
                Ok(Received::Idle)
            }
            // Pings are answered by the library, and the rest is bookkeeping.
            Ok(_) => Ok(Received::Idle),
            Err(Error::Io(error)) if timed_out(&error) => Ok(Received::Idle),
            Err(Error::ConnectionClosed | Error::AlreadyClosed) => Ok(Received::Closed(None)),
            Err(error) => Err(SocketError::new(error.to_string())),
        }
    }

    fn send(&mut self, text: &str) -> Result<(), SocketError> {
        self.inner
            .send(Message::text(text))
            .map_err(|error| SocketError::new(error.to_string()))
    }

    fn close(&mut self, code: u16) {
        let frame = CloseFrame {
            code: CloseCode::from(code),
            reason: Utf8Bytes::default(),
        };
        // The connection is being dropped either way.
        let _ = self.inner.close(Some(frame));
        let _ = self.inner.flush();
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;
    use std::time::Instant;

    use lumina_discord::connection::{Cancel, Outcome, Report, SystemEnvironment, run};
    use lumina_discord::gateway::{Event, Intents};
    use lumina_discord::{Link, Stop, Token};

    use super::*;

    fn tls() -> Arc<ClientConfig> {
        tls_config().unwrap()
    }

    /// A connector that goes to a local server whatever address it is given.
    struct Local {
        address: String,
        tls: Arc<ClientConfig>,
    }

    impl Connector for Local {
        type Socket = WebSocket;

        fn connect(&mut self, _url: &GatewayUrl) -> Result<WebSocket, SocketError> {
            open(&self.address, &self.tls, Duration::from_secs(5))
        }
    }

    fn local() -> (TcpListener, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!(
            "ws://{}/?v=10&encoding=json",
            listener.local_addr().unwrap()
        );
        (listener, address)
    }

    const HELLO: &str = r#"{"op":10,"d":{"heartbeat_interval":40000}}"#;
    const READY: &str = r#"{"op":0,"s":1,"t":"READY","d":{"user":{"id":"5","username":"me"},
        "session_id":"abc","guilds":[]}}"#;

    #[test]
    fn the_connector_is_set_up_and_its_debug_shows_no_secrets() {
        let connector = WebSocketConnector::new().unwrap();
        assert!(format!("{connector:?}").starts_with("WebSocketConnector"));
    }

    #[test]
    fn text_arrives_whole_and_a_quiet_connection_is_idle_not_an_error() {
        let (listener, address) = local();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            // Say nothing for a while, then send a message in two parts of the
            // wait the client has to try again for.
            thread::sleep(Duration::from_millis(300));
            socket.send(Message::text("hello")).unwrap();
            socket.send(Message::Ping(Vec::new().into())).unwrap();
            thread::sleep(Duration::from_millis(100));
            let _ = socket.close(None);
            // Drain until the client closes.
            while socket.read().is_ok() {}
        });
        let mut client = open(&address, &tls(), Duration::from_secs(5)).unwrap();
        let started = Instant::now();
        assert_eq!(client.read(Duration::from_millis(50)), Ok(Received::Idle));
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "the wait was kept"
        );
        let mut got = None;
        for _ in 0..40 {
            match client.read(Duration::from_millis(50)).unwrap() {
                Received::Text(text) => {
                    got = Some(text);
                    break;
                }
                Received::Idle => {}
                Received::Closed(code) => panic!("closed early: {code:?}"),
            }
        }
        assert_eq!(got.as_deref(), Some("hello"));
        // A ping is not a message for the caller.
        loop {
            match client.read(Duration::from_millis(50)).unwrap() {
                Received::Idle => {}
                Received::Closed(code) => {
                    assert_eq!(code, None);
                    break;
                }
                Received::Text(text) => panic!("unexpected {text}"),
            }
        }
        client.close(1000);
        server.join().unwrap();
    }

    #[test]
    fn a_close_code_from_the_server_reaches_the_caller() {
        let (listener, address) = local();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            socket
                .close(Some(CloseFrame {
                    code: CloseCode::from(4008),
                    reason: Utf8Bytes::default(),
                }))
                .unwrap();
            let _ = socket.flush();
            let mut seen = None;
            while let Ok(message) = socket.read() {
                if let Message::Close(Some(frame)) = message {
                    seen = Some(u16::from(frame.code));
                }
            }
            seen
        });
        let mut client = open(&address, &tls(), Duration::from_secs(5)).unwrap();
        let mut closed = None;
        for _ in 0..100 {
            if let Received::Closed(code) = client.read(Duration::from_millis(50)).unwrap() {
                closed = Some(code);
                break;
            }
        }
        assert_eq!(closed, Some(Some(4008)));
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn the_code_we_close_with_reaches_the_server() {
        let (listener, address) = local();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let mut seen = None;
            while let Ok(message) = socket.read() {
                if let Message::Close(Some(frame)) = message {
                    seen = Some(u16::from(frame.code));
                }
            }
            seen
        });
        let mut client = open(&address, &tls(), Duration::from_secs(5)).unwrap();
        client.close(4000);
        drop(client);
        assert_eq!(server.join().unwrap(), Some(4000));
    }

    #[test]
    fn a_whole_session_runs_over_a_real_socket() {
        let (listener, address) = local();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            socket.send(Message::text(HELLO)).unwrap();
            // The first thing the client says is identify, with a token.
            let Message::Text(identify) = socket.read().unwrap() else {
                panic!("not text");
            };
            socket.send(Message::text(READY)).unwrap();
            let _ = socket.close(Some(CloseFrame {
                code: CloseCode::from(4004),
                reason: Utf8Bytes::default(),
            }));
            while socket.read().is_ok() {}
            identify.as_str().to_owned()
        });

        let mut link = Link::new(Token::new("test-token"), Intents::GUILDS);
        let mut connector = Local {
            address,
            tls: tls(),
        };
        let mut reports = Vec::new();
        let outcome = run(
            &mut link,
            &mut connector,
            &mut SystemEnvironment,
            &Cancel::new(),
            |report| reports.push(report),
        );
        assert_eq!(outcome, Outcome::Stopped(Stop::AuthenticationFailed));
        assert!(reports.iter().any(|r| matches!(
            r,
            Report::Event(Event::Ready(ready)) if ready.user.display_name() == "me"
        )));
        let identify = server.join().unwrap();
        assert!(identify.contains(r#""op":2"#) && identify.contains("test-token"));
        // And the credential does not show in anything printable.
        assert!(!format!("{reports:?}").contains("test-token"));
        assert!(!format!("{link:?}").contains("test-token"));
    }

    #[test]
    fn a_zero_wait_only_looks() {
        let (listener, address) = local();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            while socket.read().is_ok() {}
        });
        let mut client = open(&address, &tls(), Duration::from_secs(5)).unwrap();
        assert_eq!(client.read(Duration::ZERO), Ok(Received::Idle));
        client.close(1000);
        server.join().unwrap();
    }

    #[test]
    fn a_message_over_the_cap_is_an_error_not_an_allocation() {
        let (listener, address) = local();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let big = "x".repeat(MAX_FRAME_BYTES + 1);
            let _ = socket.send(Message::text(big));
            while socket.read().is_ok() {}
        });
        let mut client = open(&address, &tls(), Duration::from_secs(5)).unwrap();
        let mut result = Ok(Received::Idle);
        for _ in 0..200 {
            result = client.read(Duration::from_millis(100));
            if !matches!(result, Ok(Received::Idle)) {
                break;
            }
        }
        assert!(result.is_err(), "{result:?}");
        client.close(1000);
        drop(client);
        server.join().unwrap();
    }

    #[test]
    fn nobody_listening_is_an_error_not_a_hang() {
        let (listener, address) = local();
        drop(listener);
        let error = open(&address, &tls(), Duration::from_secs(5)).unwrap_err();
        assert!(error.to_string().contains("could not connect"), "{error}");
    }

    #[test]
    fn a_server_that_never_answers_the_handshake_times_out() {
        let (listener, address) = local();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            thread::sleep(Duration::from_millis(800));
            drop(stream);
        });
        let started = Instant::now();
        let error = open(&address, &tls(), Duration::from_millis(200)).unwrap_err();
        assert!(started.elapsed() < Duration::from_millis(750), "{error}");
        server.join().unwrap();
    }

    #[test]
    fn a_secure_address_is_never_spoken_in_the_clear() {
        // A server that does not speak TLS answers a `wss://` client with plain
        // text. The client must give up, not carry on unencrypted.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!(
            "wss://{}/?v=10&encoding=json",
            listener.local_addr().unwrap()
        );
        let server = thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            let mut first = [0_u8; 64];
            let _ = stream.read(&mut first);
            let _ =
                stream.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n");
            // What the client sent first was a TLS hello, not an HTTP request.
            first[0]
        });
        let result = open(&address, &tls(), Duration::from_secs(5));
        assert!(result.is_err());
        assert_eq!(server.join().unwrap(), 0x16, "a TLS handshake record");
    }

    #[test]
    fn addresses_that_are_not_addresses_are_errors() {
        for address in ["", "not a url", "wss://", "http://127.0.0.1/"] {
            assert!(
                open(address, &tls(), Duration::from_millis(200)).is_err(),
                "{address:?}"
            );
        }
    }

    #[test]
    fn errors_never_repeat_what_was_being_sent() {
        // A connection that is gone: sending the identify fails, and the error
        // says why without the text.
        let (listener, address) = local();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let socket = tungstenite::accept(stream).unwrap();
            drop(socket);
        });
        let mut client = open(&address, &tls(), Duration::from_secs(5)).unwrap();
        server.join().unwrap();
        let secret = r#"{"op":2,"d":{"token":"super-secret-token"}}"#;
        let mut failure = None;
        for _ in 0..200 {
            if let Err(error) = client.send(secret) {
                failure = Some(error);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let error = failure.expect("writing to a closed connection fails");
        assert!(!error.to_string().contains("super-secret-token"));
        assert!(!format!("{error:?}").contains("super-secret-token"));
    }
}
