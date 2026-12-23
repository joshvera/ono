//! The machine's clocks and boot ID.
use crate::delivery::Clock;
use std::{io, time::SystemTime};

/// `awake_ms` stands still while the machine sleeps.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

fn read(clock: libc::clockid_t) -> u64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is writable, and the callers name clocks that their system has.
    unsafe { libc::clock_gettime(clock, &mut now) };
    now.tv_sec.unsigned_abs() * 1000 + now.tv_nsec.unsigned_abs() / 1_000_000
}

impl SystemClock {
    /// The time since the machine started, asleep or not.
    pub fn since_boot_ms(&self) -> u64 {
        #[cfg(target_vendor = "apple")]
        const ALWAYS: libc::clockid_t = libc::CLOCK_MONOTONIC_RAW;
        #[cfg(not(target_vendor = "apple"))]
        const ALWAYS: libc::clockid_t = libc::CLOCK_BOOTTIME;
        read(ALWAYS)
    }
}

impl Clock for SystemClock {
    fn awake_ms(&self) -> u64 {
        #[cfg(target_vendor = "apple")]
        const AWAKE: libc::clockid_t = libc::CLOCK_UPTIME_RAW;
        #[cfg(not(target_vendor = "apple"))]
        const AWAKE: libc::clockid_t = libc::CLOCK_MONOTONIC;
        read(AWAKE)
    }
    fn unix_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()
            .and_then(|since| since.as_millis().try_into().ok())
            .unwrap_or_default()
    }
}

#[cfg(target_vendor = "apple")]
pub fn boot_id() -> io::Result<String> {
    let mut id = [0_u8; 64];
    let mut length = id.len();
    // SAFETY: the name ends in NUL and `id` is writable for `length`.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            id.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    let id = id.split(|byte| *byte == 0).next().unwrap_or_default();
    String::from_utf8(id.to_vec()).map_err(io::Error::other)
}

#[cfg(not(target_vendor = "apple"))]
pub fn boot_id() -> io::Result<String> {
    Ok(std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?
        .trim()
        .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boot_id_is_stable_and_the_awake_clock_moves() {
        assert_eq!(boot_id().unwrap(), boot_id().unwrap());
        assert!(!boot_id().unwrap().is_empty());
        let before = SystemClock.awake_ms();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(SystemClock.awake_ms() >= before + 15);
        // It has slept since it started, or not.
        assert!(SystemClock.since_boot_ms() + 1 >= SystemClock.awake_ms());
    }
}
