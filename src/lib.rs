//! Runs one Match Engine for programs that connect over TCP.
//!
//! The program is `match-engine-server`; this library is its inside, split so
//! that it can be tested. It is not meant as an interface for other programs
//! and may change at any time. Use the connection instead: `docs/protocol.md`
//! describes it, and `docs/design.md` explains how the parts fit together.
#![forbid(unsafe_code)]

pub mod conn;
pub mod core;
pub mod disk;
pub mod fields;
pub mod inbox;
pub mod protocol;
pub mod server;
pub mod settings;
pub mod store;
pub mod token;
pub mod view;

/// The version of this program.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Write one line to the error output. Unlike `eprintln!`, it cannot panic when
/// nobody reads the output any more.
pub fn log(line: &str) {
    use std::io::Write;
    // Tests of the parts make thousands of failures and need no lines for them.
    if !cfg!(test) {
        let _ = writeln!(std::io::stderr(), "match-engine-server: {line}");
    }
}

/// Take a lock, also after another thread panicked while holding it. No lock
/// here protects a change that could be left half done.
pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
