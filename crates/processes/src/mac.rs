use crate::{About, Memory, Pressure, checked};
use std::ffi::{CStr, c_int};
use std::{io, mem, ptr};

/// `T` has to be the plain C type of that name.
unsafe fn sysctl<T>(name: &CStr) -> io::Result<T> {
    let mut value = mem::MaybeUninit::<T>::zeroed();
    let mut size = size_of::<T>();
    // SAFETY: the kernel writes at most `size` bytes, and all zeros is a value of the C types used here.
    unsafe {
        checked(libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &mut size,
            ptr::null_mut(),
            0,
        ))?;
        if size != size_of::<T>() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(value.assume_init())
    }
}

pub fn all() -> io::Result<Vec<i32>> {
    // SAFETY: with no buffer it only counts.
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    // New ones can start in between.
    let mut pids = vec![0; usize::try_from(count).unwrap_or(0) + 256];
    let size = c_int::try_from(size_of_val(&pids[..])).map_err(io::Error::other)?;
    // SAFETY: the buffer has `size` bytes.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
    let count = usize::try_from(count)
        .ok()
        .filter(|count| *count > 0)
        .ok_or_else(io::Error::last_os_error)?;
    pids.truncate(count);
    pids.retain(|pid| *pid > 0);
    Ok(pids)
}

/// Up to the first zero.
fn text(bytes: &[libc::c_char]) -> Vec<u8> {
    bytes
        .iter()
        .map(|byte| byte.to_ne_bytes()[0])
        .take_while(|byte| *byte != 0)
        .collect()
}

pub fn about(pid: i32) -> Option<About> {
    let mut found = mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = c_int::try_from(size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: the kernel writes at most `size` bytes, and all zeros is a value of the struct.
    let found = unsafe {
        let written = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            found.as_mut_ptr().cast(),
            size,
        );
        (written == size).then(|| found.assume_init())
    }?;
    // The longer one is empty for some.
    let name = Some(text(&found.pbi_name))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| text(&found.pbi_comm));
    Some(About {
        name,
        parent: i32::try_from(found.pbi_ppid).ok()?,
        user: found.pbi_uid,
        started: found.pbi_start_tvsec * 1_000_000 + found.pbi_start_tvusec,
        is_halted: found.pbi_status == libc::SSTOP,
    })
}

pub fn footprint(pid: i32) -> Option<u64> {
    let mut usage = mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: the flavor is that of the struct, and all zeros is a value of it.
    unsafe {
        let result = libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, usage.as_mut_ptr().cast());
        (result == 0).then(|| usage.assume_init().ri_phys_footprint)
    }
}

pub fn memory() -> io::Result<Memory> {
    // SAFETY: both are ints.
    let (pressure, available) = unsafe {
        (
            sysctl::<c_int>(c"kern.memorystatus_vm_pressure_level")?,
            sysctl::<c_int>(c"kern.memorystatus_level")?,
        )
    };
    Ok(Memory {
        pressure: match pressure {
            1 => Pressure::Normal,
            2 => Pressure::Warning,
            4 => Pressure::Critical,
            _ => return Err(io::ErrorKind::InvalidData.into()),
        },
        available: u32::try_from(available).map_err(io::Error::other)?,
    })
}

pub fn total_memory() -> io::Result<u64> {
    // SAFETY: it is a 64-bit number.
    unsafe { sysctl(c"hw.memsize") }
}

pub fn keep_stack_in_ram() -> io::Result<()> {
    // SAFETY: both only read what is known about this thread. The address is the upper end.
    let (top, size) = unsafe {
        let own = libc::pthread_self();
        (
            libc::pthread_get_stackaddr_np(own),
            libc::pthread_get_stacksize_np(own),
        )
    };
    let from = top.cast::<u8>().wrapping_sub(size);
    // SAFETY: it reads and writes nothing, and says no for an address that is not ours.
    checked(unsafe { libc::mlock(from.cast(), size) })
}
