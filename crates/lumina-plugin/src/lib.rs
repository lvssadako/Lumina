//! Plugin model for Lumina.
//!
//! A plugin ships a manifest (`plugin.toml`) that declares its identity, its
//! entry point and the [`Permission`]s it needs. This crate parses and
//! validates that manifest and defines the permission model. It does **not**
//! run plugins: the runtime is `lumina-plugin-host`, see
//! `docs/adr/0002-plugin-runtime.md`.
//!
//! The manifest format is documented in `docs/PLUGINS.md`.
//!
//! ```
//! use lumina_plugin::{Permission, PluginManifest};
//!
//! let manifest = PluginManifest::from_toml(
//!     r#"
//! [plugin]
//! schema = 1
//! id = "word-count"
//! name = "Word Count"
//! version = "0.1.0"
//! entry = "main.wasm"
//!
//! [permissions]
//! requested = ["messages.read"]
//! "#,
//! )
//! .unwrap();
//! assert!(manifest.permissions.requested.contains(&Permission::MessagesRead));
//! ```

mod error;
mod manifest;
mod permission;

pub use error::PluginError;
pub use manifest::{Permissions, PluginManifest, PluginMeta, SCHEMA_VERSION};
pub use permission::Permission;
