//! A loaded plugin: loading it, calling into it, and stopping it.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::Path;

use lumina_core::is_safe_relative_path;
use lumina_plugin::{Permission, PluginManifest};
use wasmi::{
    Config, EnforcedLimits, Engine, Extern, ExternType, Instance, Linker, Memory, Module, Store,
    StoreLimitsBuilder, TypedFunc,
};

use crate::abi::{self, MODULE, export};
use crate::error::{CallError, LoadError};
use crate::grant::Granted;
use crate::host::{self, State};
use crate::limits::Limits;
use crate::services::Services;

/// A plugin that is loaded and ready to be called.
///
/// Calls are synchronous and bounded (see [`Limits`]): the application should
/// make them from a thread of its own, so that nothing a plugin does can make
/// the window wait. The first call that fails stops the plugin for good, since
/// what it left behind cannot be trusted; load it again to start over.
pub struct Plugin {
    store: Store<State>,
    id: String,
    granted: Granted,
    limits: Limits,
    memory: Option<Memory>,
    alloc: Option<TypedFunc<i32, i32>>,
    on_message: Option<TypedFunc<(i32, i32), ()>>,
    on_action: Option<TypedFunc<(i32, i32), ()>>,
    stopped: Option<String>,
}

impl std::fmt::Debug for Plugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plugin")
            .field("id", &self.id)
            .field("granted", &self.granted)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

impl Plugin {
    /// Loads the plugin of `manifest` from its folder: reads the module its
    /// `entry` names, which must be a `.wasm` file inside `folder`.
    ///
    /// # Errors
    ///
    /// A [`LoadError`] if the entry is not a safe `.wasm` path, cannot be read
    /// or is too big, and for every reason [`Plugin::load`] fails.
    pub fn load_from_folder(
        folder: &Path,
        manifest: &PluginManifest,
        granted: Granted,
        services: Box<dyn Services>,
        limits: Limits,
        now_ms: u64,
    ) -> Result<Self, LoadError> {
        let entry = &manifest.meta.entry;
        if !is_safe_relative_path(entry) {
            return Err(LoadError::UnsafeEntry(entry.display().to_string()));
        }
        if entry
            .extension()
            .is_none_or(|extension| extension != "wasm")
        {
            return Err(LoadError::NotWasm(entry.display().to_string()));
        }
        let file =
            fs::File::open(folder.join(entry)).map_err(|e| LoadError::Read(e.to_string()))?;
        // Read one byte more than allowed, so that a file that grows while it
        // is read cannot get past the limit.
        let mut wasm = Vec::new();
        file.take(limits.max_module_bytes.saturating_add(1))
            .read_to_end(&mut wasm)
            .map_err(|e| LoadError::Read(e.to_string()))?;
        Self::load(manifest, &wasm, granted, services, limits, now_ms)
    }

    /// Loads the plugin of `manifest` from the bytes of its module.
    ///
    /// The module is checked before anything of it runs: it must be valid
    /// WebAssembly within the engine's strict limits, import only functions of
    /// [`abi::FUNCTIONS`], and import none whose permission is not in
    /// `granted`. Then `init` runs, if there is one.
    ///
    /// # Errors
    ///
    /// A [`LoadError`] naming the first thing that is wrong.
    pub fn load(
        manifest: &PluginManifest,
        wasm: &[u8],
        granted: Granted,
        services: Box<dyn Services>,
        limits: Limits,
        now_ms: u64,
    ) -> Result<Self, LoadError> {
        let id = manifest.meta.id.as_str().to_owned();
        if granted.plugin() != &manifest.meta.id {
            return Err(LoadError::GrantedToAnother {
                plugin: id,
                granted_to: granted.plugin().as_str().to_owned(),
            });
        }
        let size = wasm.len() as u64;
        if size > limits.max_module_bytes {
            return Err(LoadError::TooBig {
                size,
                max: limits.max_module_bytes,
            });
        }

        let engine = Engine::new(&engine_config(&limits));
        let module = Module::new(&engine, wasm).map_err(|e| LoadError::Invalid(e.to_string()))?;
        let names = imports_to_link(&module, &granted)?;
        check_exports(&module)?;

        let store_limits = StoreLimitsBuilder::new()
            .memory_size(limits.max_memory_bytes)
            .table_elements(limits.max_table_elements)
            .instances(1)
            .memories(1)
            .trap_on_grow_failure(false)
            .build();
        let mut store = Store::new(&engine, State::new(services, &limits, store_limits));
        store.limiter(|state| &mut state.store_limits);
        store
            .set_fuel(limits.fuel_per_call)
            .map_err(|e| LoadError::Instantiate(e.to_string()))?;

        let mut linker = <Linker<State>>::new(&engine);
        host::link(&mut linker, &names).map_err(|e| LoadError::Instantiate(e.to_string()))?;
        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|e| LoadError::Instantiate(e.to_string()))?;

        let mut plugin = Self {
            memory: memory_of(instance, &store),
            alloc: typed(instance, &store, export::ALLOC)?,
            on_message: typed(instance, &store, export::ON_MESSAGE)?,
            on_action: typed(instance, &store, export::ON_ACTION)?,
            store,
            id,
            granted,
            limits,
            stopped: None,
        };
        if let Some(init) = typed::<(), ()>(instance, &plugin.store, export::INIT)? {
            plugin.enter(now_ms, false).map_err(LoadError::Init)?;
            let result = init.call(&mut plugin.store, ());
            plugin.leave(result).map_err(LoadError::Init)?;
        }
        Ok(plugin)
    }

    /// The identifier of the plugin.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// What the plugin was granted.
    #[must_use]
    pub fn granted(&self) -> &Granted {
        &self.granted
    }

    /// Why the plugin was stopped, if it was.
    #[must_use]
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    /// A message the user can see arrived. Hands its text to the plugin if it
    /// was granted `messages.read` and has an `on_message`; the text is cut to
    /// [`Limits::max_event_bytes`]. `now_ms` is any clock that does not go
    /// backwards, in milliseconds.
    ///
    /// Returns whether the plugin was given the message. A plugin never sends
    /// anything while handling a message: it can only react to a user's action.
    ///
    /// # Errors
    ///
    /// A [`CallError`] if the plugin failed or was already stopped.
    pub fn message(&mut self, content: &str, now_ms: u64) -> Result<bool, CallError> {
        if !self.granted.has(Permission::MessagesRead) {
            return Ok(false);
        }
        let Some(handler) = self.on_message else {
            return Ok(false);
        };
        self.hand_over(content, handler, now_ms, false)?;
        Ok(true)
    }

    /// The user did something that belongs to the plugin (pressed its button,
    /// ran its command), named `action`. Hands the name to the plugin's
    /// `on_action`, during which, and only then, it may send a message.
    ///
    /// Returns whether the plugin has an `on_action` to give it to.
    ///
    /// # Errors
    ///
    /// A [`CallError`] if the plugin failed or was already stopped.
    pub fn act(&mut self, action: &str, now_ms: u64) -> Result<bool, CallError> {
        let Some(handler) = self.on_action else {
            return Ok(false);
        };
        self.hand_over(action, handler, now_ms, true)?;
        Ok(true)
    }

    /// Gives `text` to `handler` through the plugin's `alloc`.
    fn hand_over(
        &mut self,
        text: &str,
        handler: TypedFunc<(i32, i32), ()>,
        now_ms: u64,
        gesture: bool,
    ) -> Result<(), CallError> {
        let (Some(alloc), Some(memory)) = (self.alloc, self.memory) else {
            // Checked at load: a plugin with a handler has both.
            return Err(self.stop("the plugin cannot be given text".to_owned()));
        };
        let text = cut(text, self.limits.max_event_bytes);
        let len = i32::try_from(text.len()).unwrap_or(i32::MAX);

        self.enter(now_ms, gesture)?;
        let result = (|| {
            let ptr = alloc.call(&mut self.store, len)?;
            let offset = usize::try_from(ptr)
                .map_err(|_| wasmi::Error::new("`alloc` returned a negative address"))?;
            memory
                .write(&mut self.store, offset, text.as_bytes())
                .map_err(|_| wasmi::Error::new("`alloc` returned room outside its memory"))?;
            handler.call(&mut self.store, (ptr, len))
        })();
        self.leave(result)
    }

    /// A call into the plugin begins: refuses if it is stopped, and gives it a
    /// full allowance.
    fn enter(&mut self, now_ms: u64, gesture: bool) -> Result<(), CallError> {
        if let Some(why) = &self.stopped {
            return Err(CallError::Stopped(why.clone()));
        }
        if let Err(error) = self.store.set_fuel(self.limits.fuel_per_call) {
            return Err(self.stop(error.to_string()));
        }
        self.store.data_mut().begin(now_ms, gesture);
        Ok(())
    }

    /// A call into the plugin is over: whatever it came to, it is not in the
    /// middle of a user's action any more, and a failure stops it.
    fn leave<T>(&mut self, result: Result<T, wasmi::Error>) -> Result<T, CallError> {
        self.store.data_mut().end();
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                let out_of_fuel = matches!(error.as_trap_code(), Some(wasmi::TrapCode::OutOfFuel));
                let words = if out_of_fuel {
                    "it used up its allowance of work".to_owned()
                } else {
                    error.to_string()
                };
                let stopped = self.stop(words);
                Err(match stopped {
                    CallError::Trapped(_) if out_of_fuel => CallError::OutOfFuel,
                    other => other,
                })
            }
        }
    }

    /// Stops the plugin for good, for `why`.
    fn stop(&mut self, why: String) -> CallError {
        tracing::warn!(plugin = %self.id, %why, "a plugin was stopped");
        self.stopped = Some(why.clone());
        CallError::Trapped(why)
    }
}

/// The engine's configuration: only what plugins need, with fuel and strict
/// limits on what a module may contain.
fn engine_config(limits: &Limits) -> Config {
    let mut config = Config::default();
    config
        .consume_fuel(true)
        .allow_start_fn(false)
        .wasm_multi_memory(false)
        .enforced_limits(EnforcedLimits::strict())
        .set_max_recursion_depth(limits.max_call_depth);
    config
}

/// Checks every import of `module` against the table of host functions and the
/// grant, and returns the names to link.
fn imports_to_link<'a>(
    module: &'a Module,
    granted: &Granted,
) -> Result<BTreeSet<&'a str>, LoadError> {
    let mut names = BTreeSet::new();
    for import in module.imports() {
        let (module_name, name) = (import.module(), import.name());
        let unknown = || LoadError::UnknownImport {
            module: module_name.to_owned(),
            name: name.to_owned(),
        };
        if module_name != MODULE {
            return Err(unknown());
        }
        let function = abi::find(name).ok_or_else(unknown)?;
        if !matches!(import.ty(), ExternType::Func(_)) {
            return Err(LoadError::ImportNotAFunction {
                module: module_name.to_owned(),
                name: name.to_owned(),
            });
        }
        if let Some(permission) = function.permission
            && !granted.has(permission)
        {
            return Err(LoadError::NotGranted {
                function: name.to_owned(),
                permission,
            });
        }
        names.insert(name);
    }
    Ok(names)
}

/// A plugin that has a handler must be able to be given text.
fn check_exports(module: &Module) -> Result<(), LoadError> {
    let has = |name: &str| module.get_export(name).is_some();
    for handler in [export::ON_MESSAGE, export::ON_ACTION] {
        if !has(handler) {
            continue;
        }
        for missing in [export::ALLOC, export::MEMORY] {
            if !has(missing) {
                return Err(LoadError::MissingExport { handler, missing });
            }
        }
    }
    Ok(())
}

fn memory_of(instance: Instance, store: &Store<State>) -> Option<Memory> {
    match instance.get_export(store, export::MEMORY)? {
        Extern::Memory(memory) => Some(memory),
        _ => None,
    }
}

/// The function exported as `name` with the type `(P) -> R`: `None` if there
/// is none, an error if there is something else.
fn typed<P, R>(
    instance: Instance,
    store: &Store<State>,
    name: &'static str,
) -> Result<Option<TypedFunc<P, R>>, LoadError>
where
    P: wasmi::WasmParams,
    R: wasmi::WasmResults,
{
    match instance.get_export(store, name) {
        None => Ok(None),
        Some(Extern::Func(_)) => instance
            .get_typed_func::<P, R>(store, name)
            .map(Some)
            .map_err(|_| LoadError::WrongExport(name)),
        Some(_) => Err(LoadError::WrongExport(name)),
    }
}

/// `text`, cut to at most `most` bytes at a character boundary.
fn cut(text: &str, most: usize) -> &str {
    if text.len() <= most {
        return text;
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_at_a_character_boundary() {
        assert_eq!(cut("hello", 10), "hello");
        assert_eq!(cut("hello", 3), "hel");
        // `é` is two bytes: cutting in the middle of it drops all of it.
        assert_eq!(cut("aé", 2), "a");
        assert_eq!(cut("aé", 3), "aé");
        assert_eq!(cut("日本語", 4), "日");
        assert_eq!(cut("anything", 0), "");
    }
}
