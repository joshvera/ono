//! A write that ends in the middle, as on a full disk. Here it is a limit on the size of files that this process sets for
//! itself, so nothing is filled. It holds for the whole process, so this file has only one test.

use host_watch::record::{Backlog, Files};
use std::fs;

fn limit_files_to(bytes: libc::rlim_t) {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both only read and write `limit`, and the signal has no handler, so that the write fails instead.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        assert_eq!(libc::getrlimit(libc::RLIMIT_FSIZE, &mut limit), 0);
        limit.rlim_cur = bytes.min(limit.rlim_max);
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
    }
}

#[test]
fn a_part_of_a_line_is_cut_off_again_and_the_whole_is_written_later() {
    let folder = std::env::temp_dir().join(format!("host-watch-part-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let (backlog, files) = (Backlog::new(4_096), Files::new(&folder, 100_000));
    let read = || fs::read_to_string(folder.join("record.jsonl")).unwrap();
    // Five bytes each, and the limit is in the middle of one.
    limit_files_to(1_003);
    (1_000..1_150_u32).for_each(|number| backlog.add(&number));
    backlog.write_to(&files).unwrap();
    (1_150..1_300_u32).for_each(|number| backlog.add(&number));
    assert!(backlog.write_to(&files).is_err());
    assert_eq!(read().len(), 750, "nothing of what failed is left");
    limit_files_to(libc::RLIM_INFINITY);
    backlog.write_to(&files).unwrap();
    let numbers: Vec<u32> = read().lines().map(|line| line.parse().unwrap()).collect();
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(numbers, (1_000..1_300).collect::<Vec<_>>());
}
