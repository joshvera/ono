//! The kernel tells of each fork and `exec`. A process that starts another and ends at once is gone within a millisecond, so
//! the thread that listens does nothing else and waits for nobody.

use crate::system::Process;
use crate::system::own::{children, process};
use std::collections::HashSet;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::{io, ptr};

#[derive(Debug)]
pub struct Forks {
    queue: Arc<OwnedFd>,
    news: Receiver<Process>,
}

impl Forks {
    pub fn start() -> io::Result<Forks> {
        // SAFETY: it takes nothing.
        let queue = unsafe { libc::kqueue() };
        if queue < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: it was just opened, and nothing else has it.
        let queue = Arc::new(unsafe { OwnedFd::from_raw_fd(queue) });
        let (sender, news) = channel();
        let own = Arc::clone(&queue);
        std::thread::Builder::new()
            .name("forks".to_owned())
            .stack_size(256 << 10)
            .spawn(move || listen(&own, &sender))?;
        Ok(Forks { queue, news })
    }

    pub fn news(&self) -> Vec<Process> {
        self.news.try_iter().collect()
    }

    /// Does nothing for one that has ended.
    pub fn follow(&self, pid: i32) {
        follow(&self.queue, pid);
    }
}

fn follow(queue: &OwnedFd, pid: i32) -> bool {
    let Ok(ident) = usize::try_from(pid) else {
        return false;
    };
    let change = libc::kevent {
        ident,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_CLEAR,
        fflags: libc::NOTE_FORK | libc::NOTE_EXEC,
        data: 0,
        udata: ptr::null_mut(),
    };
    // SAFETY: it reads one change and writes nothing.
    unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            &change,
            1,
            ptr::null_mut(),
            0,
            ptr::null(),
        ) == 0
    }
}

fn listen(queue: &OwnedFd, sender: &Sender<Process>) {
    const MOST: usize = 64;
    let none = libc::kevent {
        ident: 0,
        filter: 0,
        flags: 0,
        fflags: 0,
        data: 0,
        udata: ptr::null_mut(),
    };
    let mut events = [none; MOST];
    let mut followed = HashSet::new();
    loop {
        let room = i32::try_from(MOST).unwrap_or(1);
        // SAFETY: there is room for so many events.
        let count = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                ptr::null(),
                0,
                events.as_mut_ptr(),
                room,
                ptr::null(),
            )
        };
        let Ok(count) = usize::try_from(count) else {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        };
        let mut to_ask: Vec<i32> = events
            .iter()
            .take(count)
            .filter_map(|event| i32::try_from(event.ident).ok())
            .collect();
        while let Some(pid) = to_ask.pop() {
            let mut found = children(pid);
            for child in &found {
                // It may have started another before the kernel was asked to tell of it.
                if followed.insert(child.id.unique) && follow(queue, child.id.pid) {
                    to_ask.push(child.id.pid);
                }
            }
            found.extend(process(pid));
            for process in found {
                if sender.send(process).is_err() {
                    return;
                }
            }
        }
        if followed.len() > 100_000 {
            followed.clear();
        }
    }
}
