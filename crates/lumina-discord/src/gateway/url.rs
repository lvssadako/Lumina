use thiserror::Error;

/// The gateway version Lumina speaks.
pub const API_VERSION: u8 = 10;

/// Where a gateway connection goes: always `wss://` and always a host of
/// `discord.gg`.
///
/// Discord tells a client, in the ready message, which address to use to resume
/// the session. The client sends its credential there, so the address is
/// untrusted input and is checked rather than used as it comes.
///
/// ```
/// use lumina_discord::GatewayUrl;
///
/// let url = GatewayUrl::parse("wss://gateway-us-east1-b.discord.gg").unwrap();
/// assert_eq!(
///     url.connect_to(),
///     "wss://gateway-us-east1-b.discord.gg/?v=10&encoding=json"
/// );
/// assert!(GatewayUrl::parse("ws://gateway.discord.gg").is_err());
/// assert!(GatewayUrl::parse("wss://discord.gg.example.com").is_err());
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayUrl {
    host: String,
}

/// Why an address is not a [`GatewayUrl`].
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum GatewayUrlError {
    /// Not `wss://`: an unencrypted or different scheme.
    #[error("the gateway address must start with wss://")]
    NotSecure,
    /// No host, or one with characters a host name does not have (a user name,
    /// a port, spaces).
    #[error("the gateway address has no plain host name")]
    BadHost,
    /// A host outside `discord.gg`.
    #[error("the gateway address is not on discord.gg")]
    ForeignHost,
}

impl GatewayUrl {
    /// The host of the default gateway.
    const DEFAULT_HOST: &'static str = "gateway.discord.gg";

    /// The domain every gateway host is in.
    const DOMAIN: &'static str = "discord.gg";

    /// Checks an address Discord (or a settings file) gave. Anything after the
    /// host (a path, a query) is dropped: [`GatewayUrl::connect_to`] adds the
    /// parts Lumina needs.
    ///
    /// # Errors
    ///
    /// [`GatewayUrlError`] if the address is not `wss://`, has no plain host
    /// name, or is not a host of `discord.gg`.
    pub fn parse(address: &str) -> Result<Self, GatewayUrlError> {
        let rest = address
            .strip_prefix("wss://")
            .ok_or(GatewayUrlError::NotSecure)?;
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let host = rest[..end].to_ascii_lowercase();
        let plain = !host.is_empty()
            && host.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-.".contains(&byte)
            })
            && !host.starts_with(['.', '-'])
            && !host.contains("..");
        if !plain {
            return Err(GatewayUrlError::BadHost);
        }
        let in_domain = host == Self::DOMAIN
            || host
                .strip_suffix(Self::DOMAIN)
                .is_some_and(|front| front.ends_with('.'));
        if in_domain {
            Ok(Self { host })
        } else {
            Err(GatewayUrlError::ForeignHost)
        }
    }

    /// The gateway to use when there is no session to resume.
    #[must_use]
    pub fn standard() -> Self {
        Self {
            host: Self::DEFAULT_HOST.to_owned(),
        }
    }

    /// The host name.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The full address to open: this host, [`API_VERSION`] and JSON messages.
    #[must_use]
    pub fn connect_to(&self) -> String {
        format!("wss://{}/?v={API_VERSION}&encoding=json", self.host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_gateway_is_valid_by_its_own_rules() {
        let standard = GatewayUrl::standard();
        assert_eq!(
            GatewayUrl::parse(&format!("wss://{}", standard.host())),
            Ok(standard.clone())
        );
        assert_eq!(
            standard.connect_to(),
            "wss://gateway.discord.gg/?v=10&encoding=json"
        );
    }

    #[test]
    fn hosts_of_discord_gg_are_accepted_whatever_follows() {
        for address in [
            "wss://gateway-us-east1-b.discord.gg",
            "wss://gateway-us-east1-b.discord.gg/",
            "wss://gateway-us-east1-b.discord.gg/?v=9&encoding=etf",
            "wss://gateway-us-east1-b.discord.gg#frag",
            "wss://GATEWAY-US-EAST1-B.DISCORD.GG",
            "wss://discord.gg",
        ] {
            let url = GatewayUrl::parse(address).unwrap_or_else(|e| panic!("{address}: {e}"));
            assert!(url.host().ends_with("discord.gg"), "{address}");
            assert!(!url.host().contains('/'));
            assert_eq!(url.host(), url.host().to_ascii_lowercase());
        }
    }

    #[test]
    fn only_the_host_is_kept() {
        let url = GatewayUrl::parse("wss://a.discord.gg/evil?x=1").unwrap();
        assert_eq!(url.connect_to(), "wss://a.discord.gg/?v=10&encoding=json");
    }

    #[test]
    fn an_unencrypted_or_other_scheme_is_refused() {
        for address in [
            "ws://a.discord.gg",
            "https://a.discord.gg",
            "a.discord.gg",
            "",
            "WSS://a.discord.gg",
        ] {
            assert_eq!(
                GatewayUrl::parse(address),
                Err(GatewayUrlError::NotSecure),
                "{address:?}"
            );
        }
    }

    #[test]
    fn hosts_that_only_look_like_discord_are_refused() {
        for address in [
            "wss://discord.gg.example.com",
            "wss://evildiscord.gg",
            "wss://example.com/discord.gg",
            "wss://example.com?discord.gg",
            "wss://notdiscord.gg",
            "wss://gateway.discord.gg.evil.net",
        ] {
            assert_eq!(
                GatewayUrl::parse(address),
                Err(GatewayUrlError::ForeignHost),
                "{address:?}"
            );
        }
    }

    #[test]
    fn credentials_ports_spaces_and_empty_hosts_are_refused() {
        for address in [
            "wss://user@a.discord.gg",
            "wss://user:pw@a.discord.gg",
            "wss://a.discord.gg:8443",
            "wss://a.discord.gg ",
            "wss:// a.discord.gg",
            "wss://",
            "wss:///x",
            "wss://.discord.gg",
            "wss://-a.discord.gg",
            "wss://a..discord.gg",
            "wss://a_b.discord.gg",
            "wss://\u{e1}.discord.gg",
            "wss://a.discord.gg\u{0}",
        ] {
            assert_eq!(
                GatewayUrl::parse(address),
                Err(GatewayUrlError::BadHost),
                "{address:?}"
            );
        }
    }
}
