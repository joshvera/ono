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
    use std::ffi::{CStr, OsStr, c_int};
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
            Ok(match processes::memory()?.pressure {
                processes::Pressure::Normal => Pressure::Normal,
                processes::Pressure::Warning => Pressure::Warning,
                processes::Pressure::Critical => Pressure::Critical,
            })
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

    /// Starts no program and needs no rights.
    #[derive(Default)]
    pub struct MacPrograms;

    fn pid_info<T>(pid: i32, flavor: c_int) -> Option<T> {
        let mut value = mem::MaybeUninit::<T>::zeroed();
        let size = c_int::try_from(size_of::<T>()).ok()?;
        // SAFETY: the kernel writes at most `size` bytes, and all zeros is a value of the C structs used here.
        unsafe {
            let written = libc::proc_pidinfo(pid, flavor, 0, value.as_mut_ptr().cast(), size);
            (written == size).then(|| value.assume_init())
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
            MacPrograms
        }
    }

    impl Programs for MacPrograms {
        fn pass(&mut self) -> io::Result<Pass> {
            let mut pass = Pass::default();
            for pid in processes::all()? {
                match processes::footprint(pid) {
                    Some(size) => pass.sizes.push((pid, size)),
                    None => pass.unreadable += 1,
                }
            }
            Ok(pass)
        }

        fn about(&mut self, pid: i32) -> Option<About> {
            let found = processes::about(pid)?;
            Some(About {
                name: Name::clean(&found.name),
                parent: found.parent,
                folder: folder(pid),
            })
        }
    }

    /// So that they need not be read back from swap when memory is short.
    pub fn keep_in_ram(bytes: &[u8]) {
        // SAFETY: it reads and writes nothing, and says no for an address that is not ours.
        let result = unsafe { libc::mlock(bytes.as_ptr().cast(), bytes.len()) };
        if let Err(error) = checked(result) {
            let size = bytes.len();
            eprintln!("host-watch: {size} bytes cannot be kept in RAM: {error}");
        }
    }

    /// Of the thread that calls it.
    pub fn keep_stack_in_ram() {
        if let Err(error) = processes::keep_stack_in_ram() {
            eprintln!("host-watch: the stack cannot be kept in RAM: {error}");
        }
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
