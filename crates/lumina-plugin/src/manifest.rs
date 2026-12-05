use std::{collections::BTreeSet, path::PathBuf};

use lumina_core::{ExtensionId, is_safe_relative_path};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{Permission, PluginError};

/// Manifest schema version understood by this build.
pub const SCHEMA_VERSION: u32 = 1;

/// A parsed and validated `plugin.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    /// Identity and entry point (the `[plugin]` table).
    #[serde(rename = "plugin")]
    pub meta: PluginMeta,
    /// Requested permissions (the `[permissions]` table).
    #[serde(default)]
    pub permissions: Permissions,
}

/// Identity and entry point of a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginMeta {
    /// Schema version of the file. Must equal [`SCHEMA_VERSION`].
    pub schema: u32,
    /// Stable identifier, unique among installed plugins.
    pub id: ExtensionId,
    /// Display name shown in the plugin manager.
    pub name: String,
    /// Semantic version of the plugin itself.
    pub version: Version,
    /// File the runtime loads, relative to the plugin folder.
    pub entry: PathBuf,
    /// Oldest Lumina version the plugin supports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_lumina_version: Option<Version>,
    /// Authors, free-form (`"Name"` or `"Name <email>"`).
    #[serde(default)]
    pub authors: Vec<String>,
    /// One-line description.
    #[serde(default)]
    pub description: String,
    /// SPDX licence expression covering the plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
}

/// The permissions a plugin asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Permissions {
    /// Every permission the plugin needs. Duplicates are ignored.
    pub requested: BTreeSet<Permission>,
}

impl PluginManifest {
    /// Parses and validates a manifest from TOML source.
    ///
    /// # Errors
    ///
    /// Returns a [`PluginError`] if the source is not valid TOML, does not
    /// match the schema, or breaks a validation rule (see
    /// [`PluginManifest::validate`]).
    pub fn from_toml(source: &str) -> Result<Self, PluginError> {
        let manifest: Self = toml::from_str(source)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Checks the rules that the type system cannot express.
    ///
    /// # Errors
    ///
    /// Returns a [`PluginError`] if the schema version is unsupported or the
    /// entry point is not a safe relative path.
    pub fn validate(&self) -> Result<(), PluginError> {
        if self.meta.schema != SCHEMA_VERSION {
            return Err(PluginError::UnsupportedSchema {
                found: self.meta.schema,
                supported: SCHEMA_VERSION,
            });
        }
        if !is_safe_relative_path(&self.meta.entry) {
            return Err(PluginError::UnsafeEntryPath(
                self.meta.entry.display().to_string(),
            ));
        }
        Ok(())
    }

    /// Requested permissions that deserve a prominent warning, in a stable
    /// order.
    pub fn sensitive_permissions(&self) -> impl Iterator<Item = Permission> + '_ {
        self.permissions
            .requested
            .iter()
            .copied()
            .filter(|p| p.is_sensitive())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: &str) -> String {
        format!(
            r#"
[plugin]
schema = 1
id = "word-count"
name = "Word Count"
version = "0.1.0"
entry = "main.wasm"
{extra}
"#
        )
    }

    #[test]
    fn documented_example_is_valid() {
        let example = include_str!("../../../docs/PLUGINS.md")
            .split("```toml\n")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .expect("document has a toml code block");
        let parsed = PluginManifest::from_toml(example).unwrap();
        assert_eq!(parsed.meta.id.as_str(), "word-count");
    }

    #[test]
    fn minimal_manifest_has_no_permissions() {
        let parsed = PluginManifest::from_toml(&manifest("")).unwrap();
        assert_eq!(parsed.permissions.requested, BTreeSet::new());
        assert_eq!(parsed.sensitive_permissions().count(), 0);
        assert_eq!(parsed.meta.min_lumina_version, None);
    }

    #[test]
    fn parses_permissions_and_flags_sensitive_ones() {
        let source = manifest(
            "[permissions]\nrequested = [\"storage\", \"network\", \"messages.read\", \"storage\"]\n",
        );
        let parsed = PluginManifest::from_toml(&source).unwrap();
        assert_eq!(parsed.permissions.requested.len(), 3);
        let sensitive: Vec<_> = parsed.sensitive_permissions().collect();
        assert_eq!(sensitive, [Permission::MessagesRead, Permission::Network]);
    }

    #[test]
    fn rejects_unknown_permissions() {
        let source = manifest("[permissions]\nrequested = [\"filesystem\"]\n");
        assert!(matches!(
            PluginManifest::from_toml(&source),
            Err(PluginError::Parse(_))
        ));
    }

    #[test]
    fn rejects_unknown_fields() {
        let source = manifest("[permissions]\nrequestd = []\n");
        assert!(matches!(
            PluginManifest::from_toml(&source),
            Err(PluginError::Parse(_))
        ));
    }

    #[test]
    fn rejects_unsupported_schema() {
        let source = manifest("").replace("schema = 1", "schema = 9");
        assert!(matches!(
            PluginManifest::from_toml(&source),
            Err(PluginError::UnsupportedSchema {
                found: 9,
                supported: 1
            })
        ));
    }

    #[test]
    fn rejects_unsafe_entry_points() {
        for entry in [
            "../main.wasm",
            "/usr/bin/evil",
            "a/../../b.wasm",
            "C:\\\\evil.wasm",
        ] {
            let source = manifest("").replace("main.wasm", entry);
            assert!(
                matches!(
                    PluginManifest::from_toml(&source),
                    Err(PluginError::UnsafeEntryPath(_))
                ),
                "{entry} should be rejected"
            );
        }
    }

    #[test]
    fn rejects_invalid_identifier() {
        let source = manifest("").replace("word-count", "Word Count");
        assert!(matches!(
            PluginManifest::from_toml(&source),
            Err(PluginError::Parse(_))
        ));
    }
}
