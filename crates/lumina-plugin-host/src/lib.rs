//! Runs Lumina plugins ([ADR 0002](../../../docs/adr/0002-plugin-runtime.md)).
//!
//! A plugin is a WebAssembly module with a manifest ([`lumina_plugin`]). It runs
//! in an interpreter ([wasmi]) with no access to anything but the host
//! functions it imports, and each of those is linked only if the permission it
//! belongs to was granted ([`Granted`]): a plugin that imports a function it
//! has no permission for does not load. Calls into a plugin have a fixed
//! allowance of work, memory and host calls ([`Limits`]); a plugin that
//! exceeds one, or traps, is stopped and the application carries on.
//!
//! What a plugin can ask of the application is [`Services`], which the
//! application implements, one for each plugin, so a plugin's storage and panel
//! are its own. Nothing here knows about Discord, the interface or the user's
//! credentials, and there is no function through which a plugin could reach one.
//! The one thing a plugin can do *as the user*, sending a message, works only
//! while it handles something the user just did, so a plugin cannot be an
//! auto-reply.
//!
//! The interface itself is in [`abi`].
//!
//! ```
//! use lumina_plugin::PluginManifest;
//! use lumina_plugin_host::{Granted, Limits, NoServices, Plugin};
//!
//! let manifest = PluginManifest::from_toml(
//!     "[plugin]\nschema = 1\nid = \"hello\"\nname = \"Hello\"\nversion = \"0.1.0\"\n\
//!      entry = \"main.wasm\"\n",
//! )
//! .unwrap();
//! let module = wat::parse_str(
//!     r#"(module
//!         (import "lumina" "log" (func $log (param i32 i32 i32) (result i32)))
//!         (memory (export "memory") 1)
//!         (data (i32.const 0) "hello from a plugin")
//!         (func (export "init")
//!             (drop (call $log (i32.const 2) (i32.const 0) (i32.const 19)))))"#,
//! )
//! .unwrap();
//! let plugin = Plugin::load(
//!     &manifest,
//!     &module,
//!     Granted::nothing(&manifest),
//!     Box::new(NoServices),
//!     Limits::default(),
//!     0,
//! );
//! assert!(plugin.is_ok());
//! ```

pub mod abi;
mod error;
mod grant;
mod host;
mod limits;
mod plugin;
mod services;

pub use error::{CallError, LoadError};
pub use grant::Granted;
pub use limits::Limits;
pub use plugin::Plugin;
pub use services::{LogLevel, NoServices, ServiceError, Services};

#[cfg(test)]
mod tests;
