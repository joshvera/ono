//! What the system says about the programs that run, and about its memory. For programs that watch a machine. It starts no
//! program and needs no rights. Each system is one module.

use std::io;

#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod system;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("only macOS and Linux are read");

/// What the system says about one program.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct About {
    /// Whatever the program or its author chose. It can be empty or odd.
    pub name: Vec<u8>,
    pub parent: i32,
    /// The user it runs as.
    pub user: u32,
    /// Grows with each start. Its unit is that of the system.
    pub started: u64,
    /// By SIGSTOP, or by a terminal.
    pub is_halted: bool,
}

/// How short the memory of the machine is.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Pressure {
    Normal,
    Warning,
    Critical,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Memory {
    pub pressure: Pressure,
    /// In percent of all.
    pub available: u32,
}

/// The process IDs of all programs. One that starts or ends meanwhile may be in it or not.
pub fn all() -> io::Result<Vec<i32>> {
    system::all()
}

/// Nothing for one that has ended, also while nobody has asked for its exit code.
pub fn about(pid: i32) -> Option<About> {
    system::about(pid)
}

/// The memory that would be free without this program, with what is compressed or swapped out at its full size. Nothing for
/// one that may not be read.
pub fn footprint(pid: i32) -> Option<u64> {
    system::footprint(pid)
}

pub fn memory() -> io::Result<Memory> {
    system::memory()
}

pub fn total_memory() -> io::Result<u64> {
    system::total_memory()
}

/// So that it need not be read back from swap when memory is short. For the stack of the thread that calls it.
pub fn keep_stack_in_ram() -> io::Result<()> {
    system::keep_stack_in_ram()
}

fn checked(result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
