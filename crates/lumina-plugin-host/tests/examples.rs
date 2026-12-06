//! The example plugins in `examples/plugins` are tested like any other code:
//! each one's `.wasm` is what its `.wat` assembles to, it loads with exactly
//! what its manifest asks for, and it does what its description says.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use lumina_plugin::{Permission, PluginManifest};
use lumina_plugin_host::{Granted, Limits, Plugin, ServiceError, Services};

/// What the plugin did to the application, shared with the test.
#[derive(Default)]
struct World {
    panel: String,
    storage: HashMap<String, Vec<u8>>,
}

struct Fake(Arc<Mutex<World>>);

impl Services for Fake {
    fn storage_get(&mut self, key: &str) -> Result<Option<Vec<u8>>, ServiceError> {
        Ok(self.0.lock().unwrap().storage.get(key).cloned())
    }

    fn storage_set(&mut self, key: &str, value: &[u8]) -> Result<(), ServiceError> {
        self.0
            .lock()
            .unwrap()
            .storage
            .insert(key.to_owned(), value.to_vec());
        Ok(())
    }

    fn set_panel(&mut self, text: &str) -> Result<(), ServiceError> {
        text.clone_into(&mut self.0.lock().unwrap().panel);
        Ok(())
    }
}

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins")
}

fn manifest(folder: &Path) -> PluginManifest {
    let text = fs::read_to_string(folder.join("plugin.toml")).unwrap();
    PluginManifest::from_toml(&text).unwrap()
}

/// Loads the example with everything its manifest asks for.
fn load(name: &str, world: &Arc<Mutex<World>>) -> Plugin {
    let folder = examples().join(name);
    let manifest = manifest(&folder);
    Plugin::load_from_folder(
        &folder,
        &manifest,
        Granted::all_requested(&manifest),
        Box::new(Fake(Arc::clone(world))),
        Limits::default(),
        0,
    )
    .unwrap()
}

fn panel(world: &Arc<Mutex<World>>) -> String {
    world.lock().unwrap().panel.clone()
}

#[test]
fn every_example_is_what_its_text_assembles_to() {
    let mut seen = 0;
    for entry in fs::read_dir(examples()).unwrap() {
        let folder = entry.unwrap().path();
        if !folder.is_dir() {
            // The README.
            continue;
        }
        let assembled = wat::parse_file(folder.join("main.wat")).unwrap();
        let committed = fs::read(folder.join("main.wasm")).unwrap();
        assert_eq!(
            assembled,
            committed,
            "{} is out of date: assemble main.wat again (see examples/plugins/README.md)",
            folder.display()
        );
        // The folder is named after the plugin, as Lumina requires.
        assert_eq!(
            manifest(&folder).meta.id.as_str(),
            folder.file_name().unwrap().to_str().unwrap()
        );
        seen += 1;
    }
    assert_eq!(seen, 2, "a new example needs its tests here");
}

#[test]
fn an_example_does_not_load_without_what_it_asks_for() {
    for name in ["word-count", "remember-count"] {
        let folder = examples().join(name);
        let manifest = manifest(&folder);
        for missing in &manifest.permissions.requested {
            let granted = Granted::new(
                &manifest,
                manifest
                    .permissions
                    .requested
                    .iter()
                    .copied()
                    .filter(|p| p != missing),
            );
            // `messages.read` is not a function, so the plugin loads without
            // it and is simply never given a message; the others are imports.
            let loaded = Plugin::load_from_folder(
                &folder,
                &manifest,
                granted,
                Box::new(Fake(Arc::default())),
                Limits::default(),
                0,
            );
            assert_eq!(
                loaded.is_ok(),
                *missing == Permission::MessagesRead,
                "{name} without {missing}"
            );
        }
    }
}

#[test]
fn word_count_counts_the_words_of_the_messages_it_is_given() {
    let world = Arc::default();
    let mut plugin = load("word-count", &world);
    assert_eq!(panel(&world), "", "nothing before the first message");
    assert!(plugin.message("hello there world", 1).unwrap());
    assert_eq!(panel(&world), "3 words in the messages seen");
    // Runs of spaces and line breaks are one separator; an empty one adds none.
    plugin.message("  two\n\n  more\twords  ", 2).unwrap();
    assert_eq!(panel(&world), "6 words in the messages seen");
    plugin.message("", 3).unwrap();
    plugin.message("   ", 4).unwrap();
    assert_eq!(panel(&world), "6 words in the messages seen");
    // Numbers of several digits.
    plugin.message(&"w ".repeat(94), 5).unwrap();
    assert_eq!(panel(&world), "100 words in the messages seen");
    assert_eq!(plugin.stopped(), None);
}

#[test]
fn word_count_is_not_given_messages_without_the_permission() {
    let folder = examples().join("word-count");
    let manifest = manifest(&folder);
    let world: Arc<Mutex<World>> = Arc::default();
    let mut plugin = Plugin::load_from_folder(
        &folder,
        &manifest,
        Granted::new(&manifest, [Permission::UiPanels]),
        Box::new(Fake(Arc::clone(&world))),
        Limits::default(),
        0,
    )
    .unwrap();
    assert!(!plugin.message("secret words", 1).unwrap());
    assert_eq!(panel(&world), "");
}

#[test]
fn word_count_copes_with_the_longest_message_it_is_ever_given() {
    let world = Arc::default();
    let mut plugin = load("word-count", &world);
    let limits = Limits::default();
    plugin
        .message(&"é ".repeat(limits.max_event_bytes), 1)
        .unwrap();
    // The text is cut at the limit: 16 KiB of two-byte letters and spaces.
    assert!(panel(&world).ends_with(" words in the messages seen"));
    assert_eq!(plugin.stopped(), None);
}

#[test]
fn remember_count_keeps_its_total_between_runs() {
    let world = Arc::default();
    {
        let mut plugin = load("remember-count", &world);
        assert_eq!(panel(&world), "", "nothing saved yet, nothing shown");
        plugin.message("one", 1).unwrap();
        plugin.message("two", 2).unwrap();
        assert_eq!(panel(&world), "2 messages seen, kept between runs");
        assert_eq!(world.lock().unwrap().storage["total"], b"2");
    }
    // A new run of the plugin, with the same storage, picks up where it was.
    let mut again = load("remember-count", &world);
    assert_eq!(panel(&world), "2 messages seen, kept between runs");
    again.message("three", 3).unwrap();
    assert_eq!(panel(&world), "3 messages seen, kept between runs");
    assert_eq!(world.lock().unwrap().storage["total"], b"3");
}

#[test]
fn remember_count_ignores_a_saved_value_that_is_not_a_number() {
    let world: Arc<Mutex<World>> = Arc::default();
    world
        .lock()
        .unwrap()
        .storage
        .insert("total".to_owned(), b"12abc".to_vec());
    let mut plugin = load("remember-count", &world);
    // Reads the digits it can, as the next run would.
    assert_eq!(panel(&world), "12 messages seen, kept between runs");
    plugin.message("x", 1).unwrap();
    assert_eq!(panel(&world), "13 messages seen, kept between runs");

    let empty: Arc<Mutex<World>> = Arc::default();
    empty
        .lock()
        .unwrap()
        .storage
        .insert("total".to_owned(), b"zzz".to_vec());
    let mut plugin = load("remember-count", &empty);
    plugin.message("x", 1).unwrap();
    assert_eq!(panel(&empty), "1 messages seen, kept between runs");
}
