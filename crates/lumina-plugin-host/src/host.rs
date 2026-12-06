//! The host functions, and the state they share with the plugin being run.
//!
//! Every function does the same things in the same order: count the call, read
//! what the plugin gave (and refuse what is outside its memory, not UTF-8 or too
//! long, with a code and not a trap), check the rules that are not about
//! permissions (the user's action, the rate), and only then ask
//! [`Services`](crate::Services). A function is linked only if its permission
//! was granted, so this module never checks one.

use std::collections::{BTreeSet, VecDeque};

use wasmi::{Caller, Extern, Linker, StoreLimits};

use crate::abi::{MODULE, code, export};
use crate::limits::{Limits, rate, text};
use crate::services::{LogLevel, ServiceError, Services};

/// A window in which a few of something are allowed.
#[derive(Default)]
struct Window {
    at: VecDeque<u64>,
}

impl Window {
    /// Whether one more is allowed at `now_ms`, counting it if so.
    fn allow(&mut self, now_ms: u64, most: usize) -> bool {
        while self
            .at
            .front()
            .is_some_and(|then| now_ms.saturating_sub(*then) >= rate::WINDOW_MS)
        {
            self.at.pop_front();
        }
        if self.at.len() >= most {
            return false;
        }
        self.at.push_back(now_ms);
        true
    }
}

/// What the user just did that the plugin is handling.
#[derive(Default)]
pub(crate) struct Gesture {
    sent: u32,
}

/// Everything a host function can see besides the plugin's memory.
pub(crate) struct State {
    pub(crate) services: Box<dyn Services>,
    pub(crate) store_limits: StoreLimits,
    limits: Limits,
    now_ms: u64,
    calls: u32,
    gesture: Option<Gesture>,
    sends: Window,
    notifications: Window,
}

impl State {
    pub(crate) fn new(
        services: Box<dyn Services>,
        limits: &Limits,
        store_limits: StoreLimits,
    ) -> Self {
        Self {
            services,
            store_limits,
            limits: limits.clone(),
            now_ms: 0,
            calls: 0,
            gesture: None,
            sends: Window::default(),
            notifications: Window::default(),
        }
    }

    /// A new call into the plugin begins.
    pub(crate) fn begin(&mut self, now_ms: u64, gesture: bool) {
        self.now_ms = now_ms;
        self.calls = 0;
        self.gesture = gesture.then(Gesture::default);
    }

    /// The call into the plugin is over.
    pub(crate) fn end(&mut self) {
        self.gesture = None;
    }

    /// Counts a host call; false if the call is over its share.
    fn charge(&mut self) -> bool {
        if self.calls >= self.limits.max_host_calls_per_call {
            return false;
        }
        self.calls += 1;
        true
    }

    /// Whether a message may be sent now, counting it if so: only while the
    /// plugin handles an action of the user, once per action and a few per
    /// window.
    fn take_send(&mut self) -> bool {
        let Some(gesture) = self.gesture.as_mut() else {
            return false;
        };
        if gesture.sent >= rate::SENDS_PER_ACTION {
            return false;
        }
        if !self.sends.allow(self.now_ms, rate::SENDS_PER_WINDOW) {
            return false;
        }
        gesture.sent += 1;
        true
    }

    fn take_notification(&mut self) -> bool {
        self.notifications
            .allow(self.now_ms, rate::NOTIFICATIONS_PER_WINDOW)
    }
}

/// The part of the plugin's memory `(ptr, len)` stands for, if it is a sane
/// request of at most `most` bytes.
fn span(ptr: i32, len: i32, most: usize) -> Option<(usize, usize)> {
    let offset = usize::try_from(ptr).ok()?;
    let len = usize::try_from(len).ok()?;
    (len <= most).then_some((offset, len))
}

fn memory_of(caller: &Caller<'_, State>) -> Option<wasmi::Memory> {
    match caller.get_export(export::MEMORY)? {
        Extern::Memory(memory) => Some(memory),
        _ => None,
    }
}

fn read_bytes(caller: &Caller<'_, State>, ptr: i32, len: i32, most: usize) -> Option<Vec<u8>> {
    let (offset, len) = span(ptr, len, most)?;
    let memory = memory_of(caller)?;
    let mut bytes = vec![0; len];
    memory.read(caller, offset, &mut bytes).ok()?;
    Some(bytes)
}

fn read_text(caller: &Caller<'_, State>, ptr: i32, len: i32, most: usize) -> Option<String> {
    String::from_utf8(read_bytes(caller, ptr, len, most)?).ok()
}

/// Writes `bytes` where the plugin said, if they fit; the number written, or a
/// code.
fn write_answer(caller: &mut Caller<'_, State>, ptr: i32, cap: i32, bytes: &[u8]) -> i32 {
    let (Ok(offset), Ok(cap)) = (usize::try_from(ptr), usize::try_from(cap)) else {
        return code::BAD_ARGUMENT;
    };
    if bytes.len() > cap {
        return code::TOO_SMALL;
    }
    let Some(memory) = memory_of(caller) else {
        return code::BAD_ARGUMENT;
    };
    if memory.write(&mut *caller, offset, bytes).is_err() {
        return code::BAD_ARGUMENT;
    }
    i32::try_from(bytes.len()).unwrap_or(code::FAILED)
}

/// What a plugin is told about how a service call went.
fn outcome(result: Result<(), ServiceError>) -> i32 {
    match result {
        Ok(()) => code::OK,
        Err(error) => {
            tracing::debug!(%error, "a plugin's request was not carried out");
            code::FAILED
        }
    }
}

/// A host function that takes one text.
fn with_text(
    caller: &mut Caller<'_, State>,
    ptr: i32,
    len: i32,
    most: usize,
    act: impl FnOnce(&mut State, &str) -> i32,
) -> i32 {
    if !caller.data_mut().charge() {
        return code::NOT_NOW;
    }
    let Some(text) = read_text(caller, ptr, len, most) else {
        return code::BAD_ARGUMENT;
    };
    act(caller.data_mut(), &text)
}

type Linked = Result<(), wasmi::errors::LinkerError>;

/// Links the host function `name` into `linker`. False if there is none of
/// that name (which cannot be reached through [`abi::find`](crate::abi::find)).
pub(crate) fn define(
    linker: &mut Linker<State>,
    name: &str,
) -> Result<bool, wasmi::errors::LinkerError> {
    match name {
        "log" => log(linker)?,
        "send_message" => send_message(linker)?,
        "storage_get" => storage_get(linker)?,
        "storage_set" => storage_set(linker)?,
        "panel_set" => panel_set(linker)?,
        "style_accent" => style_accent(linker)?,
        "notify" => notify(linker)?,
        "http_get" => http_get(linker)?,
        _ => return Ok(false),
    }
    Ok(true)
}

fn log(linker: &mut Linker<State>) -> Linked {
    linker.func_wrap(
        MODULE,
        "log",
        |mut caller: Caller<'_, State>, level: i32, ptr: i32, len: i32| -> i32 {
            let Some(level) = LogLevel::from_code(level) else {
                return code::BAD_ARGUMENT;
            };
            if !caller.data_mut().charge() {
                return code::NOT_NOW;
            }
            // A long line is cut, not refused: it is only a log.
            let len = len.min(i32::try_from(text::LOG).unwrap_or(i32::MAX));
            let Some(bytes) = read_bytes(&caller, ptr, len, text::LOG) else {
                return code::BAD_ARGUMENT;
            };
            let line = String::from_utf8_lossy(&bytes);
            caller.data_mut().services.log(level, &line);
            code::OK
        },
    )?;
    Ok(())
}

fn send_message(linker: &mut Linker<State>) -> Linked {
    linker.func_wrap(
        MODULE,
        "send_message",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32| -> i32 {
            with_text(&mut caller, ptr, len, text::MESSAGE, |state, message| {
                if message.trim().is_empty() {
                    return code::BAD_ARGUMENT;
                }
                if !state.take_send() {
                    return code::NOT_NOW;
                }
                outcome(state.services.send_message(message))
            })
        },
    )?;
    Ok(())
}

fn storage_get(linker: &mut Linker<State>) -> Linked {
    linker.func_wrap(
        MODULE,
        "storage_get",
        |mut caller: Caller<'_, State>,
         key_ptr: i32,
         key_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            if !caller.data_mut().charge() {
                return code::NOT_NOW;
            }
            let Some(key) = read_text(&caller, key_ptr, key_len, text::KEY) else {
                return code::BAD_ARGUMENT;
            };
            if key.is_empty() {
                return code::BAD_ARGUMENT;
            }
            match caller.data_mut().services.storage_get(&key) {
                Ok(Some(value)) => write_answer(&mut caller, out_ptr, out_cap, &value),
                Ok(None) => code::NOT_FOUND,
                Err(error) => outcome(Err(error)),
            }
        },
    )?;
    Ok(())
}

fn storage_set(linker: &mut Linker<State>) -> Linked {
    linker.func_wrap(
        MODULE,
        "storage_set",
        |mut caller: Caller<'_, State>,
         key_ptr: i32,
         key_len: i32,
         value_ptr: i32,
         value_len: i32|
         -> i32 {
            if !caller.data_mut().charge() {
                return code::NOT_NOW;
            }
            let most = caller.data().limits.max_storage_value_bytes;
            let Some(key) = read_text(&caller, key_ptr, key_len, text::KEY) else {
                return code::BAD_ARGUMENT;
            };
            let Some(value) = read_bytes(&caller, value_ptr, value_len, most) else {
                return code::BAD_ARGUMENT;
            };
            if key.is_empty() {
                return code::BAD_ARGUMENT;
            }
            outcome(caller.data_mut().services.storage_set(&key, &value))
        },
    )?;
    Ok(())
}

fn panel_set(linker: &mut Linker<State>) -> Linked {
    linker.func_wrap(
        MODULE,
        "panel_set",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32| -> i32 {
            with_text(&mut caller, ptr, len, text::PANEL, |state, panel| {
                outcome(state.services.set_panel(panel))
            })
        },
    )?;
    Ok(())
}

fn style_accent(linker: &mut Linker<State>) -> Linked {
    linker.func_wrap(
        MODULE,
        "style_accent",
        |mut caller: Caller<'_, State>, rgb: i32| -> i32 {
            if !caller.data_mut().charge() {
                return code::NOT_NOW;
            }
            match u32::try_from(rgb) {
                Ok(rgb) if rgb <= 0x00ff_ffff => {
                    outcome(caller.data_mut().services.set_accent(rgb))
                }
                _ => code::BAD_ARGUMENT,
            }
        },
    )?;
    Ok(())
}

fn notify(linker: &mut Linker<State>) -> Linked {
    linker.func_wrap(
        MODULE,
        "notify",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32| -> i32 {
            with_text(&mut caller, ptr, len, text::NOTIFICATION, |state, note| {
                if !state.take_notification() {
                    return code::NOT_NOW;
                }
                outcome(state.services.notify(note))
            })
        },
    )?;
    Ok(())
}

fn http_get(linker: &mut Linker<State>) -> Linked {
    linker.func_wrap(
        MODULE,
        "http_get",
        |mut caller: Caller<'_, State>,
         url_ptr: i32,
         url_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            if !caller.data_mut().charge() {
                return code::NOT_NOW;
            }
            let Some(url) = read_text(&caller, url_ptr, url_len, text::URL) else {
                return code::BAD_ARGUMENT;
            };
            let most = caller.data().limits.max_http_response_bytes;
            match caller.data_mut().services.http_get(&url) {
                Ok(answer) if answer.len() <= most => {
                    write_answer(&mut caller, out_ptr, out_cap, &answer)
                }
                Ok(_) => code::FAILED,
                Err(error) => outcome(Err(error)),
            }
        },
    )?;
    Ok(())
}

/// Links the functions in `names`, each once.
pub(crate) fn link(
    linker: &mut Linker<State>,
    names: &BTreeSet<&str>,
) -> Result<(), wasmi::errors::LinkerError> {
    for name in names {
        define(linker, name)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use wasmi::{Config, Engine};

    use super::*;
    use crate::abi;

    #[test]
    fn every_function_in_the_table_can_be_linked_and_nothing_else_can() {
        let engine = Engine::new(&Config::default());
        let mut linker = <Linker<State>>::new(&engine);
        for function in abi::FUNCTIONS {
            assert!(
                define(&mut linker, function.name).unwrap(),
                "{}",
                function.name
            );
        }
        assert!(!define(&mut linker, "token").unwrap());
        assert!(!define(&mut linker, "").unwrap());
    }

    #[test]
    fn a_window_allows_a_few_and_forgets_them_in_time() {
        let mut window = Window::default();
        assert!(window.allow(0, 2));
        assert!(window.allow(1, 2));
        assert!(!window.allow(2, 2), "a third in the window");
        assert!(
            !window.allow(rate::WINDOW_MS - 1, 2),
            "the first is still counted"
        );
        assert!(
            window.allow(rate::WINDOW_MS, 2),
            "the first has left the window"
        );
        assert!(!window.allow(rate::WINDOW_MS, 2), "the second has not");
        assert!(window.allow(rate::WINDOW_MS + 1, 2), "now it has");
    }

    #[test]
    fn a_window_survives_the_clock_going_backwards() {
        let mut window = Window::default();
        assert!(window.allow(1_000_000, 1));
        assert!(
            !window.allow(0, 1),
            "never more than allowed because of an odd clock"
        );
    }

    #[test]
    fn spans_refuse_what_is_negative_or_too_long() {
        assert_eq!(span(0, 5, 10), Some((0, 5)));
        assert_eq!(span(100, 10, 10), Some((100, 10)));
        assert_eq!(span(-1, 5, 10), None);
        assert_eq!(span(0, -1, 10), None);
        assert_eq!(span(0, 11, 10), None);
    }
}
