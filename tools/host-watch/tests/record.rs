//! The record keeps to its size, and loses only the oldest lines.

use host_watch::record::{Backlog, Files};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "host-watch-record-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Folder(folder)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }

    /// The numbers in both files, from the oldest.
    fn numbers(&self) -> Vec<u32> {
        let both = self.read("record.1.jsonl") + &self.read("record.jsonl");
        both.lines().map(|line| line.parse().unwrap()).collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn two_files_stay_within_their_size_and_hold_the_newest_lines() {
    let folder = Folder::new();
    let (backlog, files) = (Backlog::new(4_096), Files::new(&folder.0, 1_000));
    for number in 0..5_000_u32 {
        backlog.add(&number);
        if number % 7 == 0 {
            backlog.write_to(&files).unwrap();
            for name in ["record.jsonl", "record.1.jsonl"] {
                assert!(folder.read(name).len() <= 1_000);
            }
        }
    }
    backlog.write_to(&files).unwrap();
    let numbers = folder.numbers();
    let first = numbers[0];
    assert_eq!(
        numbers,
        (first..5_000).collect::<Vec<_>>(),
        "none is missing in between"
    );
    assert!(
        numbers.len() > 190,
        "the older file was full: {}",
        numbers.len()
    );
}

#[test]
fn while_nothing_can_be_written_the_newest_lines_wait() {
    let folder = Folder::new();
    let (backlog, files) = (Backlog::new(500), Files::new(&folder.0, 100_000));
    fs::create_dir(folder.0.join("record.jsonl")).unwrap();
    for number in 1_000..2_000_u32 {
        backlog.add(&number);
        if number % 100 == 0 {
            assert!(backlog.write_to(&files).is_err());
        }
    }
    fs::remove_dir(folder.0.join("record.jsonl")).unwrap();
    backlog.write_to(&files).unwrap();
    // Five bytes each.
    assert_eq!(folder.numbers(), (1_900..2_000).collect::<Vec<_>>());
    backlog.write_to(&files).unwrap();
    assert_eq!(folder.numbers().len(), 100, "none is written twice");
}

#[test]
fn a_line_that_was_cut_short_does_not_spoil_the_next() {
    let folder = Folder::new();
    fs::write(folder.0.join("record.jsonl"), "1\n2\n{\"at\":17").unwrap();
    let backlog = Backlog::new(500);
    backlog.add(&3);
    backlog.write_to(&Files::new(&folder.0, 1_000)).unwrap();
    assert_eq!(folder.read("record.jsonl"), "1\n2\n{\"at\":17\n3\n");
}

#[test]
fn a_long_line_does_not_hold_up_the_others() {
    let folder = Folder::new();
    let backlog = Backlog::new(1 << 20);
    let long = "7".repeat(100_000);
    backlog.add_line(b"1\n");
    backlog.add_line(format!("{long}\n").as_bytes());
    backlog.add_line(b"2\n");
    let files = Files::new(&folder.0, 1_000_000);
    backlog.write_to(&files).unwrap();
    assert!(folder.read("record.jsonl") == format!("1\n{long}\n2\n"));
}

#[test]
fn the_end_of_a_line_that_was_cut_short_counts_too() {
    let folder = Folder::new();
    fs::write(folder.0.join("record.jsonl"), "x".repeat(995)).unwrap();
    let backlog = Backlog::new(500);
    backlog.add(&1_000);
    backlog.write_to(&Files::new(&folder.0, 1_000)).unwrap();
    assert_eq!(folder.read("record.jsonl"), "1000\n");
    assert_eq!(folder.read("record.1.jsonl").len(), 995);
}
