use std::fmt;

use serde::{Deserialize, Serialize};

/// A capability a plugin must request before it can use it.
///
/// Permissions are shown to the user when a plugin is installed and are
/// enforced by the plugin runtime. A plugin that did not request a permission
/// must never be able to use it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Permission {
    /// Read the content of messages the user can see.
    #[serde(rename = "messages.read")]
    MessagesRead,
    /// Send messages on the user's behalf.
    #[serde(rename = "messages.send")]
    MessagesSend,
    /// Inject styles and adjust the appearance of existing interface parts.
    #[serde(rename = "ui.style")]
    UiStyle,
    /// Add its own panels, buttons and settings pages.
    #[serde(rename = "ui.panels")]
    UiPanels,
    /// Persist data in the plugin's private storage folder.
    #[serde(rename = "storage")]
    Storage,
    /// Make network requests to the internet.
    #[serde(rename = "network")]
    Network,
    /// Show desktop notifications.
    #[serde(rename = "notifications")]
    Notifications,
}

impl Permission {
    /// The identifier used in manifests, for example `"messages.read"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MessagesRead => "messages.read",
            Self::MessagesSend => "messages.send",
            Self::UiStyle => "ui.style",
            Self::UiPanels => "ui.panels",
            Self::Storage => "storage",
            Self::Network => "network",
            Self::Notifications => "notifications",
        }
    }

    /// What the permission allows, in words for the install prompt: the
    /// sentence that completes "This plugin can ...".
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::MessagesRead => "read the content of the messages you can see",
            Self::MessagesSend => "send messages as you",
            Self::UiStyle => "change the look of Lumina's windows",
            Self::UiPanels => "show its own panels",
            Self::Storage => "keep its own data on this computer",
            Self::Network => "make requests to the internet",
            Self::Notifications => "show desktop notifications",
        }
    }

    /// Whether granting this permission can expose private data or act as the
    /// user. Sensitive permissions get a prominent warning in the install
    /// prompt.
    #[must_use]
    pub const fn is_sensitive(self) -> bool {
        matches!(
            self,
            Self::MessagesRead | Self::MessagesSend | Self::Network
        )
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Permission; 7] = [
        Permission::MessagesRead,
        Permission::MessagesSend,
        Permission::UiStyle,
        Permission::UiPanels,
        Permission::Storage,
        Permission::Network,
        Permission::Notifications,
    ];

    #[test]
    fn identifiers_are_unique() {
        let mut names: Vec<_> = ALL.iter().map(|p| p.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL.len());
    }

    #[test]
    fn every_permission_has_its_own_words() {
        let mut words: Vec<_> = ALL.iter().map(|p| p.describe()).collect();
        assert!(words.iter().all(|w| !w.is_empty() && *w == w.trim()));
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), ALL.len());
    }

    #[test]
    fn sensitive_permissions_are_the_data_and_network_ones() {
        let sensitive: Vec<_> = ALL.into_iter().filter(|p| p.is_sensitive()).collect();
        assert_eq!(
            sensitive,
            [
                Permission::MessagesRead,
                Permission::MessagesSend,
                Permission::Network
            ]
        );
    }
}
