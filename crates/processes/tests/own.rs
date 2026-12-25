//! About processes of this test, on the system it runs on.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn wait_for(what: &str, mut is_so: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_child_is_listed_with_its_parent_until_it_ends() {
    let mut child = Command::new("sleep")
        .arg("60")
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let pid = i32::try_from(child.id()).unwrap();
    wait_for("it is named after exec", || {
        processes::about(pid).is_some_and(|about| about.name == b"sleep")
    });
    assert!(processes::all().unwrap().contains(&pid));
    let about = processes::about(pid).unwrap();
    assert_eq!(about.parent, i32::try_from(std::process::id()).unwrap());
    assert!(!about.is_halted);
    assert!(processes::footprint(pid).unwrap() > 0);
    child.kill().unwrap();
    wait_for("one that nobody waited for has ended", || {
        processes::about(pid).is_none()
    });
    child.wait().unwrap();
}

#[test]
fn a_footprint_grows_with_what_is_written() {
    const SIZE: usize = 24 << 20;
    let own = i32::try_from(std::process::id()).unwrap();
    let before = processes::footprint(own).unwrap();
    let bytes = std::hint::black_box(vec![1_u8; SIZE]);
    let after = processes::footprint(own).unwrap();
    // Other tests run beside this one.
    let grown = after.saturating_sub(before);
    assert!(grown >= (SIZE as u64) * 9 / 10, "{grown}");
    drop(bytes);
}

#[test]
fn the_memory_of_the_machine_is_read() {
    assert!(processes::memory().unwrap().available <= 100);
    assert!(processes::total_memory().unwrap() > 1 << 28);
}
