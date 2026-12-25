//! macOS. The IDs come from `proc_pidinfo` with flavor 17, which Apple does not document, so `check` compares its answers with
//! what is known.

use crate::system::forks::Forks;
use crate::system::{Identity, MARK, Mark, Process};
use std::ffi::{CStr, c_int, c_void};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};
use std::{io, mem, ptr};

const PROC_PIDUNIQIDENTIFIERINFO: c_int = 17;
const PROC_PIDFDVNODEINFO: c_int = 1;

#[repr(C)]
struct UniqueInfo {
    program: [u8; 16],
    unique: u64,
    parent: u64,
    version: i32,
    started_by: i32,
    reserved: [u64; 2],
}

#[repr(C)]
struct FileInfo {
    flags: u32,
    status: u32,
    offset: i64,
    kind: i32,
    guard: u32,
    vnode: libc::vnode_info,
}

/// Process ID and version are in the sixth and the eighth.
#[repr(C)]
struct AuditToken([u32; 8]);

unsafe extern "C" {
    // In the public libproc.h. Returns an error number.
    fn proc_signal_with_audittoken(token: *mut AuditToken, signal: c_int) -> c_int;
}

#[derive(Debug, Default)]
pub struct Own {
    forks: Option<Forks>,
}

impl Own {
    pub fn listen(&mut self) -> io::Result<()> {
        self.forks = Some(Forks::start()?);
        Ok(())
    }

    pub fn news(&mut self) -> Vec<Process> {
        self.forks.as_ref().map(Forks::news).unwrap_or_default()
    }

    pub fn follow(&mut self, process: Identity) {
        if let Some(forks) = &self.forks {
            forks.follow(process.pid);
        }
    }
}

pub fn process(pid: i32) -> Option<Process> {
    let mut found = mem::MaybeUninit::<UniqueInfo>::zeroed();
    let size = c_int::try_from(size_of::<UniqueInfo>()).ok()?;
    // SAFETY: the kernel writes at most `size` bytes, and all zeros is a value of the struct.
    let found = unsafe {
        let written = libc::proc_pidinfo(
            pid,
            PROC_PIDUNIQIDENTIFIERINFO,
            0,
            found.as_mut_ptr().cast(),
            size,
        );
        (written == size).then(|| found.assume_init())
    }?;
    Some(Process {
        id: Identity {
            pid,
            unique: found.unique,
        },
        parent: found.parent,
        version: found.version,
        started_by: Some(found.started_by),
    })
}

pub fn processes() -> io::Result<Vec<Process>> {
    Ok(processes::all()?.into_iter().filter_map(process).collect())
}

/// Those that have ended are not in it.
pub fn children(pid: i32) -> Vec<Process> {
    let mut pids = vec![0_i32; 256];
    loop {
        let size = c_int::try_from(size_of_val(&pids[..])).unwrap_or(0);
        // SAFETY: the buffer has `size` bytes.
        let count = unsafe { libc::proc_listchildpids(pid, pids.as_mut_ptr().cast(), size) };
        let count = usize::try_from(count).unwrap_or(0);
        if count < pids.len() {
            pids.truncate(count);
            return pids.into_iter().filter_map(process).collect();
        }
        pids = vec![0; pids.len() * 4];
    }
}

pub fn signal(to: Identity, signal: c_int) -> io::Result<bool> {
    // It can call `exec` in between, and then has another version.
    for _ in 0..100 {
        let Some(found) = process(to.pid).filter(|found| found.id == to) else {
            return Ok(false);
        };
        match signal_version(to.pid, found.version, signal) {
            0 => return Ok(true),
            libc::ESRCH => {}
            error => return Err(io::Error::from_raw_os_error(error)),
        }
    }
    Err(io::Error::other("it changes faster than it can be stopped"))
}

fn signal_version(pid: i32, version: i32, signal: c_int) -> c_int {
    let mut token = AuditToken([0; 8]);
    token.0[5] = pid.cast_unsigned();
    token.0[7] = version.cast_unsigned();
    // SAFETY: it reads one token.
    unsafe { proc_signal_with_audittoken(&mut token, signal) }
}

pub fn shows(pid: i32, mark: &Mark) -> bool {
    mark.file.is_some_and(|file| has_open(pid, file))
        || environment(pid).is_some_and(|all| {
            let line = format!("{MARK}={}", mark.word);
            all.split(|byte| *byte == 0)
                .any(|found| found == line.as_bytes())
        })
}

fn has_open(pid: i32, file: (u64, u64)) -> bool {
    const ONE: usize = size_of::<libc::proc_fdinfo>();
    // SAFETY: with no buffer it only counts.
    let size = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, ptr::null_mut(), 0) };
    let room = usize::try_from(size).unwrap_or(0) / ONE + 16;
    let none = libc::proc_fdinfo {
        proc_fd: 0,
        proc_fdtype: 0,
    };
    let mut open = vec![none; room];
    let size = c_int::try_from(size_of_val(&open[..])).unwrap_or(0);
    // SAFETY: the buffer has `size` bytes.
    let size = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDLISTFDS,
            0,
            open.as_mut_ptr().cast(),
            size,
        )
    };
    open.truncate(usize::try_from(size).unwrap_or(0) / ONE);
    open.iter()
        .filter(|open| c_int::try_from(open.proc_fdtype) == Ok(libc::PROX_FDTYPE_VNODE))
        .any(|open| file_of(pid, open.proc_fd) == Some(file))
}

fn file_of(pid: i32, number: i32) -> Option<(u64, u64)> {
    let mut found = mem::MaybeUninit::<FileInfo>::zeroed();
    let size = c_int::try_from(size_of::<FileInfo>()).ok()?;
    // SAFETY: the kernel writes at most `size` bytes, and all zeros is a value of the struct.
    let found = unsafe {
        let written = libc::proc_pidfdinfo(
            pid,
            number,
            PROC_PIDFDVNODEINFO,
            found.as_mut_ptr().cast(),
            size,
        );
        (written == size).then(|| found.assume_init())
    }?;
    let about = found.vnode.vi_stat;
    Some((u64::from(about.vst_dev), about.vst_ino))
}

/// The variables that it was started with, each ended by a zero. The kernel says nothing about programs of the system.
fn environment(pid: i32) -> Option<Vec<u8>> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size = 1 << 20;
    let mut buffer = vec![0_u8; size];
    // SAFETY: the name has three parts, and the buffer `size` bytes.
    let result = unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    buffer.truncate(size);
    // The number of arguments, the path of the program, zeros, the arguments and then the variables.
    let count = i32::from_ne_bytes(*buffer.first_chunk()?);
    let rest = buffer.get(4..)?;
    let rest = &rest[rest.iter().position(|byte| *byte == 0)?..];
    let mut rest = &rest[rest.iter().position(|byte| *byte != 0)?..];
    for _ in 0..count {
        rest = &rest[rest.iter().position(|byte| *byte == 0)? + 1..];
    }
    Some(rest.to_vec())
}

pub fn boot() -> io::Result<String> {
    let mut found = [0_u8; 64];
    let mut size = found.len();
    // SAFETY: the kernel writes at most `size` bytes.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            found.as_mut_ptr().cast::<c_void>(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let text = CStr::from_bytes_until_nul(&found).map_err(io::Error::other)?;
    Ok(text.to_string_lossy().into_owned())
}

pub fn check() -> io::Result<()> {
    let wrong = |what: &str| {
        Err(io::Error::other(format!(
            "this version of macOS answers in another way than heavy knows: {what}"
        )))
    };
    let own = i32::try_from(std::process::id())
        .ok()
        .and_then(process)
        .filter(|own| own.id.unique != 0 && own.version != 0);
    let Some(own) = own else {
        return wrong("about itself");
    };
    let mut child = Command::new("/bin/sleep")
        .arg("60")
        .stdin(Stdio::null())
        .spawn()?;
    let pid = i32::try_from(child.id()).map_err(io::Error::other)?;
    let found = process(pid);
    let is_known = found.is_some_and(|found| {
        found.parent == own.id.unique
            && found.id.unique > own.id.unique
            && found.version != own.version
            && found.started_by == Some(own.version)
    });
    let version = found.map_or(0, |found| found.version);
    let kill = |version| signal_version(pid, version, libc::SIGKILL);
    let tells_versions_apart = kill(version.wrapping_sub(1)) == libc::ESRCH && kill(version) == 0;
    // Has no effect if it worked.
    child.kill()?;
    let is_killed = child.wait()?.signal() == Some(libc::SIGKILL);
    if !is_known {
        return wrong("about a child");
    }
    if !tells_versions_apart || !is_killed {
        return wrong("to a signal for one version");
    }
    Ok(())
}
