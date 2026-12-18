//! Hold back the log records a row's transform emits, so that rows mapped in
//! parallel can replay them in input order.
//!
//! PARITY: upstream maps the rows of a table one after another (`cli.py`
//! `_map_data_streaming`), so the warnings each row's expressions log reach
//! stderr in input order. A worker runs a row inside [`capture`]; the logger
//! hands every record it would print to [`try_capture`] first; the caller
//! replays the row's records with [`CapturedLogs::replay`] when it emits the
//! row. A logger that never calls [`try_capture`] prints as before.
//!
//! Text upstream writes to stderr outside `logging` (the `warnings` module's
//! `SyntaxWarning`s, see [`crate::expr::pywarn`]) goes through [`stderr`] and
//! [`stderr_once`], which are held back and replayed the same way.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// The keys of the warnings already logged once (see [`warn_once`]).
pub type OnceSet = Mutex<HashSet<String>>;

/// One held-back record: its level, target and rendered message, and for a
/// [`warn_once`] record the set and key that decide whether it is logged. A
/// `level` of `None` is text for stderr itself ([`stderr`]).
#[derive(Debug, Clone)]
struct Held {
    level: Option<log::Level>,
    target: String,
    message: String,
    once: Option<(Arc<OnceSet>, String)>,
}

/// The records a [`capture`] scope held back, oldest first.
#[derive(Debug, Default, Clone)]
pub struct CapturedLogs(Vec<Held>);

thread_local! {
    static BUFFER: RefCell<Option<Vec<Held>>> = const { RefCell::new(None) };
}

/// Run `f`, holding back on this thread the records the logger passes to
/// [`try_capture`] meanwhile. Scopes nest: an inner scope's records are its own.
pub fn capture<R>(f: impl FnOnce() -> R) -> (R, CapturedLogs) {
    let outer = BUFFER.with(|b| b.borrow_mut().replace(Vec::new()));
    // Restore the outer scope even if `f` unwinds.
    struct Restore(Option<Option<Vec<Held>>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(outer) = self.0.take() {
                BUFFER.with(|b| *b.borrow_mut() = outer);
            }
        }
    }
    let mut restore = Restore(Some(outer));
    let value = f();
    let held = BUFFER.with(|b| b.borrow_mut().take()).unwrap_or_default();
    if let Some(outer) = restore.0.take() {
        BUFFER.with(|b| *b.borrow_mut() = outer);
    }
    (value, CapturedLogs(held))
}

/// Called by a logger with a record it is about to print: inside a [`capture`]
/// scope the record is held back and this returns `true`; otherwise `false`.
pub fn try_capture(record: &log::Record) -> bool {
    BUFFER.with(|b| match b.borrow_mut().as_mut() {
        Some(held) => {
            held.push(Held {
                level: Some(record.level()),
                target: record.target().to_string(),
                message: record.args().to_string(),
                once: None,
            });
            true
        }
        None => false,
    })
}

/// Log `message` as a warning unless a warning under `key` was already logged
/// with `seen`. Inside a [`capture`] scope the decision waits for the replay, so
/// that the row first in input order, not the first to finish, logs it.
pub fn warn_once(seen: &Arc<OnceSet>, key: &str, message: String) {
    let logged = |key: &str| seen.lock().map(|set| set.contains(key)).unwrap_or(false);
    let held = BUFFER.with(|b| match b.borrow_mut().as_mut() {
        Some(held) => {
            if !logged(key) {
                held.push(Held {
                    level: Some(log::Level::Warn),
                    target: module_path!().to_string(),
                    message: message.clone(),
                    once: Some((Arc::clone(seen), key.to_owned())),
                });
            }
            true
        }
        None => false,
    });
    if !held && first_time(seen, key) {
        log::warn!("{message}");
    }
}

/// Write `text` to stderr as it is, as Python's `warnings` module does (not
/// through the logger, so `-q` does not hide it). Inside a [`capture`] scope it
/// is held back for the replay.
pub fn stderr(text: String) {
    if !hold(None, text.clone()) {
        eprint!("{text}");
    }
}

/// [`stderr`], unless text under `key` was already written with `seen`.
/// Inside a [`capture`] scope the decision waits for the replay, as for
/// [`warn_once`].
pub fn stderr_once(seen: &Arc<OnceSet>, key: &str, text: String) {
    let logged = |key: &str| seen.lock().map(|set| set.contains(key)).unwrap_or(false);
    let held = BUFFER.with(|b| match b.borrow_mut().as_mut() {
        Some(held) => {
            if !logged(key) {
                held.push(Held {
                    level: None,
                    target: String::new(),
                    message: text.clone(),
                    once: Some((Arc::clone(seen), key.to_owned())),
                });
            }
            true
        }
        None => false,
    });
    if !held && first_time(seen, key) {
        eprint!("{text}");
    }
}

/// Hold `message` back when inside a [`capture`] scope; whether it was.
fn hold(level: Option<log::Level>, message: String) -> bool {
    BUFFER.with(|b| match b.borrow_mut().as_mut() {
        Some(held) => {
            held.push(Held {
                level,
                target: String::new(),
                message,
                once: None,
            });
            true
        }
        None => false,
    })
}

/// Record `key` in `seen`; whether it was new (a poisoned set logs again).
fn first_time(seen: &OnceSet, key: &str) -> bool {
    seen.lock()
        .map(|mut set| set.insert(key.to_owned()))
        .unwrap_or(true)
}

impl CapturedLogs {
    /// Log the held-back records again, in the order they were first logged.
    pub fn replay(self) {
        for held in self.0 {
            if let Some((seen, key)) = &held.once
                && !first_time(seen, key)
            {
                continue;
            }
            match held.level {
                Some(level) => log::log!(target: &held.target, level, "{}", held.message),
                None => eprint!("{}", held.message),
            }
        }
    }

    /// Whether nothing was held back.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(message: &str, f: impl FnOnce(&log::Record) -> bool) -> bool {
        f(&log::Record::builder()
            .level(log::Level::Warn)
            .target("t")
            .args(format_args!("{message}"))
            .build())
    }

    #[test]
    fn records_are_held_only_inside_a_scope() {
        assert!(!record("outside", try_capture));
        let (value, logs) = capture(|| {
            assert!(record("first", try_capture));
            let ((), inner) = capture(|| assert!(record("inner", try_capture)));
            assert_eq!(inner.0.len(), 1);
            assert!(record("second", try_capture));
            7
        });
        assert_eq!(value, 7);
        let messages: Vec<_> = logs.0.iter().map(|h| h.message.as_str()).collect();
        assert_eq!(messages, ["first", "second"]);
        assert!(!record("after", try_capture));
    }

    #[test]
    fn a_once_warning_is_decided_at_replay() {
        let seen = Arc::new(OnceSet::default());
        let ((), late) = capture(|| {
            warn_once(&seen, "k", "late".into());
            warn_once(&seen, "k", "late again".into());
        });
        let ((), early) = capture(|| warn_once(&seen, "k", "early".into()));
        assert_eq!(late.0.len(), 2);
        // Replaying the earlier row first claims the key; the later row's records drop.
        early.replay();
        assert!(seen.lock().unwrap().contains("k"));
        late.replay();
        let ((), after) = capture(|| warn_once(&seen, "k", "after".into()));
        assert!(after.is_empty());
    }
}
