//! The host daemon. `log` and `delivery` decide and remember, one session at a
//! time. `engine` connects them to Rex, the harnesses and the worker's commands,
//! and `daemon` runs it. `worker` is the connection to `ono-worker`.
pub mod admin;
pub mod background;
pub mod caller;
mod clock;
pub mod config;
pub mod daemon;
pub mod decision;
pub mod delivery;
pub mod engine;
mod history;
pub mod ipc;
mod link;
pub mod log;
pub mod names;
pub mod opens;
pub mod placeholder;
pub mod process;
pub mod requests;
pub mod restarted;
pub mod worker;
