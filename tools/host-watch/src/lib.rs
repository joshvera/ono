//! Watches one Mac's memory and disk, and whether Rex and ono can be used. It prompts one orchestrator when a problem
//! begins, gets worse or ends, and keeps a record of the largest programs. It stops nothing and changes nothing.

pub mod book;
pub mod checks;
pub mod config;
pub mod machine;
pub mod notice;
pub mod ono;
pub mod programs;
pub mod record;
pub mod rule;
pub mod teller;
pub mod watch;

use std::sync::{Mutex, MutexGuard, PoisonError};

pub const GIB: u64 = 1 << 30;

/// A panic ends the whole program, so nobody sees what one of them left half done.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
