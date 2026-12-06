//! Why a plugin did not load or stopped.

use lumina_plugin::Permission;
use thiserror::Error;

/// Why a plugin could not be loaded. Nothing of it ran, except `init` when
/// that is the reason.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum LoadError {
    /// The entry file is not a `.wasm` file.
    #[error("the entry of a plugin must be a `.wasm` file, not `{0}`")]
    NotWasm(String),
    /// The entry path leaves the plugin's folder or is not a plain relative path.
    #[error("the entry `{0}` is not a safe path inside the plugin's folder")]
    UnsafeEntry(String),
    /// The entry file could not be read.
    #[error("could not read the plugin's module: {0}")]
    Read(String),
    /// The module is bigger than allowed.
    #[error("the module is {size} bytes, more than the {max} allowed")]
    TooBig {
        /// Its size in bytes.
        size: u64,
        /// The most that is read.
        max: u64,
    },
    /// The grant is for another plugin.
    #[error("the permissions were granted to `{granted_to}`, not to `{plugin}`")]
    GrantedToAnother {
        /// The plugin being loaded.
        plugin: String,
        /// The plugin the grant is for.
        granted_to: String,
    },
    /// The bytes are not a WebAssembly module the engine accepts.
    #[error("not a valid plugin module: {0}")]
    Invalid(String),
    /// The plugin imports something Lumina does not offer.
    #[error("the plugin imports `{module}.{name}`, which Lumina does not offer")]
    UnknownImport {
        /// The module it asked for.
        module: String,
        /// The name it asked for.
        name: String,
    },
    /// The plugin imports something that is not a function (a memory, a table,
    /// a global): a plugin brings its own.
    #[error("the plugin imports `{module}.{name}`, which is not a function")]
    ImportNotAFunction {
        /// The module it asked for.
        module: String,
        /// The name it asked for.
        name: String,
    },
    /// The plugin needs a function whose permission it was not granted.
    #[error(
        "the plugin needs `{function}`, which needs the `{permission}` permission, \
         and that was not granted"
    )]
    NotGranted {
        /// The host function.
        function: String,
        /// The permission it needs.
        permission: Permission,
    },
    /// An export has the wrong kind or type.
    #[error("the plugin's export `{0}` has the wrong type")]
    WrongExport(&'static str),
    /// A handler is exported without what Lumina needs to give it text.
    #[error(
        "the plugin exports `{handler}` but not `{missing}`, which Lumina needs to give it text"
    )]
    MissingExport {
        /// The handler.
        handler: &'static str,
        /// The export it needs.
        missing: &'static str,
    },
    /// The engine could not start the module (for instance its memory is
    /// over the limit).
    #[error("could not start the plugin: {0}")]
    Instantiate(String),
    /// `init` failed.
    #[error("the plugin's `init` failed: {0}")]
    Init(CallError),
}

/// Why a call into a plugin failed. After the first of these the plugin is
/// stopped for good: later calls say [`CallError::Stopped`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum CallError {
    /// The call used up its allowance of work.
    #[error("the plugin used up its allowance of work")]
    OutOfFuel,
    /// The plugin trapped, ran out of stack, or broke the rules of the
    /// interface.
    #[error("the plugin failed: {0}")]
    Trapped(String),
    /// The plugin was stopped by an earlier failure.
    #[error("the plugin was stopped earlier: {0}")]
    Stopped(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_permission_names_the_function_and_the_permission() {
        let error = LoadError::NotGranted {
            function: "http_get".to_owned(),
            permission: Permission::Network,
        };
        let words = error.to_string();
        assert!(
            words.contains("http_get") && words.contains("network"),
            "{words}"
        );
    }

    #[test]
    fn a_stopped_plugin_says_why() {
        let words = CallError::Stopped("ran out".to_owned()).to_string();
        assert!(words.contains("ran out"));
    }
}
