/// Everything that can go wrong while loading a plugin manifest.
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    /// The file is not valid TOML, or does not match the manifest schema.
    #[error("invalid plugin manifest: {0}")]
    Parse(#[from] toml::de::Error),

    /// The manifest declares a schema version this build cannot read.
    #[error("unsupported plugin schema version {found} (this build supports {supported})")]
    UnsupportedSchema {
        /// Version declared by the manifest.
        found: u32,
        /// Version understood by this build.
        supported: u32,
    },

    /// The entry point is absolute, empty, or tries to leave the plugin folder.
    #[error("entry point `{0}` must be a relative path using `/` and without `..`")]
    UnsafeEntryPath(String),
}
