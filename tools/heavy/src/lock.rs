//! A lock that ends with its holder. It is not passed on to a program that the holder starts, and the kernel says who holds it.
//!
//! The kernel drops it as soon as this process closes *any* handle of the file. So each file is opened once in a process.

use crate::clock;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;
use std::{io, mem, ptr};

#[derive(Debug)]
pub struct Lock {
    /// Nothing if nobody has ever opened it to take it.
    file: Option<File>,
}

/// Until it is dropped. Ctrl-Z waits for that.
pub struct Held<'a> {
    file: &'a File,
    _stops: HeldBack,
}

/// The mask from before Ctrl-Z was held back.
struct HeldBack(libc::sigset_t);

#[cfg(target_os = "macos")]
const KINDS: [i16; 2] = [libc::F_WRLCK, libc::F_UNLCK];
#[cfg(not(target_os = "macos"))]
const KINDS: [i16; 2] = [libc::F_WRLCK as i16, libc::F_UNLCK as i16];
const EXCLUSIVE: i16 = KINDS[0];
const NONE: i16 = KINDS[1];

fn range(kind: i16) -> libc::flock {
    // SAFETY: all zeros is a value of it, and stands for the whole file.
    let mut range: libc::flock = unsafe { mem::zeroed() };
    range.l_type = kind;
    range
}

fn hold_back_stops() -> HeldBack {
    // SAFETY: both sets are filled in before they are read.
    unsafe {
        let (mut stops, mut before) = (mem::zeroed(), mem::zeroed());
        libc::sigemptyset(&mut stops);
        for signal in [libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU] {
            libc::sigaddset(&mut stops, signal);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &stops, &mut before);
        HeldBack(before)
    }
}

impl Lock {
    pub fn open(path: &Path) -> io::Result<Lock> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let file = options.mode(0o600).open(path)?;
        Ok(Lock { file: Some(file) })
    }

    /// Only to ask who holds it. It is not made if it is not there.
    pub fn open_to_ask(path: &Path) -> io::Result<Lock> {
        match File::open(path) {
            Ok(file) => Ok(Lock { file: Some(file) }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Lock { file: None }),
            Err(error) => Err(error),
        }
    }

    pub fn try_take(&self) -> io::Result<Option<Held<'_>>> {
        let file = self.file.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let stops = hold_back_stops();
        // SAFETY: it reads one range.
        let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &range(EXCLUSIVE)) };
        if result == 0 {
            return Ok(Some(Held {
                file,
                _stops: stops,
            }));
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EAGAIN | libc::EACCES | libc::EINTR) => Ok(None),
            _ => Err(error),
        }
    }

    /// Waits for as long as it takes. Calls `is_slow` with the holder once, after five seconds.
    pub fn take(&self, mut is_slow: impl FnMut(i32)) -> io::Result<Held<'_>> {
        let start = clock::now();
        let mut told = false;
        loop {
            if let Some(held) = self.try_take()? {
                return Ok(held);
            }
            if !told
                && clock::now().saturating_sub(start) >= Duration::from_secs(5)
                && let Some(holder) = self.holder()
            {
                is_slow(holder);
                told = true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Gives up after a moment, for one that has something more important to do.
    pub fn take_soon(&self) -> io::Result<Option<Held<'_>>> {
        for _ in 0..20 {
            if let Some(held) = self.try_take()? {
                return Ok(Some(held));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(None)
    }

    /// The process ID of whoever holds it now. Not of this process.
    pub fn holder(&self) -> Option<i32> {
        let file = self.file.as_ref()?;
        let mut range = range(EXCLUSIVE);
        // SAFETY: it reads and writes one range.
        let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut range) };
        (result == 0 && range.l_type != NONE).then_some(range.l_pid)
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // SAFETY: it reads one range.
        unsafe { libc::fcntl(self.file.as_raw_fd(), libc::F_SETLK, &range(NONE)) };
    }
}

impl Drop for HeldBack {
    fn drop(&mut self) {
        // SAFETY: it reads a mask that the system gave.
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &self.0, ptr::null_mut()) };
    }
}
