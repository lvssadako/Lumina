//! The interface between a plugin and Lumina.
//!
//! A plugin is a WebAssembly module. It reaches the host only through the
//! functions it imports from the module [`MODULE`]; each of them is listed in
//! [`FUNCTIONS`] with the [`Permission`] that unlocks it, and a function whose
//! permission was not granted is never linked: a plugin that imports it does
//! not load.
//!
//! Text crosses the boundary as UTF-8 in the plugin's own linear memory, as a
//! pointer and a length (both `i32`). The plugin must export its memory as
//! `memory`.
//!
//! What a plugin can export, all optional:
//!
//! | Export | Type | Called |
//! | --- | --- | --- |
//! | `init` | `() -> ()` | once, as the plugin loads |
//! | `alloc` | `(len: i32) -> i32` | before text is handed over: returns where the host may write `len` bytes. The host never frees; the plugin may return the same place every time, because the text is only valid until the handler returns |
//! | `on_message` | `(ptr: i32, len: i32) -> ()` | for each message the user can see, with its text; only with `messages.read` |
//! | `on_action` | `(ptr: i32, len: i32) -> ()` | when the user does something that belongs to the plugin (a click, a command), with its name; the only time `send_message` works |
//!
//! A plugin that exports `on_message` or `on_action` must export `alloc` and
//! `memory` too.
//!
//! This interface is not stable before Lumina 1.0.

use lumina_plugin::Permission;

/// The name of the module every host function is imported from.
pub const MODULE: &str = "lumina";

/// What a host function that returns an `i32` answers with. Zero or more is
/// success (and for functions that give data back, the number of bytes);
/// anything below zero is one of these. None of them stops the plugin.
pub mod code {
    /// Done.
    pub const OK: i32 = 0;
    /// An argument was wrong: a pointer outside the plugin's memory, text that
    /// is not UTF-8 or is too long, a value out of range.
    pub const BAD_ARGUMENT: i32 = -1;
    /// Not now: sending outside of something the user just did, sending or
    /// notifying too often, or too many host calls in one go.
    pub const NOT_NOW: i32 = -2;
    /// Lumina tried and could not, or does not offer it in this build.
    pub const FAILED: i32 = -3;
    /// There is nothing under that key.
    pub const NOT_FOUND: i32 = -4;
    /// The buffer given for the answer is too small; nothing was written.
    pub const TOO_SMALL: i32 = -5;
}

/// The names a plugin may export.
pub(crate) mod export {
    pub(crate) const MEMORY: &str = "memory";
    pub(crate) const ALLOC: &str = "alloc";
    pub(crate) const INIT: &str = "init";
    pub(crate) const ON_MESSAGE: &str = "on_message";
    pub(crate) const ON_ACTION: &str = "on_action";
}

/// One function a plugin may import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostFunction {
    /// Its name in the module [`MODULE`].
    pub name: &'static str,
    /// The permission that unlocks it; `None` for the ones every plugin has.
    pub permission: Option<Permission>,
    /// The signature and what it does, for documentation and tools.
    pub summary: &'static str,
}

/// Every host function there is. A name that is not here cannot be imported.
pub const FUNCTIONS: &[HostFunction] = &[
    HostFunction {
        name: "log",
        permission: None,
        summary: "(level: i32, ptr: i32, len: i32) -> (); 0 error, 1 warning, 2 info, 3 debug",
    },
    HostFunction {
        name: "send_message",
        permission: Some(Permission::MessagesSend),
        summary: "(ptr: i32, len: i32) -> i32; sends to the channel the user has open, only \
                  while handling `on_action`, once per action and a few times a minute",
    },
    HostFunction {
        name: "storage_get",
        permission: Some(Permission::Storage),
        summary: "(key_ptr: i32, key_len: i32, out_ptr: i32, out_cap: i32) -> i32; the \
                  length of the value, or a negative code",
    },
    HostFunction {
        name: "storage_set",
        permission: Some(Permission::Storage),
        summary: "(key_ptr: i32, key_len: i32, value_ptr: i32, value_len: i32) -> i32",
    },
    HostFunction {
        name: "panel_set",
        permission: Some(Permission::UiPanels),
        summary: "(ptr: i32, len: i32) -> i32; the text of the plugin's own panel",
    },
    HostFunction {
        name: "style_accent",
        permission: Some(Permission::UiStyle),
        summary: "(rgb: i32) -> i32; the accent colour as 0xRRGGBB",
    },
    HostFunction {
        name: "notify",
        permission: Some(Permission::Notifications),
        summary: "(ptr: i32, len: i32) -> i32; a desktop notification, a few a minute",
    },
    HostFunction {
        name: "http_get",
        permission: Some(Permission::Network),
        summary: "(url_ptr: i32, url_len: i32, out_ptr: i32, out_cap: i32) -> i32; the length \
                  of the answer, or a negative code",
    },
];

/// The host function called `name`, if there is one.
#[must_use]
pub fn find(name: &str) -> Option<&'static HostFunction> {
    FUNCTIONS.iter().find(|function| function.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique() {
        let mut names: Vec<_> = FUNCTIONS.iter().map(|f| f.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), FUNCTIONS.len());
    }

    #[test]
    fn every_permission_unlocks_something_and_only_log_is_free() {
        for permission in [
            Permission::MessagesRead,
            Permission::MessagesSend,
            Permission::UiStyle,
            Permission::UiPanels,
            Permission::Storage,
            Permission::Network,
            Permission::Notifications,
        ] {
            let unlocks = FUNCTIONS
                .iter()
                .any(|function| function.permission == Some(permission));
            // `messages.read` unlocks the delivery of `on_message`, not a call.
            assert_eq!(
                unlocks,
                permission != Permission::MessagesRead,
                "{permission}"
            );
        }
        let free: Vec<_> = FUNCTIONS
            .iter()
            .filter(|function| function.permission.is_none())
            .map(|function| function.name)
            .collect();
        assert_eq!(free, ["log"]);
    }

    #[test]
    fn a_function_is_found_by_name_and_an_unknown_one_is_not() {
        assert_eq!(find("log").map(|f| f.name), Some("log"));
        assert!(find("token").is_none());
        assert!(find("").is_none());
    }

    #[test]
    fn the_codes_are_distinct_and_only_ok_is_not_negative() {
        let codes = [
            code::BAD_ARGUMENT,
            code::NOT_NOW,
            code::FAILED,
            code::NOT_FOUND,
            code::TOO_SMALL,
        ];
        assert!(codes.iter().all(|c| *c < 0));
        let mut sorted = codes.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), codes.len());
        assert_eq!(code::OK, 0);
    }
}
