//! What macOS really says, about this test itself.
#![cfg(target_os = "macos")]

use host_watch::GIB;
use host_watch::machine::{Mac, MacPrograms, Machine, Programs};
use host_watch::programs::Passes;
use std::hint::black_box;
use std::time::Duration;

#[test]
fn the_machine_can_be_read() {
    let mut mac = Mac::new();
    assert!(mac.free_disk().unwrap() > 0);
    assert!(mac.memory_used().unwrap() > GIB);
    mac.swap_used().unwrap();
    mac.pressure().unwrap();
}

#[test]
fn a_program_that_grows_is_seen_with_its_size_parents_and_folder() {
    let own = i32::try_from(std::process::id()).unwrap();
    let mut programs = MacPrograms::default();
    let mut size = || {
        let pass = programs.pass().unwrap();
        pass.sizes
            .iter()
            .find(|(pid, _)| *pid == own)
            .map(|(_, size)| *size)
            .unwrap()
    };
    let before = size();
    // Little, and not a threshold of anything.
    let memory = black_box(vec![1_u8; 32 << 20]);
    let grown = size() - before;
    assert!((30 << 20..64 << 20).contains(&grown), "{grown}");
    drop(memory);

    let about = programs.about(own).unwrap();
    assert_eq!(
        about.folder,
        std::env::current_dir().unwrap().canonicalize().ok()
    );
    assert_eq!(
        about.parent,
        i32::try_from(std::os::unix::process::parent_id()).unwrap()
    );
    let pass = programs.pass().unwrap();
    let count = pass.sizes.len() + pass.unreadable;
    let snapshot = Passes::default().add(Duration::ZERO, pass, |pid| programs.about(pid));
    assert!(
        count > 50 && snapshot.unreadable > 0,
        "some are the system's: {snapshot:?}"
    );
    assert_eq!(snapshot.largest.len(), 5);
    assert!(snapshot.largest.is_sorted_by(|a, b| a.size >= b.size));
}
