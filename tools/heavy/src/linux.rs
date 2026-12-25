//! Linux. What runs is read from /proc. The front adopts what has lost its parent, so all of a job stays below the front.

use crate::system::{Identity, MARK, Mark, Process};
use std::ffi::c_int;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::{fs, io, ptr};

#[derive(Debug, Default)]
pub struct Own;

impl Own {
    pub fn listen(&mut self) -> io::Result<()> {
        Ok(())
    }

    pub fn news(&mut self) -> Vec<Process> {
        Vec::new()
    }

    pub fn follow(&mut self, _process: Identity) {}
}

/// The time of its start, in ticks since the machine started, and its ID, which has at most 22 bits.
fn unique(pid: i32, started: u64) -> u64 {
    (started << 22) | u64::from(pid.cast_unsigned())
}

pub fn process(pid: i32) -> Option<Process> {
    let about = processes::about(pid)?;
    let parent = processes::about(about.parent);
    Some(Process {
        id: Identity {
            pid,
            unique: unique(pid, about.started),
        },
        parent: parent.map_or(0, |parent| unique(about.parent, parent.started)),
        version: 0,
        started_by: None,
    })
}

pub fn processes() -> io::Result<Vec<Process>> {
    Ok(processes::all()?.into_iter().filter_map(process).collect())
}

pub fn signal(to: Identity, signal: c_int) -> io::Result<bool> {
    // SAFETY: it takes numbers only.
    let handle = unsafe { libc::syscall(libc::SYS_pidfd_open, to.pid, 0) };
    let Some(handle) = c_int::try_from(handle).ok().filter(|handle| *handle >= 0) else {
        return ended(io::Error::last_os_error());
    };
    // SAFETY: it was just opened, and nothing else has it.
    let handle = unsafe { OwnedFd::from_raw_fd(handle) };
    // The handle stays with its process, so this one is asked after it was taken.
    if process(to.pid).is_none_or(|found| found.id != to) {
        return Ok(false);
    }
    let nothing = ptr::null::<libc::siginfo_t>();
    // SAFETY: the handle is open, and no information is a value that the call knows.
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            handle.as_raw_fd(),
            signal,
            nothing,
            0,
        )
    };
    if result == 0 {
        Ok(true)
    } else {
        ended(io::Error::last_os_error())
    }
}

fn ended(error: io::Error) -> io::Result<bool> {
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(false)
    } else {
        Err(error)
    }
}

pub fn shows(pid: i32, mark: &Mark) -> bool {
    let line = format!("{MARK}={}", mark.word);
    fs::read(format!("/proc/{pid}/environ")).is_ok_and(|all| {
        all.split(|byte| *byte == 0)
            .any(|found| found == line.as_bytes())
    })
}

pub fn boot() -> io::Result<String> {
    Ok(fs::read_to_string("/proc/sys/kernel/random/boot_id")?
        .trim()
        .to_owned())
}

pub fn check() -> io::Result<()> {
    let own = i32::try_from(std::process::id()).ok().and_then(process);
    let own = own.ok_or_else(|| io::Error::other("/proc says nothing about this process"))?;
    if signal(own.id, 0)? {
        Ok(())
    } else {
        Err(io::Error::other(
            "this process cannot be reached by its handle",
        ))
    }
}
