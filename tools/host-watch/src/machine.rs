//! What the system says. Only macOS is read, elsewhere each reading is an error.

use crate::programs::{About, Pass};
use crate::rule::Pressure;
use std::io;

pub trait Machine {
    fn swap_used(&mut self) -> io::Result<u64>;
    fn pressure(&mut self) -> io::Result<Pressure>;
    fn free_disk(&mut self) -> io::Result<u64>;
    /// By all programs and the system, with what is compressed or swapped out at its full size.
    fn memory_used(&mut self) -> io::Result<u64>;
}

/// Apart from the others, because it can hang while another program starts.
pub trait Programs {
    fn pass(&mut self) -> io::Result<Pass>;
    fn about(&mut self, pid: i32) -> Option<About>;
}

pub use system::{Mac, MacPrograms, keep_in_ram, keep_stack_in_ram};

#[cfg(target_os = "macos")]
mod system {
    use crate::machine::{Machine, Programs};
    use crate::programs::{About, Name, Pass};
    use crate::rule::Pressure;
    use std::ffi::{CStr, OsStr, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::{io, mem, ptr};

    pub struct Mac {
        host: libc::mach_port_t,
    }

    impl Mac {
        #[allow(deprecated, reason = "libc points to another crate for this one call")]
        pub fn new() -> Mac {
            // SAFETY: it takes nothing, and the port stays valid.
            Mac {
                host: unsafe { libc::mach_host_self() },
            }
        }
    }

    impl Default for Mac {
        fn default() -> Mac {
            Mac::new()
        }
    }

    fn checked(result: c_int) -> io::Result<()> {
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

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

    impl Machine for Mac {
        fn swap_used(&mut self) -> io::Result<u64> {
            // SAFETY: the type is that of vm.swapusage.
            unsafe { sysctl::<libc::xsw_usage>(c"vm.swapusage") }.map(|swap| swap.xsu_used)
        }

        fn pressure(&mut self) -> io::Result<Pressure> {
            // SAFETY: it is an int.
            match unsafe { sysctl::<c_int>(c"kern.memorystatus_vm_pressure_level") }? {
                1 => Ok(Pressure::Normal),
                2 => Ok(Pressure::Warning),
                4 => Ok(Pressure::Critical),
                _ => Err(io::ErrorKind::InvalidData.into()),
            }
        }

        /// Of the volume with the user's files.
        fn free_disk(&mut self) -> io::Result<u64> {
            let mut found = mem::MaybeUninit::<libc::statfs>::zeroed();
            // SAFETY: the path ends with a zero, and all zeros is a value of statfs.
            let found = unsafe {
                checked(libc::statfs(
                    c"/System/Volumes/Data".as_ptr(),
                    found.as_mut_ptr(),
                ))?;
                found.assume_init()
            };
            Ok(found.f_bavail * u64::from(found.f_bsize))
        }

        fn memory_used(&mut self) -> io::Result<u64> {
            let mut found = mem::MaybeUninit::<libc::vm_statistics64>::zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            // SAFETY: `count` is the size of the struct, and all zeros is a value of it.
            let found = unsafe {
                let result = libc::host_statistics64(
                    self.host,
                    libc::HOST_VM_INFO64,
                    found.as_mut_ptr().cast(),
                    &mut count,
                );
                if result != libc::KERN_SUCCESS {
                    return Err(io::Error::other("host_statistics64 failed"));
                }
                found.assume_init()
            };
            let resident = u64::from(found.internal_page_count) + u64::from(found.wire_count);
            let pages = resident.saturating_sub(u64::from(found.purgeable_count))
                + found.total_uncompressed_pages_in_compressor;
            // SAFETY: it only reads a constant of the system.
            let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            Ok(pages * u64::try_from(page).map_err(io::Error::other)?)
        }
    }

    /// Reads through libproc, so it starts no program and needs no rights.
    #[derive(Default)]
    pub struct MacPrograms {
        pids: Vec<i32>,
    }

    fn pid_info<T>(pid: i32, flavor: c_int) -> Option<T> {
        let mut value = mem::MaybeUninit::<T>::zeroed();
        let size = c_int::try_from(size_of::<T>()).ok()?;
        // SAFETY: the kernel writes at most `size` bytes, and all zeros is a value of the C structs used here.
        unsafe {
            let written = libc::proc_pidinfo(pid, flavor, 0, value.as_mut_ptr().cast(), size);
            (written == size).then(|| value.assume_init())
        }
    }

    fn footprint(pid: i32) -> Option<u64> {
        let mut usage = mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: the flavor is that of the struct, and all zeros is a value of it.
        unsafe {
            let result =
                libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, usage.as_mut_ptr().cast());
            (result == 0).then(|| usage.assume_init().ri_phys_footprint)
        }
    }

    /// Up to the first zero.
    fn text(bytes: &[libc::c_char]) -> Vec<u8> {
        bytes
            .iter()
            .map(|byte| byte.to_ne_bytes()[0])
            .take_while(|byte| *byte != 0)
            .collect()
    }

    fn folder(pid: i32) -> Option<PathBuf> {
        let found: libc::proc_vnodepathinfo = pid_info(pid, libc::PROC_PIDVNODEPATHINFO)?;
        let path = text(found.pvi_cdir.vip_path.as_flattened());
        (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(&path)))
    }

    impl MacPrograms {
        pub fn new() -> MacPrograms {
            MacPrograms::default()
        }
    }

    impl Programs for MacPrograms {
        fn pass(&mut self) -> io::Result<Pass> {
            // SAFETY: with no buffer it only counts.
            let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
            // New ones can start in between.
            self.pids
                .resize(usize::try_from(count).unwrap_or(0) + 64, 0);
            let size = c_int::try_from(size_of_val(&self.pids[..])).map_err(io::Error::other)?;
            // SAFETY: the buffer has `size` bytes.
            let count = unsafe { libc::proc_listallpids(self.pids.as_mut_ptr().cast(), size) };
            let count = usize::try_from(count)
                .ok()
                .filter(|count| *count > 0)
                .ok_or_else(io::Error::last_os_error)?;
            let mut pass = Pass::default();
            for pid in self.pids.iter().take(count).copied().filter(|pid| *pid > 0) {
                match footprint(pid) {
                    Some(size) => pass.sizes.push((pid, size)),
                    None => pass.unreadable += 1,
                }
            }
            Ok(pass)
        }

        fn about(&mut self, pid: i32) -> Option<About> {
            let found: libc::proc_bsdinfo = pid_info(pid, libc::PROC_PIDTBSDINFO)?;
            // The longer one is empty for some.
            let name = Some(text(&found.pbi_name))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| text(&found.pbi_comm));
            let parent = i32::try_from(found.pbi_ppid).ok()?;
            Some(About {
                name: Name::clean(&name),
                parent,
                folder: folder(pid),
            })
        }
    }

    fn lock(from: *const c_void, size: usize) {
        // SAFETY: it reads and writes nothing, and says no for an address that is not ours.
        if let Err(error) = checked(unsafe { libc::mlock(from, size) }) {
            eprintln!("host-watch: {size} bytes cannot be kept in RAM: {error}");
        }
    }

    /// So that they need not be read back from swap when memory is short.
    pub fn keep_in_ram(bytes: &[u8]) {
        lock(bytes.as_ptr().cast(), bytes.len());
    }

    /// Of the thread that calls it.
    pub fn keep_stack_in_ram() {
        // SAFETY: both only read what is known about this thread. The address is the upper end.
        let (top, size) = unsafe {
            let own = libc::pthread_self();
            (
                libc::pthread_get_stackaddr_np(own),
                libc::pthread_get_stacksize_np(own),
            )
        };
        lock(top.cast::<u8>().wrapping_sub(size).cast(), size);
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use crate::machine::{Machine, Programs};
    use crate::programs::{About, Pass};
    use crate::rule::Pressure;
    use std::io;

    #[derive(Default)]
    pub struct Mac;

    impl Mac {
        pub fn new() -> Mac {
            Mac
        }
    }

    fn unknown<T>() -> io::Result<T> {
        Err(io::ErrorKind::Unsupported.into())
    }

    impl Machine for Mac {
        fn swap_used(&mut self) -> io::Result<u64> {
            unknown()
        }
        fn pressure(&mut self) -> io::Result<Pressure> {
            unknown()
        }
        fn free_disk(&mut self) -> io::Result<u64> {
            unknown()
        }
        fn memory_used(&mut self) -> io::Result<u64> {
            unknown()
        }
    }

    #[derive(Default)]
    pub struct MacPrograms;

    impl MacPrograms {
        pub fn new() -> MacPrograms {
            MacPrograms
        }
    }

    impl Programs for MacPrograms {
        fn pass(&mut self) -> io::Result<Pass> {
            unknown()
        }
        fn about(&mut self, _pid: i32) -> Option<About> {
            None
        }
    }

    pub fn keep_in_ram(_bytes: &[u8]) {}
    pub fn keep_stack_in_ram() {}
}
