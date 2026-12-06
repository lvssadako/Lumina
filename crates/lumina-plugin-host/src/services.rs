//! What a plugin is allowed to ask of the application.
//!
//! [`Services`] is the other side of the host functions. The runtime decides
//! *whether* a plugin may call one (its permission, the user's action, the
//! rate, the sizes); the application, which implements the trait, decides what
//! the call *does*. Every plugin gets a `Services` of its own, so what one
//! plugin stores or shows is never reachable from another.
//!
//! Nothing here can reach a credential: there is no function for it, and this
//! crate does not depend on the Discord layer.

use std::fmt;

use thiserror::Error;

/// How serious a line of a plugin's log is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    /// Something went wrong.
    Error,
    /// Something is odd.
    Warn,
    /// Something happened.
    Info,
    /// For the plugin's author.
    Debug,
}

impl LogLevel {
    /// The level a plugin's number stands for.
    pub(crate) fn from_code(level: i32) -> Option<Self> {
        match level {
            0 => Some(Self::Error),
            1 => Some(Self::Warn),
            2 => Some(Self::Info),
            3 => Some(Self::Debug),
            _ => None,
        }
    }
}

/// Why the application could not do what a plugin asked. The plugin only
/// learns that it failed; the words are for the log.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("{0}")]
pub struct ServiceError(pub String);

impl ServiceError {
    /// The error for something this build of the application does not offer.
    #[must_use]
    pub fn unsupported(what: &str) -> Self {
        Self(format!("{what} is not available"))
    }
}

/// The application's side of the host functions.
///
/// Every method has a default that refuses (and `log` writes to the application's
/// log), so an implementation offers only what it means to.
///
/// The runtime has already checked the permission and the shape of the call by
/// the time a method runs, but nothing about whether the call is a good idea:
/// that is the application's to judge. In particular, `send_message` sends *as
/// the user*: do it only to the channel the user has open.
pub trait Services: Send {
    /// A line from the plugin's log. The text is the plugin's own and may hold
    /// anything: never use it as a format string or in a command.
    fn log(&mut self, level: LogLevel, text: &str) {
        match level {
            LogLevel::Error => tracing::error!(plugin = ?text, "plugin log"),
            LogLevel::Warn => tracing::warn!(plugin = ?text, "plugin log"),
            LogLevel::Info => tracing::info!(plugin = ?text, "plugin log"),
            LogLevel::Debug => tracing::debug!(plugin = ?text, "plugin log"),
        }
    }

    /// `messages.send`: sends `text` as the user. Called only while the plugin
    /// handles something the user just did.
    ///
    /// # Errors
    ///
    /// If the message could not be sent or this build does not send for plugins.
    fn send_message(&mut self, _text: &str) -> Result<(), ServiceError> {
        Err(ServiceError::unsupported("sending messages"))
    }

    /// `storage`: the value under `key` in the plugin's own private storage.
    ///
    /// # Errors
    ///
    /// If the storage could not be read.
    fn storage_get(&mut self, _key: &str) -> Result<Option<Vec<u8>>, ServiceError> {
        Err(ServiceError::unsupported("storage"))
    }

    /// `storage`: keeps `value` under `key` in the plugin's own private storage.
    /// The application sets how much one plugin may keep.
    ///
    /// # Errors
    ///
    /// If it could not be kept or the plugin is over its share.
    fn storage_set(&mut self, _key: &str, _value: &[u8]) -> Result<(), ServiceError> {
        Err(ServiceError::unsupported("storage"))
    }

    /// `ui.panels`: replaces the text of the plugin's own panel.
    ///
    /// # Errors
    ///
    /// If the panel could not be updated.
    fn set_panel(&mut self, _text: &str) -> Result<(), ServiceError> {
        Err(ServiceError::unsupported("panels"))
    }

    /// `ui.style`: sets the accent colour, `rgb` being `0xRRGGBB`.
    ///
    /// # Errors
    ///
    /// If the style could not be applied.
    fn set_accent(&mut self, _rgb: u32) -> Result<(), ServiceError> {
        Err(ServiceError::unsupported("styling"))
    }

    /// `notifications`: shows a desktop notification from the plugin.
    ///
    /// # Errors
    ///
    /// If it could not be shown.
    fn notify(&mut self, _text: &str) -> Result<(), ServiceError> {
        Err(ServiceError::unsupported("notifications"))
    }

    /// `network`: fetches `url` for the plugin, with the plugin's own request
    /// and never with the user's session or credentials. The application sets
    /// which addresses and how much: it should refuse anything but `https` and
    /// anything that is not a public address.
    ///
    /// # Errors
    ///
    /// If it was refused or failed.
    fn http_get(&mut self, _url: &str) -> Result<Vec<u8>, ServiceError> {
        Err(ServiceError::unsupported("the network"))
    }
}

/// A [`Services`] that offers nothing: for a plugin that only computes and logs.
#[derive(Clone, Copy, Default)]
pub struct NoServices;

impl Services for NoServices {}

impl fmt::Debug for NoServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NoServices")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_numbered_from_error_to_debug() {
        assert_eq!(LogLevel::from_code(0), Some(LogLevel::Error));
        assert_eq!(LogLevel::from_code(1), Some(LogLevel::Warn));
        assert_eq!(LogLevel::from_code(2), Some(LogLevel::Info));
        assert_eq!(LogLevel::from_code(3), Some(LogLevel::Debug));
        assert_eq!(LogLevel::from_code(4), None);
        assert_eq!(LogLevel::from_code(-1), None);
    }

    #[test]
    fn a_services_that_offers_nothing_refuses_everything() {
        let mut services = NoServices;
        assert!(services.send_message("hi").is_err());
        assert!(services.storage_get("k").is_err());
        assert!(services.storage_set("k", b"v").is_err());
        assert!(services.set_panel("p").is_err());
        assert!(services.set_accent(0xff_00_00).is_err());
        assert!(services.notify("n").is_err());
        assert!(services.http_get("https://example.com").is_err());
        // Logging has a default that never fails.
        services.log(LogLevel::Info, "fine");
    }

    #[test]
    fn the_refusal_says_what_was_not_available() {
        let error = ServiceError::unsupported("the network");
        assert_eq!(error.to_string(), "the network is not available");
    }
}
