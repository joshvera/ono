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
    sender: Sender<Process>,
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
        let own = (Arc::clone(&queue), sender.clone());
        std::thread::Builder::new()
            .name("forks".to_owned())
            .stack_size(256 << 10)
            .spawn(move || listen(&own.0, &own.1))?;
        Ok(Forks {
            queue,
            sender,
            news,
        })
    }

    pub fn news(&self) -> Vec<Process> {
        self.news.try_iter().collect()
    }

    /// Also tells of what it has started before, because the kernel does not. Does nothing for one that has ended.
    pub fn follow(&self, pid: i32) {
        if follow(&self.queue, pid) {
            ask(&self.queue, &self.sender, &mut HashSet::new(), vec![pid]);
        }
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

/// Tells of these and of all below them that were not followed yet, and follows those. False if nobody listens any more.
fn ask(
    queue: &OwnedFd,
    sender: &Sender<Process>,
    followed: &mut HashSet<u64>,
    mut pids: Vec<i32>,
) -> bool {
    while let Some(pid) = pids.pop() {
        // Its children name its version, and it can end between the two calls. So it comes first.
        let mut found: Vec<Process> = process(pid).into_iter().collect();
        for child in children(pid) {
            // It may have started another before the kernel was asked to tell of it.
            if followed.insert(child.id.unique) && follow(queue, child.id.pid) {
                pids.push(child.id.pid);
            }
            found.push(child);
        }
        for process in found {
            if sender.send(process).is_err() {
                return false;
            }
        }
    }
    true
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
    // On a busy machine, others would run first, and then the parent is gone. It works without that too.
    // SAFETY: it is about this thread only.
    let _ = unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0)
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
        let pids = events.iter().take(count);
        let pids = pids.filter_map(|event| i32::try_from(event.ident).ok());
        if !ask(queue, sender, &mut followed, pids.collect()) {
            return;
        }
        if followed.len() > 100_000 {
            followed.clear();
        }
    }
}
