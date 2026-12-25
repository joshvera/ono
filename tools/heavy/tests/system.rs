//! What this program takes for granted about the kernel.

mod common;

use common::{runs, wait_for};
use heavy::system::{Identity, Real, System};
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};

#[test]
fn the_kernel_answers_as_expected() {
    Real::new().check().unwrap();
}

#[test]
fn a_signal_reaches_a_process_that_became_another_program_and_nobody_else() {
    let mut system = Real::new();
    let mut child = Command::new("sh")
        .args(["-c", "read line; exec sleep 300"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = i32::try_from(child.id()).unwrap();
    let before = system.process(pid).unwrap();
    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    wait_for("it is another program", || {
        system.name(before.id) == "sleep"
    });
    let after = system.process(pid).unwrap();
    assert_eq!(after.id, before.id);
    #[cfg(target_os = "macos")]
    assert_ne!(after.version, before.version);
    // Somebody else had this process ID before.
    let old = Identity {
        pid,
        unique: before.id.unique - 1,
    };
    assert!(!system.is_there(old));
    assert!(!system.signal(old, libc::SIGKILL).unwrap());
    assert!(runs(pid));
    assert!(system.signal(before.id, libc::SIGKILL).unwrap());
    // Nobody has asked for its exit code yet.
    wait_for("it has ended", || !system.is_there(before.id));
    assert!(!system.signal(before.id, libc::SIGKILL).unwrap());
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
}

/// A shell that starts a child, and another one once it is told to. Both end with the test.
#[cfg(target_os = "macos")]
struct Shell {
    process: std::process::Child,
    id: Identity,
    system: Real,
}

#[cfg(target_os = "macos")]
impl Shell {
    fn new() -> Shell {
        let process = Command::new("sh")
            .args(["-c", "sleep 300 & read line; sleep 300 & wait"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut system = Real::new();
        system.listen().unwrap();
        let pid = i32::try_from(process.id()).unwrap();
        let id = system.process(pid).unwrap().id;
        let mut shell = Shell {
            process,
            id,
            system,
        };
        wait_for("its first child", || shell.children().len() == 1);
        shell
    }

    fn children(&mut self) -> Vec<Identity> {
        let mut children = self.system.processes().unwrap();
        children.retain(|process| process.parent == self.id.unique);
        children.into_iter().map(|process| process.id).collect()
    }

    /// All that the kernel tells until it has told of this many children.
    fn news(&mut self, count: usize) -> Vec<Identity> {
        let mut told = Vec::new();
        wait_for("the kernel tells of its children", || {
            let news = self.system.news();
            told.extend(news.into_iter().map(|process| process.id));
            let children = self.children();
            children.len() == count && children.iter().all(|child| told.contains(child))
        });
        told
    }
}

#[cfg(target_os = "macos")]
impl Drop for Shell {
    fn drop(&mut self) {
        for child in self.children() {
            let _ = self.system.signal(child, libc::SIGKILL);
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// It can have started some between the look that found it and the call that follows it.
#[cfg(target_os = "macos")]
#[test]
fn what_a_process_had_started_before_it_was_followed_is_told() {
    let mut shell = Shell::new();
    shell.system.follow(shell.id);
    shell.news(1);
}

/// The child names the version of its parent, and the parent can end between two calls. So that one is asked first.
#[cfg(target_os = "macos")]
#[test]
fn the_parent_is_asked_before_its_children() {
    let mut shell = Shell::new();
    let first = shell.children();
    shell.system.follow(shell.id);
    // What it says of the first one does not matter here.
    std::thread::sleep(std::time::Duration::from_millis(100));
    shell.system.news();
    let input = shell.process.stdin.as_mut().unwrap();
    input.write_all(b"\n").unwrap();
    let mut told = Vec::new();
    wait_for("the kernel tells of the second one", || {
        told.extend(shell.system.news().into_iter().map(|process| process.id));
        told.iter().any(|id| *id != shell.id && !first.contains(id))
    });
    assert_eq!(told[0], shell.id, "{told:?}");
}
