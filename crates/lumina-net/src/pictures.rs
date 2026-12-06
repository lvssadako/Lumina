//! Fetching pictures from Discord's content network: avatars, server icons and
//! attached images.
//!
//! The address is a [`lumina_discord::cdn::ImageUrl`], so it is always `https`
//! on a host of Discord's content network. No credential is ever sent: there is
//! no `Authorization` header and nothing of the account in the request. Like the
//! rest of this crate it never follows a redirect, never speaks without TLS,
//! checks certificates against the bundled roots, and limits how long it waits
//! and how much it reads. What comes back is not trusted: the caller decodes it
//! with limits of its own.

use std::{fmt, time::Duration};

use lumina_discord::cdn::ImageUrl;
use thiserror::Error;
use ureq::Agent;

use crate::http::agent;

/// How long one picture may take, from start to end.
const TIMEOUT: Duration = Duration::from_secs(20);

/// The most bytes of one picture that are read; a larger one is refused.
pub const MAX_PICTURE_BYTES: u64 = 8 * 1024 * 1024;

/// Why a picture was not fetched.
#[derive(Debug, Error)]
pub enum PictureError {
    /// The connection or the exchange failed. The text is for the log.
    #[error("network problem: {0}")]
    Network(String),
    /// The picture is larger than [`MAX_PICTURE_BYTES`].
    #[error("the picture is too large")]
    TooLarge,
    /// The server did not give it: this is the status it answered with.
    #[error("the server answered {0}")]
    Status(u16),
    /// What came back does not say it is an image.
    #[error("the answer is not a picture")]
    NotAPicture,
}

/// Fetches pictures. It holds no state but a connection pool, so one can be
/// shared by every thread that fetches.
#[derive(Clone)]
pub struct PictureClient {
    agent: Agent,
    /// What stands in for `https://` and the host of an address: only a test
    /// changes it.
    origin: Option<String>,
}

impl fmt::Debug for PictureClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PictureClient").finish_non_exhaustive()
    }
}

impl Default for PictureClient {
    fn default() -> Self {
        Self::new()
    }
}

impl PictureClient {
    /// A client for Discord's content network.
    #[must_use]
    pub fn new() -> Self {
        Self {
            agent: agent(true, TIMEOUT),
            origin: None,
        }
    }

    /// A client for a server that stands in for the content network, without
    /// TLS.
    #[cfg(test)]
    fn local(origin: &str, timeout: Duration) -> Self {
        Self {
            agent: agent(false, timeout),
            origin: Some(origin.to_owned()),
        }
    }

    /// The address to ask: the picture's own, or in a test the local server's.
    fn address(&self, url: &ImageUrl) -> String {
        match &self.origin {
            None => url.as_str().to_owned(),
            Some(origin) => {
                let path = url
                    .as_str()
                    .strip_prefix("https://")
                    .and_then(|rest| rest.split_once('/'))
                    .map_or("", |(_, path)| path);
                format!("{origin}/{path}")
            }
        }
    }

    /// Fetches the picture at `url`, as the bytes the server sent.
    ///
    /// # Errors
    ///
    /// If the network fails, the server does not answer 200, the answer is not
    /// an image or is larger than [`MAX_PICTURE_BYTES`].
    pub fn fetch(&self, url: &ImageUrl) -> Result<Vec<u8>, PictureError> {
        let mut response = self
            .agent
            .get(self.address(url))
            .header("Accept", "image/png, image/jpeg, image/webp")
            .call()
            .map_err(|error| match error {
                ureq::Error::BodyExceedsLimit(_) => PictureError::TooLarge,
                other => PictureError::Network(other.to_string()),
            })?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(PictureError::Status(status));
        }
        let is_image = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                value
                    .trim_start()
                    .to_ascii_lowercase()
                    .starts_with("image/")
            });
        if !is_image {
            return Err(PictureError::NotAPicture);
        }
        let announced = response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok());
        if announced.is_some_and(|length| length > MAX_PICTURE_BYTES) {
            return Err(PictureError::TooLarge);
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_PICTURE_BYTES)
            .read_to_vec()
            .map_err(|error| match error {
                ureq::Error::BodyExceedsLimit(_) => PictureError::TooLarge,
                other => PictureError::Network(other.to_string()),
            })
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    use super::*;

    /// Answers the next connection with `response` and gives back the request.
    fn serve(response: Vec<u8>) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut data = Vec::new();
            let mut chunk = [0_u8; 512];
            while !data.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut chunk).unwrap();
                if read == 0 {
                    break;
                }
                data.extend_from_slice(&chunk[..read]);
            }
            let _ = stream.write_all(&response);
            let _ = stream.flush();
            String::from_utf8_lossy(&data).into_owned()
        });
        (origin, handle)
    }

    fn reply(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn url() -> ImageUrl {
        ImageUrl::parse("https://cdn.discordapp.com/avatars/42/abc.png?size=128").unwrap()
    }

    fn client(origin: &str) -> PictureClient {
        PictureClient::local(origin, Duration::from_secs(5))
    }

    #[test]
    fn a_picture_is_fetched_without_anything_of_the_account() {
        let bytes = b"\x89PNG not really".to_vec();
        let (origin, server) = serve(reply("200 OK", "Content-Type: image/png\r\n", &bytes));
        assert_eq!(client(&origin).fetch(&url()).unwrap(), bytes);
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(
            request.starts_with("get /avatars/42/abc.png?size=128 "),
            "{request}"
        );
        assert!(!request.contains("authorization"), "{request}");
        assert!(!request.contains("cookie"), "{request}");
        assert!(request.contains("user-agent: lumina/"), "{request}");
    }

    #[test]
    fn what_is_not_a_picture_is_refused() {
        let (origin, _) = serve(reply("200 OK", "Content-Type: text/html\r\n", b"<html>"));
        assert!(matches!(
            client(&origin).fetch(&url()),
            Err(PictureError::NotAPicture)
        ));
        let (origin, _) = serve(reply("200 OK", "", b"no type at all"));
        assert!(matches!(
            client(&origin).fetch(&url()),
            Err(PictureError::NotAPicture)
        ));
    }

    #[test]
    fn a_refusal_and_a_redirect_are_not_a_picture() {
        let (origin, _) = serve(reply("404 Not Found", "Content-Type: image/png\r\n", b""));
        assert!(matches!(
            client(&origin).fetch(&url()),
            Err(PictureError::Status(404))
        ));
        let (origin, _) = serve(reply(
            "302 Found",
            "Location: https://evil.test/x.png\r\nContent-Type: image/png\r\n",
            b"",
        ));
        assert!(matches!(
            client(&origin).fetch(&url()),
            Err(PictureError::Status(302))
        ));
    }

    #[test]
    fn a_picture_that_is_too_large_is_refused() {
        let big = vec![0_u8; usize::try_from(MAX_PICTURE_BYTES).unwrap() + 1];
        let (origin, _) = serve(reply("200 OK", "Content-Type: image/png\r\n", &big));
        assert!(matches!(
            client(&origin).fetch(&url()),
            Err(PictureError::TooLarge)
        ));
    }

    #[test]
    fn a_server_that_is_not_there_is_a_network_problem() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        assert!(matches!(
            client(&origin).fetch(&url()),
            Err(PictureError::Network(_))
        ));
    }

    #[test]
    fn the_real_client_only_asks_the_content_network() {
        let real = PictureClient::new();
        assert_eq!(real.address(&url()), url().as_str());
    }
}
