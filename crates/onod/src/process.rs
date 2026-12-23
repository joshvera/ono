//! Naming a process across axod's lifetimes (RFD0041): its pid and when it started, so a pid the
//! system has since given to another program is never mistaken for the Pi that had it.

use std::io;

/// A process, as of when it started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// Start time in microseconds since the epoch, as the kernel has it.
    pub started: u64,
}

impl ProcessIdentity {
    /// The running process `pid`, or `None` if there is none.
    pub fn of(pid: u32) -> Option<Self> {
        bsd_info(pid).map(|info| Self {
            pid,
            started: info.started,
        })
    }

    /// This process's parent now, while this is still this process. An orphan's is launchd's.
    pub fn parent(self) -> Option<Self> {
        let info = bsd_info(self.pid).filter(|info| info.started == self.started)?;
        Self::of(info.parent)
    }

    /// The name of the program this process runs, while it is still this process.
    pub fn name(self) -> Option<String> {
        let name = program_name(self.pid)?;
        self.is_running().then_some(name)
    }

    /// Whether this exact process is still running.
    pub fn is_running(self) -> bool {
        bsd_info(self.pid).is_some_and(|info| info.started == self.started)
    }

    /// Kills this process and its process group if it is still this process; `false` when it
    /// had already gone (or its pid is another program's now).
    pub fn kill(self) -> bool {
        if !self.is_running() {
            return false;
        }
        let pid = self.pid as libc::pid_t;
        // SAFETY: signals the verified process first (a leader that has moved groups), then the
        // group it leads, as a PTY session leader does.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
            libc::kill(-pid, libc::SIGKILL);
        }
        true
    }

    /// `pid:started`, as it is stored.
    pub fn to_stored(self) -> String {
        format!("{}:{}", self.pid, self.started)
    }

    pub fn parse(stored: &str) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "stored process is malformed");
        let (pid, started) = stored.split_once(':').ok_or_else(invalid)?;
        Ok(Self {
            pid: pid.parse().map_err(|_| invalid())?,
            started: started.parse().map_err(|_| invalid())?,
        })
    }
}

#[cfg(target_vendor = "apple")]
fn program_name(pid: u32) -> Option<String> {
    let mut name = [0_u8; 256];
    // SAFETY: `name` is writable for the length given.
    let length = unsafe {
        libc::proc_name(
            libc::c_int::try_from(pid).ok()?,
            name.as_mut_ptr().cast(),
            name.len() as u32,
        )
    };
    let name = name.get(..usize::try_from(length).ok()?)?;
    (!name.is_empty()).then(|| String::from_utf8_lossy(name).into_owned())
}

#[cfg(target_os = "linux")]
fn program_name(pid: u32) -> Option<String> {
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(name.trim_end().to_owned())
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
fn program_name(_pid: u32) -> Option<String> {
    None
}

/// What the kernel says of a running process: when it started, in microseconds since the
/// epoch, and its parent's pid.
struct BsdInfo {
    started: u64,
    parent: u32,
}

#[cfg(target_vendor = "apple")]
fn bsd_info(pid: u32) -> Option<BsdInfo> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is writable for `size` bytes.
    let filled = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if filled != size {
        return apple::other_users(pid);
    }
    Some(BsdInfo {
        started: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
        parent: info.pbi_ppid,
    })
}

#[cfg(target_vendor = "apple")]
mod apple {
    use super::BsdInfo;

    /// `struct kinfo_proc` of <sys/sysctl.h>, which libc does not define: its size on 64-bit
    /// systems, and where the members read here are.
    const SIZE: usize = 648;
    const STARTED_SECONDS: usize = 0;
    const STARTED_MICROSECONDS: usize = 8;
    const STATE: usize = 36;
    const PID: usize = 40;
    const PARENT: usize = 560;
    /// `SZOMB`: it has exited, and its parent has yet to notice.
    const EXITED: u8 = 5;

    /// `proc_pidinfo` tells only root of another user's process, and `login`, the root process of
    /// a terminal's tab, is root's. `sysctl` tells anyone, as `ps` relies on.
    pub(super) fn other_users(pid: u32) -> Option<BsdInfo> {
        let mut name = [
            libc::CTL_KERN,
            libc::KERN_PROC,
            libc::KERN_PROC_PID,
            libc::c_int::try_from(pid).ok()?,
        ];
        let mut info = [0_u8; SIZE];
        let mut size = SIZE;
        // SAFETY: `name` holds the four integers its length says; `info` is writable for `size`.
        let result = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                name.len() as libc::c_uint,
                info.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        // For a pid no process has, it succeeds and fills nothing.
        let gone = info.get(STATE) == Some(&EXITED);
        if result != 0 || size != SIZE || int(&info, PID)? != pid || gone {
            return None;
        }
        let seconds = info.get(STARTED_SECONDS..STARTED_SECONDS + 8)?;
        let seconds = u64::from_ne_bytes(seconds.try_into().ok()?);
        Some(BsdInfo {
            started: seconds
                .checked_mul(1_000_000)?
                .checked_add(u64::from(int(&info, STARTED_MICROSECONDS)?))?,
            parent: int(&info, PARENT)?,
        })
    }

    fn int(info: &[u8; SIZE], offset: usize) -> Option<u32> {
        let bytes = info.get(offset..offset + 4)?;
        Some(u32::from_ne_bytes(bytes.try_into().ok()?))
    }

    #[cfg(test)]
    mod tests {
        use super::super::{ProcessIdentity, bsd_info};
        use super::other_users;

        #[test]
        fn both_sources_name_a_process_the_same() {
            let own = std::process::id();
            let (one, other) = (bsd_info(own).unwrap(), other_users(own).unwrap());
            assert_eq!((one.started, one.parent), (other.started, other.parent));
            assert!(other_users(u32::MAX >> 1).is_none());
        }

        #[test]
        fn another_users_process_has_an_identity() {
            // launchd is root's, as a tab's `login` is.
            let launchd = ProcessIdentity::of(1).expect("launchd's identity");
            assert!(launchd.started > 0);
            assert!(launchd.is_running());
        }

        #[test]
        fn a_process_that_exited_is_not_running_though_nobody_reaped_it() {
            let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
            let pid = libc::id_t::from(child.id());
            // SAFETY: waits for the child to exit and leaves it to be reaped below.
            let waited = unsafe {
                let mut info = std::mem::zeroed();
                libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOWAIT)
            };
            assert_eq!(waited, 0);
            assert!(ProcessIdentity::of(child.id()).is_none());
            child.wait().unwrap();
        }

        #[test]
        fn a_process_is_named_by_its_program() {
            let mut child = std::process::Command::new("/bin/sleep")
                .arg("30")
                .spawn()
                .unwrap();
            let sleeping = ProcessIdentity::of(child.id()).unwrap();
            let name = sleeping.name();
            child.kill().unwrap();
            child.wait().unwrap();
            assert_eq!(name.as_deref(), Some("sleep"));
        }
    }
}

#[cfg(target_os = "linux")]
fn bsd_info(pid: u32) -> Option<BsdInfo> {
    linux::info(pid)
}

#[cfg(target_os = "linux")]
mod linux {
    use std::sync::OnceLock;

    use super::BsdInfo;

    pub(super) fn info(pid: u32) -> Option<BsdInfo> {
        static BOOT_SECONDS: OnceLock<Option<u64>> = OnceLock::new();
        let boot = (*BOOT_SECONDS.get_or_init(|| {
            std::fs::read_to_string("/proc/stat")
                .ok()?
                .lines()
                .find_map(|line| line.strip_prefix("btime "))?
                .parse::<u64>()
                .ok()
        }))?;
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (parent, started) = fields(&stat)?;
        // SAFETY: sysconf takes no pointers; non-positive results are rejected.
        let ticks = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
        let started = boot
            .checked_mul(1_000_000)?
            .checked_add(started.checked_mul(1_000_000)?.checked_div(ticks)?)?;
        Some(BsdInfo { started, parent })
    }

    /// The parent's pid (field 4) and the start time in clock ticks (field 22).
    fn fields(stat: &str) -> Option<(u32, u64)> {
        // comm (field 2) may contain spaces and parentheses: fields count from after it.
        let after = stat.rsplit_once(") ")?.1;
        let mut fields = after.split_whitespace();
        let parent = fields.nth(1)?.parse().ok()?;
        let started = fields.nth(17)?.parse().ok()?;
        Some((parent, started))
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn command_names_cannot_shift_the_parent_or_start_time_fields() {
            let mut fields = vec!["S", "7"];
            fields.extend(std::iter::repeat_n("0", 17));
            fields.push("1234");
            let stat = format!("42 (name with ) parentheses) {}", fields.join(" "));
            assert_eq!(super::fields(&stat), Some((7, 1234)));
            assert_eq!(super::fields("42 (truncated) S"), None);
            assert_eq!(super::fields("invalid"), None);
        }
    }
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
fn bsd_info(_pid: u32) -> Option<BsdInfo> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_named_by_its_pid_and_start_and_killed_only_while_it_is_that_process() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let identity = ProcessIdentity::of(child.id()).unwrap();
        assert!(identity.is_running());
        assert_eq!(
            ProcessIdentity::parse(&identity.to_stored()).unwrap(),
            identity
        );
        let someone_else = ProcessIdentity {
            started: identity.started + 1,
            ..identity
        };
        assert!(!someone_else.kill(), "another start is another process");
        assert!(identity.kill());
        assert!(!child.wait().unwrap().success());
        assert!(!identity.is_running());
        assert!(ProcessIdentity::parse("nope").is_err());
    }

    #[test]
    fn a_process_knows_its_parent_only_while_it_is_that_process() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let identity = ProcessIdentity::of(child.id()).unwrap();
        assert_eq!(
            identity.parent(),
            ProcessIdentity::of(std::process::id()),
            "the test started it"
        );
        let someone_else = ProcessIdentity {
            started: identity.started + 1,
            ..identity
        };
        assert_eq!(someone_else.parent(), None);
        identity.kill();
        child.wait().unwrap();
        assert_eq!(
            identity.parent(),
            None,
            "a process that has gone has no parent"
        );
    }
}
