//! The plugins in the user's plugins folder.
//!
//! A plugin is a folder named after its id, with a `plugin.toml` and the
//! WebAssembly module it names ([`docs/PLUGINS.md`](../../../docs/PLUGINS.md)).
//! This module only *finds* them and reads their manifests; what the user
//! decided about each is in [`settings`](crate::settings), and nothing here
//! runs a plugin.
//!
//! Everything found is **untrusted input**: a manifest is read through
//! [`PluginManifest::from_toml`] (strict, versioned, entry path checked), is
//! size-limited, and a folder whose name is not its manifest's id is refused, so
//! that an id can never stand for two folders or for a path.

use std::{
    fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
};

use lumina_core::ExtensionId;
use lumina_plugin::PluginManifest;
use semver::Version;

/// The most plugin folders that are looked at. Past this the rest are ignored
/// and said so, so that a folder of thousands cannot slow the window down.
pub(crate) const MAX_PLUGINS: usize = 64;

/// Largest `plugin.toml` that is read. Real ones are a few hundred bytes.
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

/// A plugin that was found and whose manifest is good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Installed {
    /// Where it is.
    pub(crate) folder: PathBuf,
    /// What it says about itself.
    pub(crate) manifest: PluginManifest,
    /// Why it cannot be turned on, if so: it needs a newer Lumina, or its entry
    /// is not a module.
    pub(crate) problem: Option<String>,
}

impl Installed {
    /// Its id.
    pub(crate) const fn id(&self) -> &ExtensionId {
        &self.manifest.meta.id
    }
}

/// A folder that was not taken as a plugin, and why, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Skipped {
    /// The folder's name.
    pub(crate) folder: String,
    /// Why.
    pub(crate) reason: String,
}

/// What a look at the plugins folder found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Scan {
    /// The plugins, by id.
    pub(crate) installed: Vec<Installed>,
    /// The folders that were not taken.
    pub(crate) skipped: Vec<Skipped>,
}

impl Scan {
    /// One plugin.
    pub(crate) fn get(&self, id: &ExtensionId) -> Option<&Installed> {
        self.installed.iter().find(|found| found.id() == id)
    }
}

/// The version of this build of Lumina, which a plugin may require at least.
pub(crate) fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_else(|_| Version::new(0, 0, 0))
}

/// Looks at the folders in `root`, if there is one, as the Lumina of version
/// `lumina` would. A missing folder is no plugins, not an error.
pub(crate) fn scan(root: Option<&Path>, lumina: &Version) -> Scan {
    let mut found = Scan::default();
    let Some(root) = root else {
        return found;
    };
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return found,
        Err(error) => {
            found.skipped.push(Skipped {
                folder: root.display().to_string(),
                reason: format!("the plugins folder cannot be read: {error}"),
            });
            return found;
        }
    };

    let mut folders: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let hidden = path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'));
            !hidden && path.is_dir()
        })
        .collect();
    // `read_dir` order is arbitrary; sort so results do not depend on it.
    folders.sort();

    for (number, folder) in folders.into_iter().enumerate() {
        let name = folder
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        if number >= MAX_PLUGINS {
            found.skipped.push(Skipped {
                folder: name,
                reason: format!("only the first {MAX_PLUGINS} plugin folders are looked at"),
            });
            continue;
        }
        match read(&folder, &name, lumina) {
            Ok(installed) => found.installed.push(installed),
            Err(reason) => found.skipped.push(Skipped {
                folder: name,
                reason,
            }),
        }
    }
    found.installed.sort_by(|a, b| a.id().cmp(b.id()));
    found
}

/// Reads one plugin folder.
fn read(folder: &Path, name: &str, lumina: &Version) -> Result<Installed, String> {
    let path = folder.join("plugin.toml");
    let file = fs::File::open(&path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => "there is no plugin.toml in it".to_owned(),
        _ => format!("plugin.toml cannot be read: {error}"),
    })?;
    // One byte more than the limit tells "exactly full" from "too big".
    let mut text = String::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|error| format!("plugin.toml cannot be read: {error}"))?;
    if text.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!(
            "plugin.toml is larger than {MAX_MANIFEST_BYTES} bytes"
        ));
    }
    // A parse error spreads over several lines with a picture of the spot;
    // the first line says what is wrong.
    let manifest = PluginManifest::from_toml(&text).map_err(|error| {
        error
            .to_string()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    })?;
    if manifest.meta.id.as_str() != name {
        return Err(format!(
            "the folder is called {name} but the plugin's id is {}",
            manifest.meta.id
        ));
    }
    let problem = problem(&manifest, lumina);
    Ok(Installed {
        folder: folder.to_owned(),
        manifest,
        problem,
    })
}

/// Why a plugin with a good manifest still cannot be turned on, if so.
fn problem(manifest: &PluginManifest, lumina: &Version) -> Option<String> {
    if let Some(needed) = &manifest.meta.min_lumina_version
        && needed > lumina
    {
        return Some(format!("it needs Lumina {needed} or newer"));
    }
    if manifest
        .meta
        .entry
        .extension()
        .is_none_or(|extension| extension != "wasm")
    {
        return Some("its entry is not a .wasm file".to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn lumina() -> Version {
        Version::new(0, 1, 0)
    }

    #[test]
    fn this_build_knows_its_own_version() {
        assert_ne!(current_version(), Version::new(0, 0, 0));
    }

    fn manifest(id: &str, extra_plugin: &str, permissions: &str) -> String {
        format!(
            "[plugin]\nschema = 1\nid = \"{id}\"\nname = \"{id}\"\nversion = \"0.1.0\"\n\
             entry = \"main.wasm\"\n{extra_plugin}\n[permissions]\nrequested = [{permissions}]\n"
        )
    }

    #[test]
    fn no_folder_is_no_plugins() {
        assert_eq!(scan(None, &lumina()), Scan::default());
        let tmp = TempDir::new();
        assert_eq!(
            scan(Some(&tmp.path().join("nope")), &lumina()),
            Scan::default()
        );
        assert_eq!(scan(Some(tmp.path()), &lumina()), Scan::default());
    }

    #[test]
    fn plugins_are_found_by_id_with_what_they_ask_for() {
        let tmp = TempDir::new();
        tmp.write(
            "word-count/plugin.toml",
            manifest("word-count", "", "\"ui.panels\""),
        );
        tmp.write("alpha/plugin.toml", manifest("alpha", "", ""));
        // Not folders, and hidden ones, are not looked at.
        tmp.write("stray.toml", "x");
        tmp.write(".cache/plugin.toml", manifest(".cache", "", ""));
        let found = scan(Some(tmp.path()), &lumina());
        let ids: Vec<&str> = found.installed.iter().map(|p| p.id().as_str()).collect();
        assert_eq!(ids, ["alpha", "word-count"]);
        assert_eq!(found.skipped, []);
        assert_eq!(found.installed[0].problem, None);
        assert_eq!(found.installed[1].manifest.permissions.requested.len(), 1);
        assert!(found.get(&ExtensionId::new("alpha").unwrap()).is_some());
        assert!(found.get(&ExtensionId::new("beta").unwrap()).is_none());
    }

    #[test]
    fn a_folder_that_is_not_a_plugin_is_skipped_with_the_reason() {
        let tmp = TempDir::new();
        fs::create_dir(tmp.path().join("empty")).unwrap();
        tmp.write("broken/plugin.toml", "this is not toml [");
        tmp.write(
            "strict/plugin.toml",
            format!("{}\nsurprise = 1\n", manifest("strict", "", "")),
        );
        tmp.write("wrong-name/plugin.toml", manifest("other-name", "", ""));
        tmp.write(
            "future/plugin.toml",
            manifest("future", "", "").replace("schema = 1", "schema = 9"),
        );
        tmp.write(
            "escape/plugin.toml",
            manifest("escape", "", "").replace("main.wasm", "../main.wasm"),
        );
        tmp.write(
            "unknown/plugin.toml",
            manifest("unknown", "", "\"root.everything\""),
        );
        let found = scan(Some(tmp.path()), &lumina());
        assert_eq!(found.installed, []);
        let skipped: Vec<(&str, &str)> = found
            .skipped
            .iter()
            .map(|s| (s.folder.as_str(), s.reason.as_str()))
            .collect();
        assert_eq!(skipped.len(), 7, "{skipped:?}");
        assert!(
            skipped
                .iter()
                .any(|(f, r)| *f == "empty" && r.contains("no plugin.toml"))
        );
        assert!(
            skipped
                .iter()
                .any(|(f, r)| *f == "wrong-name" && r.contains("other-name"))
        );
        for (folder, reason) in &skipped {
            assert_ne!(*folder, "");
            assert!(!reason.is_empty() && !reason.contains('\n'), "{reason:?}");
        }
    }

    #[test]
    fn a_manifest_that_is_too_big_is_not_read() {
        let tmp = TempDir::new();
        let big = manifest(
            "big",
            &format!("description = \"{}\"", "x".repeat(70_000)),
            "",
        );
        tmp.write("big/plugin.toml", big);
        let found = scan(Some(tmp.path()), &lumina());
        assert_eq!(found.installed, []);
        assert!(found.skipped[0].reason.contains("larger than"));
    }

    #[test]
    fn a_plugin_that_needs_a_newer_lumina_or_no_module_cannot_be_turned_on() {
        let tmp = TempDir::new();
        tmp.write(
            "newer/plugin.toml",
            manifest("newer", "min_lumina_version = \"2.0.0\"", ""),
        );
        tmp.write(
            "text/plugin.toml",
            manifest("text", "", "").replace("main.wasm", "main.wat"),
        );
        tmp.write(
            "fine/plugin.toml",
            manifest("fine", "min_lumina_version = \"0.1.0\"", ""),
        );
        let found = scan(Some(tmp.path()), &lumina());
        let problem = |id: &str| {
            found
                .get(&ExtensionId::new(id).unwrap())
                .unwrap()
                .problem
                .clone()
        };
        assert!(problem("newer").unwrap().contains("2.0.0"));
        assert!(problem("text").unwrap().contains(".wasm"));
        assert_eq!(problem("fine"), None);
    }

    #[test]
    fn only_so_many_folders_are_looked_at() {
        let tmp = TempDir::new();
        for number in 0..MAX_PLUGINS + 3 {
            let id = format!("plugin-{number:03}");
            tmp.write(&format!("{id}/plugin.toml"), manifest(&id, "", ""));
        }
        let found = scan(Some(tmp.path()), &lumina());
        assert_eq!(found.installed.len(), MAX_PLUGINS);
        assert_eq!(found.skipped.len(), 3);
        assert!(found.skipped[0].reason.contains("first 64"));
    }
}
