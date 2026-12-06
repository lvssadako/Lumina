//! How much a plugin may use.

/// The bounds a plugin runs within. A plugin that goes over one is stopped (a
/// call) or refused (a request); it never slows or crashes the application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Work one call into the plugin may do, in the engine's units of fuel
    /// (about one per simple instruction). The same allowance applies to
    /// `init`, to each message and to each action.
    pub fuel_per_call: u64,
    /// The most memory the plugin's linear memory may reach, in bytes.
    pub max_memory_bytes: usize,
    /// The most elements all of the plugin's tables may hold.
    pub max_table_elements: usize,
    /// How deep the plugin's own calls may nest.
    pub max_call_depth: usize,
    /// The biggest module that is read at all, in bytes.
    pub max_module_bytes: u64,
    /// How many host calls one call into the plugin may make; past it they
    /// answer "not now".
    pub max_host_calls_per_call: u32,
    /// How much text of a message or an action is handed to the plugin, in
    /// bytes; the rest is cut off at a character boundary.
    pub max_event_bytes: usize,
    /// The biggest value `storage_set` accepts, in bytes.
    pub max_storage_value_bytes: usize,
    /// The biggest answer of `http_get` that is handed over, in bytes.
    pub max_http_response_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel_per_call: 5_000_000,
            max_memory_bytes: 16 * 1024 * 1024,
            max_table_elements: 10_000,
            max_call_depth: 200,
            max_module_bytes: 4 * 1024 * 1024,
            max_host_calls_per_call: 256,
            max_event_bytes: 16 * 1024,
            max_storage_value_bytes: 64 * 1024,
            max_http_response_bytes: 1024 * 1024,
        }
    }
}

/// How long a text a plugin may give to the host, in bytes, by what it is for.
pub(crate) mod text {
    /// A line of the log (longer is cut).
    pub(crate) const LOG: usize = 1024;
    /// A message to send.
    pub(crate) const MESSAGE: usize = 8000;
    /// A key of the storage.
    pub(crate) const KEY: usize = 128;
    /// The text of a panel.
    pub(crate) const PANEL: usize = 4096;
    /// A notification.
    pub(crate) const NOTIFICATION: usize = 512;
    /// An address.
    pub(crate) const URL: usize = 2048;
}

/// How often a plugin may do the things that reach the user.
pub(crate) mod rate {
    /// The length of the window, in milliseconds.
    pub(crate) const WINDOW_MS: u64 = 10_000;
    /// Messages one action may send.
    pub(crate) const SENDS_PER_ACTION: u32 = 1;
    /// Messages in a window.
    pub(crate) const SENDS_PER_WINDOW: usize = 5;
    /// Notifications in a window.
    pub(crate) const NOTIFICATIONS_PER_WINDOW: usize = 3;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_bounded_and_small() {
        let limits = Limits::default();
        assert!(limits.fuel_per_call > 0 && limits.fuel_per_call <= 100_000_000);
        assert!(limits.max_memory_bytes <= 64 * 1024 * 1024);
        assert!(limits.max_module_bytes <= 16 * 1024 * 1024);
        assert!(limits.max_host_calls_per_call > 0);
        assert!(limits.max_event_bytes >= 1024);
    }
}
