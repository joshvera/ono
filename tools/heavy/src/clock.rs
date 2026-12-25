//! The clock of one reader. Its times are never written down or compared with those of another program.

use std::time::Duration;

/// Also runs while the machine sleeps, so that a reader notices that it was away.
#[cfg(target_os = "macos")]
const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;
#[cfg(not(target_os = "macos"))]
const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;

pub fn now() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: it writes one timespec. It cannot fail for a clock that the system has.
    unsafe { libc::clock_gettime(CLOCK, &mut time) };
    let seconds = u64::try_from(time.tv_sec).unwrap_or(0);
    Duration::new(seconds, u32::try_from(time.tv_nsec).unwrap_or(0))
}
