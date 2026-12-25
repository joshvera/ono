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
