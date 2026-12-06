//! What a plugin has been allowed to do.

use std::collections::BTreeSet;

use lumina_core::ExtensionId;
use lumina_plugin::{Permission, PluginManifest};

/// The permissions that were granted to one plugin.
///
/// A grant is never more than what the plugin asked for: it is built from the
/// manifest and what the user approved, and keeps only what is in both. It also
/// remembers whose it is, so that a grant made for one plugin cannot be used to
/// load another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Granted {
    plugin: ExtensionId,
    permissions: BTreeSet<Permission>,
}

impl Granted {
    /// What `manifest` asked for and `approved` allows.
    ///
    /// ```
    /// use lumina_plugin::{Permission, PluginManifest};
    /// use lumina_plugin_host::Granted;
    ///
    /// let manifest = PluginManifest::from_toml(
    ///     "[plugin]\nschema = 1\nid = \"word-count\"\nname = \"Word Count\"\n\
    ///      version = \"0.1.0\"\nentry = \"main.wasm\"\n\
    ///      [permissions]\nrequested = [\"ui.panels\"]\n",
    /// )
    /// .unwrap();
    /// // The user approves more than the plugin asked for: it does not get it.
    /// let granted = Granted::new(&manifest, [Permission::UiPanels, Permission::Network]);
    /// assert!(granted.has(Permission::UiPanels));
    /// assert!(!granted.has(Permission::Network));
    /// ```
    #[must_use]
    pub fn new(manifest: &PluginManifest, approved: impl IntoIterator<Item = Permission>) -> Self {
        let permissions = approved
            .into_iter()
            .filter(|permission| manifest.permissions.requested.contains(permission))
            .collect();
        Self {
            plugin: manifest.meta.id.clone(),
            permissions,
        }
    }

    /// Everything `manifest` asked for: for a plugin the user approved as it is.
    #[must_use]
    pub fn all_requested(manifest: &PluginManifest) -> Self {
        Self::new(manifest, manifest.permissions.requested.iter().copied())
    }

    /// Nothing at all.
    #[must_use]
    pub fn nothing(manifest: &PluginManifest) -> Self {
        Self::new(manifest, [])
    }

    /// Whether `permission` was granted.
    #[must_use]
    pub fn has(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }

    /// The plugin this grant is for.
    #[must_use]
    pub fn plugin(&self) -> &ExtensionId {
        &self.plugin
    }

    /// The permissions granted, in a stable order.
    pub fn iter(&self) -> impl Iterator<Item = Permission> + '_ {
        self.permissions.iter().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str, requested: &str) -> PluginManifest {
        PluginManifest::from_toml(&format!(
            "[plugin]\nschema = 1\nid = \"{id}\"\nname = \"X\"\nversion = \"0.1.0\"\n\
             entry = \"main.wasm\"\n[permissions]\nrequested = [{requested}]\n"
        ))
        .unwrap()
    }

    #[test]
    fn a_grant_is_what_was_asked_for_and_approved() {
        let manifest = manifest("plugin-a", "\"storage\", \"ui.panels\"");
        let granted = Granted::new(&manifest, [Permission::Storage, Permission::Network]);
        assert!(granted.has(Permission::Storage));
        assert!(
            !granted.has(Permission::UiPanels),
            "asked for, not approved"
        );
        assert!(!granted.has(Permission::Network), "approved, not asked for");
        assert_eq!(granted.iter().collect::<Vec<_>>(), [Permission::Storage]);
    }

    #[test]
    fn approving_everything_requested_grants_exactly_that() {
        let manifest = manifest("plugin-a", "\"storage\", \"messages.send\"");
        let granted = Granted::all_requested(&manifest);
        assert_eq!(
            granted.iter().collect::<Vec<_>>(),
            [Permission::MessagesSend, Permission::Storage]
        );
        assert_eq!(granted.plugin().as_str(), "plugin-a");
    }

    #[test]
    fn nothing_grants_nothing_even_if_much_was_asked() {
        let manifest = manifest("plugin-a", "\"network\", \"messages.read\"");
        assert_eq!(Granted::nothing(&manifest).iter().count(), 0);
    }

    #[test]
    fn a_plugin_that_asked_for_nothing_gets_nothing() {
        let manifest = manifest("plugin-a", "");
        let granted = Granted::new(&manifest, [Permission::Network, Permission::MessagesSend]);
        assert_eq!(granted.iter().count(), 0);
    }
}
