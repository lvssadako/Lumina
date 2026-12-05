//! Shared primitives used across the Lumina workspace.
//!
//! This crate is deliberately tiny: it holds the types that more than one
//! crate needs (extension identifiers, path-safety checks) so that the theme,
//! plugin and Discord crates never have to depend on each other.

mod id;
mod path;

pub use id::{ExtensionId, ExtensionIdError};
pub use path::is_safe_relative_path;

/// Human-readable application name.
pub const APP_NAME: &str = "Lumina";
