//! What `heavy` asks of the system about processes. macOS and Linux are one module each, and tests can make one up.

use serde::{Deserialize, Serialize};
use std::ffi::c_int;
use std::io;

pub use processes::Memory;

#[cfg(target_os = "macos")]
#[path = "forks.rs"]
mod forks;
#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod own;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod own;

/// One process, for good. A process ID alone is given to another one later.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct Identity {
    pub pid: i32,
    /// Stays the same through `exec`, and no two processes have the same before the machine starts again.
    pub unique: u64,
}

/// One process, as the kernel describes it now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Process {
    pub id: Identity,
    /// The unique ID of its parent. Says nothing once the parent has ended.
    pub parent: u64,
    /// Changes with each `exec`.
    pub version: i32,
    /// The version that its first parent had when it started this one. Linux does not keep it.
    pub started_by: Option<i32>,
}

/// What a job hands down to all that it starts, unless they drop it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Mark {
    /// The value of `HEAVY_JOB`.
    pub word: String,
    /// The device and number of a file that was deleted once it was open. Only on macOS: elsewhere, a file system may give the
    /// number to another file.
    pub file: Option<(u64, u64)>,
}

pub const MARK: &str = "HEAVY_JOB";

pub trait System {
    /// All processes that may be asked about.
    fn processes(&mut self) -> io::Result<Vec<Process>>;
    /// Those that the kernel told of since the last call, as they were then. In any order: a child can come before its parent.
    fn news(&mut self) -> Vec<Process>;
    /// Asks the kernel to tell of what this one starts.
    fn follow(&mut self, process: Identity);
    fn shows(&mut self, process: &Process, mark: &Mark) -> bool;
    /// False for one that has ended, also while nobody has asked for its exit code.
    fn is_there(&mut self, process: Identity) -> bool;
    /// Never reaches another process than this one. False if it has ended.
    fn signal(&mut self, process: Identity, signal: c_int) -> io::Result<bool>;
    fn footprint(&mut self, process: Identity) -> u64;
    fn name(&mut self, process: Identity) -> String;
    fn memory(&mut self) -> io::Result<Memory>;
}

/// The one that this program runs on.
#[derive(Debug, Default)]
pub struct Real {
    own: own::Own,
}

impl Real {
    pub fn new() -> Real {
        Real::default()
    }

    /// Lets the kernel tell of forks from now on, where it can.
    pub fn listen(&mut self) -> io::Result<()> {
        self.own.listen()
    }

    pub fn process(&self, pid: i32) -> Option<Process> {
        own::process(pid)
    }

    pub fn own(&self) -> io::Result<Process> {
        i32::try_from(std::process::id())
            .ok()
            .and_then(own::process)
            .ok_or_else(|| io::Error::other("the kernel says nothing about this process"))
    }

    /// Whether the kernel answers as this program expects. One of these calls is not documented.
    pub fn check(&mut self) -> io::Result<()> {
        own::check()
    }
}

/// Differs after each start of the machine.
pub fn boot() -> io::Result<String> {
    own::boot()
}

impl System for Real {
    fn processes(&mut self) -> io::Result<Vec<Process>> {
        own::processes()
    }

    fn news(&mut self) -> Vec<Process> {
        self.own.news()
    }

    fn follow(&mut self, process: Identity) {
        self.own.follow(process);
    }

    fn shows(&mut self, process: &Process, mark: &Mark) -> bool {
        own::shows(process.id.pid, mark)
    }

    fn is_there(&mut self, process: Identity) -> bool {
        own::process(process.pid).is_some_and(|found| found.id == process)
    }

    fn signal(&mut self, process: Identity, signal: c_int) -> io::Result<bool> {
        own::signal(process, signal)
    }

    fn footprint(&mut self, process: Identity) -> u64 {
        processes::footprint(process.pid).unwrap_or(0)
    }

    fn name(&mut self, process: Identity) -> String {
        let name = processes::about(process.pid).map(|about| about.name);
        String::from_utf8_lossy(&name.unwrap_or_default())
            .chars()
            .filter(|letter| !letter.is_control())
            .collect()
    }

    fn memory(&mut self) -> io::Result<Memory> {
        processes::memory()
    }
}
