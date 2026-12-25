//! One queue for the large jobs of a machine. The plan and its reasons are in docs/rfds/RFD0011-heavy.md.

pub mod clock;
pub mod command;
pub mod family;
pub mod files;
pub mod front;
pub mod guard;
pub mod journal;
pub mod keeper;
pub mod lock;
pub mod low;
#[cfg(test)]
mod made_up;
pub mod nested;
pub mod others;
pub mod project;
pub mod queue;
pub mod request;
pub mod run;
pub mod settings;
pub mod signals;
pub mod status;
pub mod system;
pub mod variables;
pub mod waiter;
pub mod watch;

/// The exit codes of `heavy` itself. All others are those of the command.
pub mod exit {
    pub const INTERNAL: i32 = 86;
    pub const REFUSED: i32 = 87;
    pub const OVER_BUDGET: i32 = 88;
    pub const MEMORY_IS_LOW: i32 = 89;
    pub const CANNOT_RUN: i32 = 126;
    pub const NOT_FOUND: i32 = 127;
}
