//! A process by its pid and start time, so that a pid the system has since given
//! to another program is never mistaken for the one that had it.
use std::path::PathBuf;

/// A process, as of when it started.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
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

    /// The file of the program this process runs. None for another user's process.
    pub fn program(self) -> Option<PathBuf> {
        let path = program_path(self.pid)?;
        self.is_running().then_some(path)
    }

    /// Whether it has a controlling terminal. None if it is gone.
    pub fn has_terminal(self) -> Option<bool> {
        let info = bsd_info(self.pid).filter(|info| info.started == self.started)?;
        Some(info.has_terminal)
    }

    /// Whether this exact process is still running.
    pub fn is_running(self) -> bool {
        bsd_info(self.pid).is_some_and(|info| info.started == self.started)
    }
}

#[cfg(target_vendor = "apple")]
fn program_path(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `path` is writable for the length given.
    let length = unsafe {
        libc::proc_pidpath(
            libc::c_int::try_from(pid).ok()?,
            path.as_mut_ptr().cast(),
            u32::try_from(path.len()).ok()?,
        )
    };
    path.truncate(usize::try_from(length).ok()?);
    (!path.is_empty()).then(|| std::ffi::OsString::from_vec(path).into())
}

#[cfg(target_os = "linux")]
fn program_path(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
fn program_path(_pid: u32) -> Option<PathBuf> {
    None
}

/// What the kernel says of a running process: when it started, in microseconds since the
/// epoch, its parent's pid, and whether it has a controlling terminal.
struct BsdInfo {
    started: u64,
    parent: u32,
    has_terminal: bool,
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
        has_terminal: info.e_tdev != apple::NO_TERMINAL,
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
    const TERMINAL: usize = 572;
    /// `NODEV`
    pub(super) const NO_TERMINAL: u32 = u32::MAX;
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
            has_terminal: int(&info, TERMINAL)? != NO_TERMINAL,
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
            assert_eq!(one.has_terminal, other.has_terminal);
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
        let (parent, terminal, started) = fields(&stat)?;
        // SAFETY: sysconf takes no pointers; non-positive results are rejected.
        let ticks = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
        let started = boot
            .checked_mul(1_000_000)?
            .checked_add(started.checked_mul(1_000_000)?.checked_div(ticks)?)?;
        Some(BsdInfo {
            started,
            parent,
            has_terminal: terminal != 0,
        })
    }

    /// The parent's pid (field 4), the controlling terminal (field 7) and the start time in
    /// clock ticks (field 22).
    fn fields(stat: &str) -> Option<(u32, i32, u64)> {
        // comm (field 2) may contain spaces and parentheses: fields count from after it.
        let after = stat.rsplit_once(") ")?.1;
        let mut fields = after.split_whitespace();
        let parent = fields.nth(1)?.parse().ok()?;
        let terminal = fields.nth(2)?.parse().ok()?;
        let started = fields.nth(14)?.parse().ok()?;
        Some((parent, terminal, started))
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn command_names_cannot_shift_the_parent_or_start_time_fields() {
            let mut fields = vec!["S", "7", "0", "0", "34817"];
            fields.extend(std::iter::repeat_n("0", 14));
            fields.push("1234");
            let stat = format!("42 (name with ) parentheses) {}", fields.join(" "));
            assert_eq!(super::fields(&stat), Some((7, 34817, 1234)));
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
    use std::process::Command;

    #[test]
    fn a_process_is_its_pid_and_start_and_knows_its_parent_and_program() {
        let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let identity = ProcessIdentity::of(child.id()).unwrap();
        let someone_else = ProcessIdentity {
            started: identity.started + 1,
            ..identity
        };
        assert!(identity.is_running() && !someone_else.is_running());
        assert_eq!(identity.parent(), ProcessIdentity::of(std::process::id()));
        assert_eq!(someone_else.parent(), None);
        // Linux may resolve /bin/sleep to a multi-call binary.
        #[cfg(target_vendor = "apple")]
        assert_eq!(identity.program(), Some("/bin/sleep".into()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!identity.is_running());
        assert_eq!(identity.parent(), None);
        assert_eq!(identity.program(), None);
    }
}
