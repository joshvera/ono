//! The host daemon. `log` and `delivery` decide and remember, one session at a
//! time. `engine` connects them to Rex, the harnesses and the worker's commands,
//! and `daemon` runs it.
mod caller;
mod clock;
pub mod daemon;
pub mod delivery;
pub mod engine;
pub mod ipc;
mod link;
pub mod log;
pub mod opens;
pub mod placeholder;
pub mod process;
pub mod requests;
