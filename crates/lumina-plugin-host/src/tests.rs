//! The runtime against real modules, written in WebAssembly text.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use lumina_plugin::{Permission, PluginManifest};

use crate::abi::code;
use crate::{CallError, Granted, Limits, LoadError, LogLevel, Plugin, ServiceError, Services};

/// What the services were asked, in order, for the tests to look at after the
/// plugin has taken them away.
#[derive(Debug, Default)]
struct Record {
    logs: Vec<(LogLevel, String)>,
    sent: Vec<String>,
    panel: Option<String>,
    accent: Option<u32>,
    notes: Vec<String>,
    fetched: Vec<String>,
    storage: BTreeMap<String, Vec<u8>>,
}

#[derive(Clone, Debug, Default)]
struct Recorder(Arc<Mutex<Record>>);

impl Recorder {
    fn with<T>(&self, f: impl FnOnce(&mut Record) -> T) -> T {
        f(&mut self.0.lock().unwrap())
    }
}

impl Services for Recorder {
    fn log(&mut self, level: LogLevel, text: &str) {
        self.with(|r| r.logs.push((level, text.to_owned())));
    }
    fn send_message(&mut self, text: &str) -> Result<(), ServiceError> {
        self.with(|r| r.sent.push(text.to_owned()));
        Ok(())
    }
    fn storage_get(&mut self, key: &str) -> Result<Option<Vec<u8>>, ServiceError> {
        Ok(self.with(|r| r.storage.get(key).cloned()))
    }
    fn storage_set(&mut self, key: &str, value: &[u8]) -> Result<(), ServiceError> {
        self.with(|r| r.storage.insert(key.to_owned(), value.to_vec()));
        Ok(())
    }
    fn set_panel(&mut self, text: &str) -> Result<(), ServiceError> {
        self.with(|r| r.panel = Some(text.to_owned()));
        Ok(())
    }
    fn set_accent(&mut self, rgb: u32) -> Result<(), ServiceError> {
        self.with(|r| r.accent = Some(rgb));
        Ok(())
    }
    fn notify(&mut self, text: &str) -> Result<(), ServiceError> {
        self.with(|r| r.notes.push(text.to_owned()));
        Ok(())
    }
    fn http_get(&mut self, url: &str) -> Result<Vec<u8>, ServiceError> {
        self.with(|r| r.fetched.push(url.to_owned()));
        Ok(b"the answer".to_vec())
    }
}

fn manifest(requested: &[&str]) -> PluginManifest {
    let list: Vec<String> = requested.iter().map(|p| format!("\"{p}\"")).collect();
    PluginManifest::from_toml(&format!(
        "[plugin]\nschema = 1\nid = \"test-plugin\"\nname = \"Test\"\nversion = \"0.1.0\"\n\
         entry = \"main.wasm\"\n[permissions]\nrequested = [{}]\n",
        list.join(", ")
    ))
    .unwrap()
}

/// The one import every plugin may have, and, after what the test brings, a
/// memory and an `alloc` that always answers the same place. (WebAssembly text
/// wants the imports first.)
const LOG_IMPORT: &str = r#"(import "lumina" "log" (func $log (param i32 i32 i32) (result i32)))"#;
const MEMORY_AND_ALLOC: &str = r#"
    (memory (export "memory") 1)
    (func (export "alloc") (param i32) (result i32) (i32.const 4096))
"#;

fn module(body: &str) -> Vec<u8> {
    wat::parse_str(format!("(module {LOG_IMPORT} {body} {MEMORY_AND_ALLOC})")).unwrap()
}

/// Loads `body` as a plugin that asked for, and was granted, `permissions`.
fn load(permissions: &[&str], body: &str, limits: Limits) -> Result<(Plugin, Recorder), LoadError> {
    let manifest = manifest(permissions);
    let recorder = Recorder::default();
    let plugin = Plugin::load(
        &manifest,
        &module(body),
        Granted::all_requested(&manifest),
        Box::new(recorder.clone()),
        limits,
        0,
    )?;
    Ok((plugin, recorder))
}

fn load_ok(permissions: &[&str], body: &str) -> (Plugin, Recorder) {
    load(permissions, body, Limits::default()).unwrap()
}

// ----------------------------------------------------------------- permissions

const PANEL_IMPORT: &str =
    r#"(import "lumina" "panel_set" (func $panel_set (param i32 i32) (result i32)))"#;

#[test]
fn a_plugin_that_imports_a_function_it_was_not_granted_does_not_load() {
    let manifest = manifest(&["ui.panels"]);
    // Asked for, but the user approved nothing.
    let result = Plugin::load(
        &manifest,
        &module(PANEL_IMPORT),
        Granted::nothing(&manifest),
        Box::new(Recorder::default()),
        Limits::default(),
        0,
    );
    assert_eq!(
        result.unwrap_err(),
        LoadError::NotGranted {
            function: "panel_set".to_owned(),
            permission: Permission::UiPanels,
        }
    );
}

#[test]
fn a_plugin_that_never_asked_cannot_be_granted_a_function_by_the_user_approving_it() {
    // It asked for nothing; the approval is for the network anyway.
    let manifest = manifest(&[]);
    let granted = Granted::new(&manifest, [Permission::Network]);
    let body = r#"(import "lumina" "http_get"
        (func (param i32 i32 i32 i32) (result i32)))"#;
    let result = Plugin::load(
        &manifest,
        &module(body),
        granted,
        Box::new(Recorder::default()),
        Limits::default(),
        0,
    );
    assert!(matches!(
        result,
        Err(LoadError::NotGranted {
            permission: Permission::Network,
            ..
        })
    ));
}

#[test]
fn every_function_loads_with_its_permission_and_fails_without_it() {
    let imports = [
        (
            "send_message",
            "(param i32 i32) (result i32)",
            Permission::MessagesSend,
        ),
        (
            "storage_get",
            "(param i32 i32 i32 i32) (result i32)",
            Permission::Storage,
        ),
        (
            "storage_set",
            "(param i32 i32 i32 i32) (result i32)",
            Permission::Storage,
        ),
        (
            "panel_set",
            "(param i32 i32) (result i32)",
            Permission::UiPanels,
        ),
        (
            "style_accent",
            "(param i32) (result i32)",
            Permission::UiStyle,
        ),
        (
            "notify",
            "(param i32 i32) (result i32)",
            Permission::Notifications,
        ),
        (
            "http_get",
            "(param i32 i32 i32 i32) (result i32)",
            Permission::Network,
        ),
    ];
    for (name, signature, permission) in imports {
        let body = format!(r#"(import "lumina" "{name}" (func {signature}))"#);
        let with = load(&[permission.as_str()], &body, Limits::default());
        assert!(with.is_ok(), "{name} with {permission}: {:?}", with.err());
        // Asking for another permission is not enough.
        let other = if permission == Permission::Storage {
            Permission::Network
        } else {
            Permission::Storage
        };
        let without = load(&[other.as_str()], &body, Limits::default());
        assert!(
            matches!(without, Err(LoadError::NotGranted { permission: p, .. }) if p == permission),
            "{name} without {permission}"
        );
    }
}

#[test]
fn a_grant_made_for_another_plugin_is_refused() {
    let one = manifest(&["ui.panels"]);
    let other = PluginManifest::from_toml(
        "[plugin]\nschema = 1\nid = \"other-plugin\"\nname = \"O\"\nversion = \"0.1.0\"\n\
         entry = \"main.wasm\"\n[permissions]\nrequested = [\"ui.panels\"]\n",
    )
    .unwrap();
    let result = Plugin::load(
        &one,
        &module(PANEL_IMPORT),
        Granted::all_requested(&other),
        Box::new(Recorder::default()),
        Limits::default(),
        0,
    );
    assert!(matches!(result, Err(LoadError::GrantedToAnother { .. })));
}

#[test]
fn only_functions_in_the_table_can_be_imported() {
    for (module_name, name) in [
        ("lumina", "get_token"),
        ("lumina", "read_file"),
        ("env", "log"),
        ("wasi_snapshot_preview1", "fd_write"),
        ("lumina", ""),
    ] {
        let body = format!(r#"(import "{module_name}" "{name}" (func))"#);
        let result = load(&[], &body, Limits::default());
        assert!(
            matches!(result, Err(LoadError::UnknownImport { .. })),
            "{module_name}.{name}: {:?}",
            result.err()
        );
    }
}

#[test]
fn a_plugin_cannot_import_a_memory_a_table_or_a_global() {
    // The names are those of a real host function: it is the kind that is wrong.
    for import in [
        r#"(import "lumina" "log" (memory 1))"#,
        r#"(import "lumina" "log" (table 1 funcref))"#,
        r#"(import "lumina" "log" (global i32))"#,
    ] {
        let manifest = manifest(&[]);
        let result = Plugin::load(
            &manifest,
            &wat::parse_str(format!("(module {import})")).unwrap(),
            Granted::nothing(&manifest),
            Box::new(Recorder::default()),
            Limits::default(),
            0,
        );
        assert_eq!(
            result.unwrap_err(),
            LoadError::ImportNotAFunction {
                module: "lumina".to_owned(),
                name: "log".to_owned()
            },
            "{import}"
        );
    }
}

#[test]
fn a_function_with_the_wrong_signature_does_not_load() {
    let body = r#"(import "lumina" "panel_set" (func (param i32) (result i32)))"#;
    let result = load(&["ui.panels"], body, Limits::default());
    assert!(
        matches!(result, Err(LoadError::Instantiate(_))),
        "{:?}",
        result.err()
    );
}

// --------------------------------------------------------------------- loading

#[test]
fn bytes_that_are_not_a_module_do_not_load() {
    let manifest = manifest(&[]);
    for bytes in [&b""[..], b"not wasm", b"\0asm", b"\0asm\x01\0\0\0garbage"] {
        let result = Plugin::load(
            &manifest,
            bytes,
            Granted::nothing(&manifest),
            Box::new(Recorder::default()),
            Limits::default(),
            0,
        );
        assert!(matches!(result, Err(LoadError::Invalid(_))), "{bytes:?}");
    }
}

#[test]
fn text_is_not_a_module() {
    // `Module::new` of the engine accepts text only with a feature that is off.
    let manifest = manifest(&[]);
    let result = Plugin::load(
        &manifest,
        b"(module)",
        Granted::nothing(&manifest),
        Box::new(Recorder::default()),
        Limits::default(),
        0,
    );
    assert!(matches!(result, Err(LoadError::Invalid(_))));
}

#[test]
fn a_module_over_the_size_limit_is_not_even_parsed() {
    let manifest = manifest(&[]);
    let limits = Limits {
        max_module_bytes: 8,
        ..Limits::default()
    };
    let result = Plugin::load(
        &manifest,
        &module(""),
        Granted::nothing(&manifest),
        Box::new(Recorder::default()),
        limits,
        0,
    );
    assert!(matches!(result, Err(LoadError::TooBig { max: 8, .. })));
}

#[test]
fn a_start_function_is_refused() {
    let result = load(&[], "(func $s) (start $s)", Limits::default());
    assert!(
        matches!(result, Err(LoadError::Invalid(_))),
        "{:?}",
        result.err()
    );
}

#[test]
fn a_handler_without_what_it_needs_to_be_given_text_does_not_load() {
    // No `alloc`.
    let bare = r#"(module (memory (export "memory") 1)
        (func (export "on_message") (param i32 i32)))"#;
    let manifest = manifest(&[]);
    let result = Plugin::load(
        &manifest,
        &wat::parse_str(bare).unwrap(),
        Granted::nothing(&manifest),
        Box::new(Recorder::default()),
        Limits::default(),
        0,
    );
    assert_eq!(
        result.unwrap_err(),
        LoadError::MissingExport {
            handler: "on_message",
            missing: "alloc"
        }
    );
}

#[test]
fn an_export_of_the_wrong_type_does_not_load() {
    let result = load(
        &[],
        r#"(func (export "init") (param i32))"#,
        Limits::default(),
    );
    assert_eq!(result.unwrap_err(), LoadError::WrongExport("init"));
    let result = load(
        &[],
        r#"(global (export "init") i32 (i32.const 0))"#,
        Limits::default(),
    );
    assert_eq!(result.unwrap_err(), LoadError::WrongExport("init"));
}

#[test]
fn init_runs_once_as_the_plugin_loads() {
    let body = r#"(data (i32.const 0) "ready")
        (func (export "init")
            (drop (call $log (i32.const 2) (i32.const 0) (i32.const 5))))"#;
    let (_plugin, recorder) = load_ok(&[], body);
    assert_eq!(
        recorder.with(|r| r.logs.clone()),
        [(LogLevel::Info, "ready".to_owned())]
    );
}

#[test]
fn an_init_that_fails_means_the_plugin_does_not_load() {
    let result = load(
        &[],
        r#"(func (export "init") unreachable)"#,
        Limits::default(),
    );
    assert!(matches!(
        result,
        Err(LoadError::Init(CallError::Trapped(_)))
    ));
}

#[test]
fn an_init_that_never_ends_means_the_plugin_does_not_load() {
    let result = load(
        &[],
        r#"(func (export "init") (loop (br 0)))"#,
        Limits::default(),
    );
    assert_eq!(result.unwrap_err(), LoadError::Init(CallError::OutOfFuel));
}

// ---------------------------------------------------------------------- events

/// A plugin that shows the text of each message in its panel.
const ECHO: &str = r#"
    (import "lumina" "panel_set" (func $panel_set (param i32 i32) (result i32)))
    (func (export "on_message") (param $ptr i32) (param $len i32)
        (drop (call $panel_set (local.get $ptr) (local.get $len))))
"#;

#[test]
fn a_message_is_handed_to_a_plugin_that_may_read_messages() {
    let (mut plugin, recorder) = load_ok(&["messages.read", "ui.panels"], ECHO);
    assert_eq!(plugin.message("hello there", 0), Ok(true));
    assert_eq!(
        recorder.with(|r| r.panel.clone()).as_deref(),
        Some("hello there")
    );
}

#[test]
fn a_message_is_never_handed_to_a_plugin_that_may_not_read_messages() {
    // It has a handler and a panel, but no `messages.read`.
    let (mut plugin, recorder) = load_ok(&["ui.panels"], ECHO);
    assert_eq!(plugin.message("private words", 0), Ok(false));
    assert_eq!(recorder.with(|r| r.panel.clone()), None);
}

#[test]
fn a_plugin_without_a_handler_is_not_given_the_message() {
    let (mut plugin, _) = load_ok(&["messages.read"], "");
    assert_eq!(plugin.message("hi", 0), Ok(false));
    assert_eq!(plugin.act("click", 0), Ok(false));
}

#[test]
fn long_text_is_cut_at_a_character_boundary() {
    let limits = Limits {
        max_event_bytes: 4,
        ..Limits::default()
    };
    let (mut plugin, recorder) = load(&["messages.read", "ui.panels"], ECHO, limits).unwrap();
    plugin.message("ab日本", 0).unwrap();
    // `ab` and then one three-byte character would be five bytes.
    assert_eq!(recorder.with(|r| r.panel.clone()).as_deref(), Some("ab"));
}

#[test]
fn an_alloc_that_answers_outside_its_memory_stops_the_plugin() {
    // An `alloc` that points past the end of the memory.
    let wasm = wat::parse_str(
        r#"(module (memory (export "memory") 1)
            (func (export "alloc") (param i32) (result i32) (i32.const 70000))
            (func (export "on_message") (param i32 i32)))"#,
    )
    .unwrap();
    let manifest = manifest(&["messages.read", "ui.panels"]);
    let mut plugin = Plugin::load(
        &manifest,
        &wasm,
        Granted::all_requested(&manifest),
        Box::new(Recorder::default()),
        Limits::default(),
        0,
    )
    .unwrap();
    assert!(matches!(plugin.message("x", 0), Err(CallError::Trapped(_))));
    assert!(plugin.stopped().is_some());
}

// ---------------------------------------------------------------------- acting

const SAYS_HELLO: &str = r#"
    (import "lumina" "send_message" (func $send (param i32 i32) (result i32)))
    (data (i32.const 0) "hello")
    (func (export "on_action") (param i32 i32)
        (drop (call $send (i32.const 0) (i32.const 5))))
    (func (export "on_message") (param i32 i32)
        (drop (call $send (i32.const 0) (i32.const 5))))
"#;

#[test]
fn a_message_is_sent_while_the_user_acts() {
    let (mut plugin, recorder) = load_ok(&["messages.send"], SAYS_HELLO);
    assert_eq!(plugin.act("hello-button", 0), Ok(true));
    assert_eq!(recorder.with(|r| r.sent.clone()), ["hello"]);
}

#[test]
fn a_plugin_cannot_send_in_answer_to_a_message() {
    // `on_message` tries to send. With both permissions that is an auto-reply.
    let (mut plugin, recorder) = load_ok(&["messages.send", "messages.read"], SAYS_HELLO);
    assert_eq!(plugin.message("hi", 0), Ok(true));
    assert_eq!(plugin.message("hi again", 1_000), Ok(true));
    assert!(recorder.with(|r| r.sent.is_empty()), "nothing was sent");
}

#[test]
fn a_plugin_cannot_send_from_its_init() {
    let body = r#"
        (import "lumina" "send_message" (func $send (param i32 i32) (result i32)))
        (data (i32.const 0) "hello")
        (func (export "init") (drop (call $send (i32.const 0) (i32.const 5))))
    "#;
    let (_plugin, recorder) = load_ok(&["messages.send"], body);
    assert!(recorder.with(|r| r.sent.is_empty()));
}

#[test]
fn one_action_sends_one_message() {
    let body = r#"
        (import "lumina" "send_message" (func $send (param i32 i32) (result i32)))
        (data (i32.const 0) "hello")
        (func (export "on_action") (param i32 i32)
            (drop (call $send (i32.const 0) (i32.const 5)))
            (drop (call $send (i32.const 0) (i32.const 5)))
            (drop (call $send (i32.const 0) (i32.const 5))))
    "#;
    let (mut plugin, recorder) = load_ok(&["messages.send"], body);
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.sent.len()), 1);
}

#[test]
fn messages_are_limited_to_a_few_in_a_while_however_often_the_user_acts() {
    let (mut plugin, recorder) = load_ok(&["messages.send"], SAYS_HELLO);
    for second in 0..10 {
        plugin.act("go", second * 100).unwrap();
    }
    assert_eq!(recorder.with(|r| r.sent.len()), 5, "five in ten seconds");
    // Ten seconds after the first one, there is room again.
    plugin.act("go", 10_000).unwrap();
    assert_eq!(recorder.with(|r| r.sent.len()), 6);
}

#[test]
fn an_empty_message_is_refused_and_does_not_use_up_the_action() {
    let body = r#"
        (import "lumina" "send_message" (func $send (param i32 i32) (result i32)))
        (data (i32.const 0) "   hello")
        (func (export "on_action") (param i32 i32)
            (drop (call $send (i32.const 0) (i32.const 3)))
            (drop (call $send (i32.const 3) (i32.const 5))))
    "#;
    let (mut plugin, recorder) = load_ok(&["messages.send"], body);
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.sent.clone()), ["hello"]);
}

#[test]
fn the_grant_to_act_ends_with_the_action() {
    // `act` returns; a later message must not find the gesture still open.
    let (mut plugin, recorder) = load_ok(&["messages.send", "messages.read"], SAYS_HELLO);
    plugin.act("go", 0).unwrap();
    plugin.message("hi", 20_000).unwrap();
    assert_eq!(recorder.with(|r| r.sent.len()), 1, "only the action sent");
}

// ------------------------------------------------------------------ the rest

#[test]
fn storage_keeps_and_gives_back_what_the_plugin_stored() {
    let body = r#"
        (import "lumina" "storage_set" (func $set (param i32 i32 i32 i32) (result i32)))
        (import "lumina" "storage_get" (func $get (param i32 i32 i32 i32) (result i32)))
        (import "lumina" "panel_set" (func $panel (param i32 i32) (result i32)))
        (data (i32.const 0) "countvalue")
        (func (export "on_action") (param i32 i32)
            (local $n i32)
            (drop (call $set (i32.const 0) (i32.const 5) (i32.const 5) (i32.const 5)))
            (local.set $n (call $get (i32.const 0) (i32.const 5) (i32.const 100) (i32.const 16)))
            (drop (call $panel (i32.const 100) (local.get $n))))
    "#;
    let (mut plugin, recorder) = load_ok(&["storage", "ui.panels"], body);
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.panel.clone()).as_deref(), Some("value"));
    assert_eq!(
        recorder.with(|r| r.storage.get("count").cloned()),
        Some(b"value".to_vec())
    );
}

/// Calls `import` and shows what it answered as the panel: the answer's number
/// as text is not needed, only whether it is the one expected.
fn answer_shown(permissions: &[&str], declare: &str, call: &str) -> (Plugin, Recorder) {
    let body = format!(
        r#"{declare}
        (import "lumina" "panel_set" (func $panel (param i32 i32) (result i32)))
        (data (i32.const 0) "yes")
        (func (export "on_action") (param i32 i32)
            (if (i32.eq {call}) (then (drop (call $panel (i32.const 0) (i32.const 3))))))"#
    );
    let mut all = permissions.to_vec();
    all.push("ui.panels");
    load_ok(&all, &body)
}

#[test]
fn a_missing_key_and_a_small_buffer_are_answers_not_failures() {
    let declare =
        r#"(import "lumina" "storage_get" (func $get (param i32 i32 i32 i32) (result i32)))"#;
    let (mut plugin, recorder) = answer_shown(
        &["storage"],
        declare,
        &format!(
            "(call $get (i32.const 0) (i32.const 3) (i32.const 100) (i32.const 8)) (i32.const {})",
            code::NOT_FOUND
        ),
    );
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.panel.clone()).as_deref(), Some("yes"));

    // A value of ten bytes does not fit in a buffer of four.
    let (mut plugin, recorder) = answer_shown(
        &["storage"],
        declare,
        &format!(
            "(call $get (i32.const 0) (i32.const 3) (i32.const 100) (i32.const 4)) (i32.const {})",
            code::TOO_SMALL
        ),
    );
    recorder.with(|r| r.storage.insert("yes".to_owned(), vec![b'x'; 10]));
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.panel.clone()).as_deref(), Some("yes"));
    assert!(plugin.stopped().is_none());
}

#[test]
fn bad_arguments_are_codes_and_never_stop_the_plugin() {
    // Each call is wrong in its own way and must answer -1; the panel shows
    // "yes" only if every one of them did.
    let declare = r#"(import "lumina" "style_accent" (func $accent (param i32) (result i32)))
        (import "lumina" "notify" (func $notify (param i32 i32) (result i32)))"#;
    let call = format!(
        "(i32.add
            (i32.add
                (call $log (i32.const 2) (i32.const 1000000) (i32.const 10))
                (call $log (i32.const 9) (i32.const 0) (i32.const 3)))
            (i32.add
                (call $accent (i32.const 16777216))
                (call $notify (i32.const 0) (i32.const -1)))) (i32.const {})",
        4 * code::BAD_ARGUMENT
    );
    let (mut plugin, recorder) = answer_shown(&["ui.style", "notifications"], declare, &call);
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.panel.clone()).as_deref(), Some("yes"));
    assert!(recorder.with(|r| r.accent.is_none() && r.notes.is_empty()));
    assert!(plugin.stopped().is_none());
}

#[test]
fn text_that_is_not_utf8_is_refused() {
    let body = r#"
        (import "lumina" "panel_set" (func $panel (param i32 i32) (result i32)))
        (data (i32.const 0) "\ff\fe")
        (func (export "on_action") (param i32 i32)
            (drop (call $panel (i32.const 0) (i32.const 2))))
    "#;
    let (mut plugin, recorder) = load_ok(&["ui.panels"], body);
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.panel.clone()), None);
}

#[test]
fn the_accent_the_notification_and_the_fetch_reach_the_services() {
    let body = r#"
        (import "lumina" "style_accent" (func $accent (param i32) (result i32)))
        (import "lumina" "notify" (func $notify (param i32 i32) (result i32)))
        (import "lumina" "http_get" (func $get (param i32 i32 i32 i32) (result i32)))
        (import "lumina" "panel_set" (func $panel (param i32 i32) (result i32)))
        (data (i32.const 0) "https://example.com/")
        (func (export "on_action") (param i32 i32)
            (local $n i32)
            (drop (call $accent (i32.const 0x336699)))
            (drop (call $notify (i32.const 0) (i32.const 5)))
            (local.set $n (call $get (i32.const 0) (i32.const 20) (i32.const 200) (i32.const 64)))
            (drop (call $panel (i32.const 200) (local.get $n))))
    "#;
    let (mut plugin, recorder) =
        load_ok(&["ui.style", "notifications", "network", "ui.panels"], body);
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.accent), Some(0x33_66_99));
    assert_eq!(recorder.with(|r| r.notes.clone()), ["https"]);
    assert_eq!(
        recorder.with(|r| r.fetched.clone()),
        ["https://example.com/"]
    );
    assert_eq!(
        recorder.with(|r| r.panel.clone()).as_deref(),
        Some("the answer")
    );
}

#[test]
fn notifications_are_limited_to_a_few_in_a_while() {
    let body = r#"
        (import "lumina" "notify" (func $notify (param i32 i32) (result i32)))
        (data (i32.const 0) "ping")
        (func (export "on_action") (param i32 i32)
            (drop (call $notify (i32.const 0) (i32.const 4)))
            (drop (call $notify (i32.const 0) (i32.const 4)))
            (drop (call $notify (i32.const 0) (i32.const 4)))
            (drop (call $notify (i32.const 0) (i32.const 4)))
            (drop (call $notify (i32.const 0) (i32.const 4))))
    "#;
    let (mut plugin, recorder) = load_ok(&["notifications"], body);
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.notes.len()), 3);
}

#[test]
fn a_service_that_refuses_is_a_code_to_the_plugin() {
    struct Refuses;
    impl Services for Refuses {}
    let manifest = manifest(&["ui.panels"]);
    let body = r#"
        (import "lumina" "panel_set" (func $panel (param i32 i32) (result i32)))
        (data (i32.const 0) "x")
        (func (export "on_action") (param i32 i32)
            (if (i32.eq (call $panel (i32.const 0) (i32.const 1)) (i32.const -3))
                (then (drop (call $log (i32.const 2) (i32.const 0) (i32.const 1))))))
    "#;
    let mut plugin = Plugin::load(
        &manifest,
        &module(body),
        Granted::all_requested(&manifest),
        Box::new(Refuses),
        Limits::default(),
        0,
    )
    .unwrap();
    assert_eq!(plugin.act("go", 0), Ok(true));
    assert!(plugin.stopped().is_none());
}

#[test]
fn each_plugin_has_services_of_its_own() {
    let manifest = manifest(&["ui.panels", "messages.read"]);
    let (a, b) = (Recorder::default(), Recorder::default());
    let load = |services: &Recorder| {
        Plugin::load(
            &manifest,
            &module(ECHO),
            Granted::all_requested(&manifest),
            Box::new(services.clone()),
            Limits::default(),
            0,
        )
        .unwrap()
    };
    let (mut first, mut second) = (load(&a), load(&b));
    first.message("for the first", 0).unwrap();
    second.message("for the second", 0).unwrap();
    assert_eq!(
        a.with(|r| r.panel.clone()).as_deref(),
        Some("for the first")
    );
    assert_eq!(
        b.with(|r| r.panel.clone()).as_deref(),
        Some("for the second")
    );
}

// ---------------------------------------------------------------------- limits

#[test]
fn a_plugin_that_never_ends_is_stopped_and_stays_stopped() {
    let body = r#"(func (export "on_action") (param i32 i32) (loop (br 0)))"#;
    let (mut plugin, _) = load_ok(&[], body);
    assert_eq!(plugin.act("go", 0), Err(CallError::OutOfFuel));
    assert!(plugin.stopped().is_some());
    assert!(matches!(plugin.act("go", 1), Err(CallError::Stopped(_))));
    assert!(matches!(
        plugin.message("x", 2),
        Ok(false) | Err(CallError::Stopped(_))
    ));
}

#[test]
fn the_allowance_is_per_call_not_for_the_life_of_the_plugin() {
    // Each action does a little work: many of them must all succeed.
    let body = r#"(func (export "on_action") (param i32 i32)
        (local $i i32)
        (loop $again
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br_if $again (i32.lt_u (local.get $i) (i32.const 1000)))))"#;
    let limits = Limits {
        fuel_per_call: 100_000,
        ..Limits::default()
    };
    let (mut plugin, _) = load(&[], body, limits).unwrap();
    for _ in 0..200 {
        assert_eq!(plugin.act("go", 0), Ok(true));
    }
}

#[test]
fn a_trap_stops_the_plugin_and_does_not_reach_the_caller_as_a_panic() {
    let body = r#"(func (export "on_action") (param i32 i32) unreachable)"#;
    let (mut plugin, _) = load_ok(&[], body);
    assert!(matches!(plugin.act("go", 0), Err(CallError::Trapped(_))));
    assert!(matches!(plugin.act("go", 0), Err(CallError::Stopped(_))));
}

#[test]
fn runaway_recursion_is_a_failure_of_the_plugin_not_of_the_application() {
    let body = r#"(func $f (call $f))
        (func (export "on_action") (param i32 i32) (call $f))"#;
    let (mut plugin, _) = load_ok(&[], body);
    assert!(matches!(plugin.act("go", 0), Err(CallError::Trapped(_))));
}

#[test]
fn memory_cannot_grow_past_the_limit_and_a_plugin_that_asks_is_told_so() {
    // 1 page is 64 KiB: allow 4 pages, and ask for 100 more.
    let body = r#"(func (export "on_action") (param i32 i32)
        (if (i32.ne (memory.grow (i32.const 100)) (i32.const -1)) (then unreachable)))"#;
    let limits = Limits {
        max_memory_bytes: 4 * 65_536,
        ..Limits::default()
    };
    let (mut plugin, _) = load(&[], body, limits).unwrap();
    assert_eq!(
        plugin.act("go", 0),
        Ok(true),
        "the grow answered -1, as it should"
    );
}

#[test]
fn a_module_that_starts_with_more_memory_than_allowed_does_not_load() {
    let wasm = wat::parse_str(r#"(module (memory (export "memory") 1000))"#).unwrap();
    let manifest = manifest(&[]);
    let result = Plugin::load(
        &manifest,
        &wasm,
        Granted::nothing(&manifest),
        Box::new(Recorder::default()),
        Limits::default(),
        0,
    );
    assert!(
        matches!(result, Err(LoadError::Instantiate(_))),
        "{:?}",
        result.err()
    );
}

#[test]
fn a_module_with_two_memories_does_not_load() {
    let wasm = wat::parse_str("(module (memory 1) (memory 1))").unwrap();
    let manifest = manifest(&[]);
    let result = Plugin::load(
        &manifest,
        &wasm,
        Granted::nothing(&manifest),
        Box::new(Recorder::default()),
        Limits::default(),
        0,
    );
    assert!(result.is_err());
}

#[test]
fn too_many_host_calls_in_one_go_are_answered_not_now() {
    // Calls `log` 1000 times: only the first 256 get through.
    let body = r#"(data (i32.const 0) "x")
        (func (export "on_action") (param i32 i32)
            (local $i i32)
            (loop $again
                (drop (call $log (i32.const 2) (i32.const 0) (i32.const 1)))
                (local.set $i (i32.add (local.get $i) (i32.const 1)))
                (br_if $again (i32.lt_u (local.get $i) (i32.const 1000)))))"#;
    let (mut plugin, recorder) = load_ok(&[], body);
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.logs.len()), 256);
    // The count starts again with the next call.
    plugin.act("go", 1).unwrap();
    assert_eq!(recorder.with(|r| r.logs.len()), 512);
}

#[test]
fn a_long_log_line_is_cut_not_refused() {
    let body = r#"(func (export "on_action") (param i32 i32)
        (drop (call $log (i32.const 2) (i32.const 0) (i32.const 5000))))"#;
    let (mut plugin, recorder) = load_ok(&[], body);
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.logs[0].1.len()), 1024);
}

#[test]
fn the_engine_limits_on_what_a_module_may_contain_are_on() {
    // Ten thousand and one functions: more than the strict limits allow.
    let functions = "(func)".repeat(10_001);
    let wasm = wat::parse_str(format!("(module {functions})")).unwrap();
    let manifest = manifest(&[]);
    let result = Plugin::load(
        &manifest,
        &wasm,
        Granted::nothing(&manifest),
        Box::new(Recorder::default()),
        Limits::default(),
        0,
    );
    assert!(
        matches!(result, Err(LoadError::Invalid(_))),
        "{:?}",
        result.err()
    );
}

#[test]
fn an_answer_that_fits_the_buffer_exactly_is_given() {
    let declare =
        r#"(import "lumina" "storage_get" (func $get (param i32 i32 i32 i32) (result i32)))"#;
    // The value `abc` under the key `yes` is three bytes, and so is the buffer.
    let (mut plugin, recorder) = answer_shown(
        &["storage"],
        declare,
        "(call $get (i32.const 0) (i32.const 3) (i32.const 100) (i32.const 3)) (i32.const 3)",
    );
    recorder.with(|r| r.storage.insert("yes".to_owned(), b"abc".to_vec()));
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.panel.clone()).as_deref(), Some("yes"));
}

#[test]
fn a_fetched_answer_over_the_limit_is_not_handed_over() {
    let declare =
        r#"(import "lumina" "http_get" (func $get (param i32 i32 i32 i32) (result i32)))"#;
    let call = format!(
        "(call $get (i32.const 0) (i32.const 3) (i32.const 100) (i32.const 1000)) (i32.const {})",
        code::FAILED
    );
    let body = format!(
        r#"{declare}
        (import "lumina" "panel_set" (func $panel (param i32 i32) (result i32)))
        (data (i32.const 0) "yes")
        (func (export "on_action") (param i32 i32)
            (if (i32.eq {call}) (then (drop (call $panel (i32.const 0) (i32.const 3))))))"#
    );
    // The service answers with ten bytes and the limit is nine.
    let limits = Limits {
        max_http_response_bytes: 9,
        ..Limits::default()
    };
    let (mut plugin, recorder) = load(&["network", "ui.panels"], &body, limits).unwrap();
    plugin.act("go", 0).unwrap();
    assert_eq!(recorder.with(|r| r.panel.clone()).as_deref(), Some("yes"));
    assert_eq!(
        recorder.with(|r| r.fetched.len()),
        1,
        "it was fetched, not given"
    );
}

// ---------------------------------------------------------------------- folder

mod folder {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("lumina-plugin-host-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn manifest_for(entry: &str) -> PluginManifest {
        let mut manifest = manifest(&[]);
        manifest.meta.entry = PathBuf::from(entry);
        manifest
    }

    fn load_from(
        folder: &Folder,
        manifest: &PluginManifest,
        limits: Limits,
    ) -> Result<Plugin, LoadError> {
        Plugin::load_from_folder(
            &folder.0,
            manifest,
            Granted::nothing(manifest),
            Box::new(Recorder::default()),
            limits,
            0,
        )
    }

    #[test]
    fn the_module_named_by_the_entry_is_read_and_loaded() {
        let folder = Folder::new("ok");
        fs::write(folder.0.join("main.wasm"), module("")).unwrap();
        assert!(load_from(&folder, &manifest_for("main.wasm"), Limits::default()).is_ok());
        fs::create_dir_all(folder.0.join("bin")).unwrap();
        fs::write(folder.0.join("bin/plugin.wasm"), module("")).unwrap();
        assert!(load_from(&folder, &manifest_for("bin/plugin.wasm"), Limits::default()).is_ok());
    }

    #[test]
    fn an_entry_that_is_not_wasm_is_refused_before_it_is_read() {
        let folder = Folder::new("not-wasm");
        fs::write(folder.0.join("main.js"), "alert(1)").unwrap();
        let result = load_from(&folder, &manifest_for("main.js"), Limits::default());
        assert_eq!(
            result.unwrap_err(),
            LoadError::NotWasm("main.js".to_owned())
        );
        let result = load_from(&folder, &manifest_for("main"), Limits::default());
        assert!(matches!(result, Err(LoadError::NotWasm(_))));
    }

    #[test]
    fn an_entry_that_leaves_the_folder_is_refused_even_if_the_manifest_was_built_by_hand() {
        let folder = Folder::new("escape");
        for entry in [
            "../main.wasm",
            "/etc/passwd.wasm",
            "a/../../b.wasm",
            "a\\b.wasm",
        ] {
            let result = load_from(&folder, &manifest_for(entry), Limits::default());
            assert!(matches!(result, Err(LoadError::UnsafeEntry(_))), "{entry}");
        }
    }

    #[test]
    fn a_missing_module_is_an_error() {
        let folder = Folder::new("missing");
        let result = load_from(&folder, &manifest_for("main.wasm"), Limits::default());
        assert!(matches!(result, Err(LoadError::Read(_))));
    }

    #[test]
    fn a_module_that_is_too_big_is_refused_without_reading_it_all() {
        let folder = Folder::new("big");
        fs::write(folder.0.join("main.wasm"), vec![0_u8; 10_000]).unwrap();
        let limits = Limits {
            max_module_bytes: 100,
            ..Limits::default()
        };
        let result = load_from(&folder, &manifest_for("main.wasm"), limits);
        assert!(
            // One byte past the limit is all that was read of the 10 000.
            matches!(
                result,
                Err(LoadError::TooBig {
                    size: 101,
                    max: 100
                })
            ),
            "{:?}",
            result.err()
        );
    }
}
