//! Signals that the front passes on to the command.

use std::ffi::{c_int, c_void};
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;
use std::{io, mem, ptr};

const PASSED_ON: [c_int; 6] = [
    libc::SIGINT,
    libc::SIGTERM,
    libc::SIGHUP,
    libc::SIGQUIT,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

/// What the handler writes: the signal, and the process ID of its sender.
const LENGTH: usize = 5;

/// A signal handler is given nothing else, so this has to be known everywhere.
static WRITE_TO: AtomicI32 = AtomicI32::new(-1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Arrived {
    pub signal: c_int,
    /// The terminal sends it to the command too.
    pub from_terminal: bool,
}

#[derive(Debug)]
pub struct Signals {
    read: OwnedFd,
    _write: OwnedFd,
}

extern "C" fn arrived(signal: c_int, info: *mut libc::siginfo_t, _context: *mut c_void) {
    // SAFETY: the system hands a valid one over.
    let sender = unsafe { (*info).si_pid() };
    let code = u8::try_from(signal).unwrap_or(0);
    let [a, b, c, d] = sender.to_ne_bytes();
    let bytes = [code, a, b, c, d];
    let to = WRITE_TO.load(Ordering::Relaxed);
    let saved = io::Error::last_os_error().raw_os_error();
    // SAFETY: write may be called here, and the bytes are there. A full pipe loses the signal.
    unsafe { libc::write(to, bytes.as_ptr().cast(), bytes.len()) };
    if let Some(saved) = saved {
        // SAFETY: it is this thread's own.
        unsafe { *errno() = saved };
    }
}

#[cfg(target_os = "macos")]
unsafe fn errno() -> *mut c_int {
    // SAFETY: it takes nothing.
    unsafe { libc::__error() }
}

#[cfg(not(target_os = "macos"))]
unsafe fn errno() -> *mut c_int {
    // SAFETY: it takes nothing.
    unsafe { libc::__errno_location() }
}

impl Signals {
    /// Those that the caller wants to be ignored stay so, for the command as well.
    pub fn catch() -> io::Result<Signals> {
        let mut ends = [0; 2];
        // SAFETY: there is room for two.
        if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: they were just opened, and nothing else has them.
        let (read, write) =
            unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
        for end in ends {
            // SAFETY: both are open.
            unsafe {
                libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(end, libc::F_SETFL, libc::O_NONBLOCK);
            }
        }
        WRITE_TO.store(write.as_raw_fd(), Ordering::Relaxed);
        // A child that ends only has to wake the front.
        for signal in PASSED_ON.into_iter().chain([libc::SIGCHLD]) {
            // SAFETY: all zeros is a value of it, and the handler only does what is allowed there.
            unsafe {
                let mut before: libc::sigaction = mem::zeroed();
                libc::sigaction(signal, ptr::null(), &mut before);
                if before.sa_sigaction == libc::SIG_IGN && signal != libc::SIGCHLD {
                    continue;
                }
                let mut action: libc::sigaction = mem::zeroed();
                let handler: extern "C" fn(c_int, *mut libc::siginfo_t, *mut c_void) = arrived;
                action.sa_sigaction = handler as libc::sighandler_t;
                action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
                libc::sigemptyset(&mut action.sa_mask);
                if libc::sigaction(signal, &action, ptr::null_mut()) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        Ok(Signals {
            read,
            _write: write,
        })
    }

    /// Those that arrived, at the latest after this time.
    pub fn wait(&self, time: Duration) -> Vec<Arrived> {
        let mut poll = libc::pollfd {
            fd: self.read.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let time = c_int::try_from(time.as_millis()).unwrap_or(c_int::MAX);
        let mut bytes = [0_u8; 20 * LENGTH];
        // SAFETY: there is one to poll, and room for so many bytes.
        let count = unsafe {
            libc::poll(&mut poll, 1, time);
            libc::read(
                self.read.as_raw_fd(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
            )
        };
        let count = usize::try_from(count).unwrap_or(0);
        let arrived = bytes.as_chunks::<LENGTH>().0.iter().take(count / LENGTH);
        arrived
            .map(|[signal, sender @ ..]| (c_int::from(*signal), i32::from_ne_bytes(*sender)))
            .filter(|(signal, _)| *signal != libc::SIGCHLD)
            .map(|(signal, sender)| Arrived {
                signal,
                from_terminal: is_from_terminal(signal, sender),
            })
            .collect()
    }
}

/// Linux names no sender then. macOS names the program that shows the terminal. That one lives on, in another session.
fn is_from_terminal(signal: c_int, sender: i32) -> bool {
    if sender == 0 {
        return true;
    }
    let is_a_key = matches!(signal, libc::SIGINT | libc::SIGQUIT);
    if !cfg!(target_os = "macos") || !is_a_key {
        return false;
    }
    let Ok(terminal) = File::open("/dev/tty") else {
        return false;
    };
    // SAFETY: they only take numbers.
    unsafe {
        let session = libc::getsid(sender);
        libc::tcgetpgrp(terminal.as_raw_fd()) == libc::getpgrp()
            && session > 0
            && session != libc::getsid(0)
    }
}

/// For a new process that is not the command yet, but is to end by a signal as the command would.
#[cfg(not(target_os = "macos"))]
pub fn stop_catching() {
    for signal in PASSED_ON {
        // SAFETY: all zeros is a value of it, and all of this may be called after a fork.
        unsafe {
            let mut now: libc::sigaction = mem::zeroed();
            libc::sigaction(signal, ptr::null(), &mut now);
            if now.sa_sigaction != libc::SIG_IGN {
                libc::signal(signal, libc::SIG_DFL);
            }
        }
    }
}

/// Ends this process as the command was ended. Signals that write a crash report are only told by the exit code.
pub fn end_by(signal: c_int) -> i32 {
    const REPORTED: [c_int; 8] = [
        libc::SIGQUIT,
        libc::SIGILL,
        libc::SIGTRAP,
        libc::SIGABRT,
        libc::SIGFPE,
        libc::SIGBUS,
        libc::SIGSEGV,
        libc::SIGSYS,
    ];
    if !REPORTED.contains(&signal) {
        // SAFETY: both only take numbers.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    }
    128 + signal
}
