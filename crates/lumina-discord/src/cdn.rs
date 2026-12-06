//! Addresses of pictures on Discord's content network: avatars, server icons
//! and attached images.
//!
//! No network here. An [`ImageUrl`] is an address that has been checked, so that
//! whatever fetches it cannot be led anywhere else by the text of a message: it
//! is `https`, its host is one of [`HOSTS`] (no user name, no port), and it has
//! no characters that mean anything to a shell, a page or a path. The ids and
//! hashes that go into the addresses Lumina builds itself are checked too,
//! because they come from untrusted JSON.
//!
//! The content network is the one place Lumina asks for a picture. It is never
//! sent a token: pictures need none.

use std::fmt;

use thiserror::Error;

use crate::Snowflake;

/// The hosts pictures are fetched from, and the only ones an [`ImageUrl`] can
/// have: Discord's content network, its media proxy and the two hosts it
/// proxies the pictures of links through (so that a site never sees who looks
/// at its picture).
pub const HOSTS: [&str; 4] = [
    "cdn.discordapp.com",
    "media.discordapp.net",
    "images-ext-1.discordapp.net",
    "images-ext-2.discordapp.net",
];

/// The longest address that is accepted. Real ones, with the signature of an
/// attachment, are a few hundred characters.
pub const MAX_LEN: usize = 2048;

/// The size, in pixels, asked of Discord for avatars and icons: a power of two,
/// at least twice what is drawn so that they stay sharp on a dense screen.
pub const SMALL: u16 = 128;

/// Why an address is not an [`ImageUrl`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ImageUrlError {
    /// It is longer than [`MAX_LEN`].
    #[error("the address is too long")]
    TooLong,
    /// It does not start with `https://`.
    #[error("the address is not an https address")]
    NotHttps,
    /// Its host is not one of Discord's content hosts, or has a user name or a
    /// port.
    #[error("the address is not on Discord's content network")]
    WrongHost,
    /// It has no path, or characters that are not allowed, or a `..`.
    #[error("the address is not well formed")]
    Malformed,
}

/// The address of a picture on Discord's content network.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImageUrl(String);

impl ImageUrl {
    /// Checks `address`.
    ///
    /// # Errors
    ///
    /// If it is not `https` on one of [`HOSTS`], is longer than [`MAX_LEN`], or
    /// is not made of plain address characters.
    pub fn parse(address: &str) -> Result<Self, ImageUrlError> {
        if address.len() > MAX_LEN {
            return Err(ImageUrlError::TooLong);
        }
        let rest = address
            .strip_prefix("https://")
            .ok_or(ImageUrlError::NotHttps)?;
        let (host, path) = rest.split_once('/').ok_or(ImageUrlError::Malformed)?;
        if !HOSTS.contains(&host) {
            return Err(ImageUrlError::WrongHost);
        }
        let (path, query) = match path.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (path, None),
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~' | '%');
        let path_ok = !path.is_empty()
            && path
                .split('/')
                .all(|part| part != ".." && part != "." && part.chars().all(plain));
        let query_ok = query.is_none_or(|query| {
            query
                .chars()
                .all(|c| plain(c) || matches!(c, '=' | '&' | ':' | ',' | '+'))
        });
        if !path_ok || !query_ok {
            return Err(ImageUrlError::Malformed);
        }
        Ok(Self(address.to_owned()))
    }

    /// The address.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What follows the host: the path and the query, starting with `/`.
    #[must_use]
    pub fn path(&self) -> &str {
        self.0
            .strip_prefix("https://")
            .and_then(|rest| rest.find('/').map(|at| &rest[at..]))
            .unwrap_or_default()
    }

    /// The host, one of [`HOSTS`].
    #[must_use]
    pub fn host(&self) -> &str {
        self.0
            .strip_prefix("https://")
            .and_then(|rest| rest.split('/').next())
            .unwrap_or_default()
    }
}

impl fmt::Debug for ImageUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The query of an attachment holds a signature that expires, which is
        // not for a log.
        let shown = self.0.split('?').next().unwrap_or_default();
        f.debug_tuple("ImageUrl").field(&shown).finish()
    }
}

/// Whether `hash` is what Discord calls the hash of an image: hexadecimal,
/// with `a_` in front if it is animated.
fn is_hash(hash: &str) -> bool {
    let digits = hash.strip_prefix("a_").unwrap_or(hash);
    (1..=64).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_hexdigit())
}

/// The still picture of an avatar, [`SMALL`] pixels square. An animated avatar
/// gives its first frame. `None` if the hash is not one.
#[must_use]
pub fn avatar(user: Snowflake, hash: &str) -> Option<ImageUrl> {
    is_hash(hash)
        .then(|| {
            ImageUrl::parse(&format!(
                "https://cdn.discordapp.com/avatars/{user}/{hash}.png?size={SMALL}"
            ))
            .ok()
        })
        .flatten()
}

/// The still picture of a server's icon, [`SMALL`] pixels square. `None` if the
/// hash is not one.
#[must_use]
pub fn icon(guild: Snowflake, hash: &str) -> Option<ImageUrl> {
    is_hash(hash)
        .then(|| {
            ImageUrl::parse(&format!(
                "https://cdn.discordapp.com/icons/{guild}/{hash}.png?size={SMALL}"
            ))
            .ok()
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(number: u64) -> Snowflake {
        Snowflake::new(number).unwrap()
    }

    #[test]
    fn addresses_on_the_content_network_are_taken() {
        for address in [
            "https://cdn.discordapp.com/attachments/1/2/cat.png",
            "https://cdn.discordapp.com/attachments/1/2/cat.png?ex=65a&is=65b&hm=abc123&",
            "https://media.discordapp.net/attachments/1/2/cat.png?width=400&height=300",
            "https://cdn.discordapp.com/attachments/1/2/my%20cat.png",
            "https://cdn.discordapp.com/avatars/1/abcdef.png?size=128",
            "https://images-ext-1.discordapp.net/external/Zx9-_k/https/example.com/a.png",
            "https://images-ext-2.discordapp.net/external/Zx9-_k/https/example.com/a.png?width=400&height=300",
        ] {
            let url = ImageUrl::parse(address).unwrap();
            assert_eq!(url.as_str(), address);
            assert!(HOSTS.contains(&url.host()), "{address}");
            assert!(url.path().starts_with('/'), "{address}");
            assert_eq!(
                format!("https://{}{}", url.host(), url.path()),
                address,
                "the host and the path make the address"
            );
        }
    }

    #[test]
    fn anything_else_is_refused() {
        let cases = [
            ("http://cdn.discordapp.com/a.png", ImageUrlError::NotHttps),
            ("//cdn.discordapp.com/a.png", ImageUrlError::NotHttps),
            ("ftp://cdn.discordapp.com/a.png", ImageUrlError::NotHttps),
            ("HTTPS://cdn.discordapp.com/a.png", ImageUrlError::NotHttps),
            ("https://example.com/a.png", ImageUrlError::WrongHost),
            ("https://discordapp.com/a.png", ImageUrlError::WrongHost),
            ("https://discord.com/a.png", ImageUrlError::WrongHost),
            (
                "https://cdn.discordapp.com.evil.test/a.png",
                ImageUrlError::WrongHost,
            ),
            (
                "https://evil.test/cdn.discordapp.com/a.png",
                ImageUrlError::WrongHost,
            ),
            (
                "https://cdn.discordapp.com@evil.test/a.png",
                ImageUrlError::WrongHost,
            ),
            (
                "https://evil.test@cdn.discordapp.com/a.png",
                ImageUrlError::WrongHost,
            ),
            (
                "https://cdn.discordapp.com:8443/a.png",
                ImageUrlError::WrongHost,
            ),
            ("https://127.0.0.1/a.png", ImageUrlError::WrongHost),
            (
                "https://images-ext-3.discordapp.net/a.png",
                ImageUrlError::WrongHost,
            ),
            (
                "https://images-ext-1.discordapp.net.evil.test/a.png",
                ImageUrlError::WrongHost,
            ),
            (
                "https://external.discordapp.net/a.png",
                ImageUrlError::WrongHost,
            ),
            ("https://cdn.discordapp.com", ImageUrlError::Malformed),
            ("https://cdn.discordapp.com/", ImageUrlError::Malformed),
            (
                "https://cdn.discordapp.com/a/../b.png",
                ImageUrlError::Malformed,
            ),
            (
                "https://cdn.discordapp.com/a b.png",
                ImageUrlError::Malformed,
            ),
            (
                "https://cdn.discordapp.com/a.png\n",
                ImageUrlError::Malformed,
            ),
            (
                "https://cdn.discordapp.com/a.png#x",
                ImageUrlError::Malformed,
            ),
            (
                "https://cdn.discordapp.com/a\\b.png",
                ImageUrlError::Malformed,
            ),
            (
                "https://cdn.discordapp.com/a.png?x=<",
                ImageUrlError::Malformed,
            ),
            (
                "https://cdn.discordapp.com/\u{e9}.png",
                ImageUrlError::Malformed,
            ),
            ("", ImageUrlError::NotHttps),
        ];
        for (address, why) in cases {
            assert_eq!(ImageUrl::parse(address), Err(why), "{address:?}");
        }
        let long = format!("https://cdn.discordapp.com/{}", "a".repeat(MAX_LEN));
        assert_eq!(ImageUrl::parse(&long), Err(ImageUrlError::TooLong));
    }

    #[test]
    fn avatars_and_icons_are_built_from_checked_parts() {
        assert_eq!(
            avatar(id(42), "a1b2c3").unwrap().as_str(),
            "https://cdn.discordapp.com/avatars/42/a1b2c3.png?size=128"
        );
        assert_eq!(
            avatar(id(42), "a_a1b2c3").unwrap().as_str(),
            "https://cdn.discordapp.com/avatars/42/a_a1b2c3.png?size=128"
        );
        assert_eq!(
            icon(id(7), "0f").unwrap().as_str(),
            "https://cdn.discordapp.com/icons/7/0f.png?size=128"
        );
        for hash in [
            "",
            "a_",
            "../x",
            "abc/def",
            "abc.png?size=1&x=",
            "xyz",
            "ab cd",
            "ab\ncd",
            &"a".repeat(65),
            "A_b",
        ] {
            assert_eq!(avatar(id(1), hash), None, "{hash:?}");
            assert_eq!(icon(id(1), hash), None, "{hash:?}");
        }
    }

    #[test]
    fn the_signature_of_an_address_is_not_printed() {
        let url =
            ImageUrl::parse("https://cdn.discordapp.com/attachments/1/2/a.png?ex=1&hm=secret")
                .unwrap();
        let printed = format!("{url:?}");
        assert!(printed.contains("a.png"));
        assert!(!printed.contains("secret"), "{printed}");
    }
}
