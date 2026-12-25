//! Starts the command halted, so that the guard knows it before its first step.

use crate::exit;
use crate::front::NotStarted;
use std::ffi::{CString, OsString, c_char, c_int};
use std::os::unix::ffi::OsStrExt;
use std::{io, ptr};

/// With its variables, as the system wants them.
#[derive(Debug)]
pub struct Command {
    arguments: Vec<CString>,
    variables: Vec<CString>,
    /// Where the process says that it could not become the program.
    #[cfg(not(target_os = "macos"))]
    failure: Option<std::fs::File>,
}

/// Each list ends with a null, and stays valid as long as the strings do.
fn pointers(strings: &[CString]) -> Vec<*mut c_char> {
    let all = strings.iter().map(|string| string.as_ptr().cast_mut());
    all.chain([ptr::null_mut()]).collect()
}

fn code(error: c_int) -> NotStarted {
    NotStarted(if error == libc::ENOENT {
        exit::NOT_FOUND
    } else {
        exit::CANNOT_RUN
    })
}

impl Command {
    pub fn new(
        arguments: &[OsString],
        variables: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> io::Result<Command> {
        let string = |bytes: &[u8]| CString::new(bytes).map_err(io::Error::other);
        let variables = variables.into_iter().map(|(name, value)| {
            let mut line = name;
            line.push("=");
            line.push(value);
            string(line.as_bytes())
        });
        Ok(Command {
            arguments: arguments
                .iter()
                .map(|argument| string(argument.as_bytes()))
                .collect::<io::Result<_>>()?,
            variables: variables.collect::<io::Result<_>>()?,
            #[cfg(not(target_os = "macos"))]
            failure: None,
        })
    }

    /// Returns its process ID. It runs from the next SIGCONT on.
    #[cfg(target_os = "macos")]
    pub fn start_halted(&mut self) -> Result<i32, NotStarted> {
        use std::mem;
        let arguments = pointers(&self.arguments);
        let variables = pointers(&self.variables);
        let Some(program) = self.arguments.first() else {
            return Err(NotStarted(exit::NOT_FOUND));
        };
        let mut pid = 0;
        // SAFETY: the attributes and the sets are filled in before they are read, and the lists end with a null.
        let error = unsafe {
            let mut attributes: libc::posix_spawnattr_t = mem::zeroed();
            let (mut to_default, mut mask) = (mem::zeroed(), mem::zeroed());
            libc::sigemptyset(&mut mask);
            libc::sigemptyset(&mut to_default);
            // Rust ignores it from the start, and that would be passed on.
            libc::sigaddset(&mut to_default, libc::SIGPIPE);
            let flags = libc::POSIX_SPAWN_START_SUSPENDED
                | libc::POSIX_SPAWN_SETSIGDEF
                | libc::POSIX_SPAWN_SETSIGMASK;
            libc::posix_spawnattr_init(&mut attributes);
            libc::posix_spawnattr_setsigdefault(&mut attributes, &to_default);
            libc::posix_spawnattr_setsigmask(&mut attributes, &mask);
            libc::posix_spawnattr_setflags(&mut attributes, i16::try_from(flags).unwrap_or(0));
            let error = libc::posix_spawnp(
                &mut pid,
                program.as_ptr(),
                ptr::null(),
                &attributes,
                arguments.as_ptr(),
                variables.as_ptr(),
            );
            libc::posix_spawnattr_destroy(&mut attributes);
            error
        };
        if error == 0 {
            Ok(pid)
        } else {
            Err(code(error))
        }
    }

    /// Why it never became the program. To be asked once it has ended.
    #[cfg(target_os = "macos")]
    pub fn failure(&mut self) -> Option<NotStarted> {
        None
    }

    /// Linux cannot start a program halted, so the new process halts itself before it becomes that program. Whether that
    /// works is known only later.
    #[cfg(not(target_os = "macos"))]
    pub fn start_halted(&mut self) -> Result<i32, NotStarted> {
        use std::os::fd::FromRawFd;
        let arguments = pointers(&self.arguments);
        let variables = pointers(&self.variables);
        let last_error = || io::Error::last_os_error().raw_os_error().unwrap_or(0);
        let mut ends = [0; 2];
        // SAFETY: there is room for two. The front has one thread, so the new process may go on until it calls exec, and it
        // only makes calls of the system. The lists were made before, and end with a null.
        unsafe {
            if libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
                return Err(code(last_error()));
            }
            let pid = libc::fork();
            if pid == 0 {
                let mut mask = std::mem::zeroed();
                libc::sigemptyset(&mut mask);
                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                crate::signals::stop_catching();
                libc::sigprocmask(libc::SIG_SETMASK, &mask, ptr::null_mut());
                libc::raise(libc::SIGSTOP);
                libc::execvpe(
                    *arguments.as_ptr(),
                    arguments.as_ptr().cast(),
                    variables.as_ptr().cast(),
                );
                let error = last_error().to_ne_bytes();
                libc::write(ends[1], error.as_ptr().cast(), error.len());
                libc::_exit(exit::NOT_FOUND);
            }
            libc::close(ends[1]);
            let read = std::fs::File::from_raw_fd(ends[0]);
            if pid < 0 {
                return Err(code(last_error()));
            }
            self.failure = Some(read);
            let mut status = 0;
            while libc::waitpid(pid, &mut status, libc::WUNTRACED) < 0
                && last_error() == libc::EINTR
            {}
            Ok(pid)
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn failure(&mut self) -> Option<NotStarted> {
        use std::io::Read;
        let mut error = [0; 4];
        self.failure.take()?.read_exact(&mut error).ok()?;
        Some(code(c_int::from_ne_bytes(error)))
    }
}
