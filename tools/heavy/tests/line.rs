//! Who starts when, the settings, the lock, and what `heavy status` shows.

mod common;

use common::{Place, errors, runs, signal, wait_for};
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::CommandExt;
use std::time::{Duration, Instant};

fn waits(place: &Place, count: usize) {
    wait_for("they wait", || {
        let jobs = place.jobs();
        jobs.iter().filter(|job| !job.is_running()).count() == count
    });
}

#[test]
fn a_later_job_passes_only_if_it_cannot_delay_the_first() {
    let place = Place::new();
    let holder = place.start(
        &["--memory", "0.3"],
        "echo $$ > holder; until test -e go; do sleep 0.05; done",
    );
    place.pid("holder");
    let first = place.start(&["--memory", "0.4"], "echo first >> order; sleep 1");
    waits(&place, 1);
    let delays = place.start(&["--memory", "0.3"], "echo delays >> order");
    waits(&place, 2);
    // Fits beside the first, and beside the holder.
    let passes = place
        .start(&["--memory", "0.2"], "echo passes >> order")
        .end();
    assert!(passes.status.success(), "{}", errors(&passes));
    std::thread::sleep(Duration::from_secs(2));
    fs::write(place.work().join("go"), "").unwrap();
    for running in [holder, first, delays] {
        let output = running.end();
        assert!(output.status.success(), "{}", errors(&output));
    }
    let order = fs::read_to_string(place.work().join("order")).unwrap();
    assert_eq!(order, "passes\nfirst\ndelays\n");
}

#[test]
fn twenty_at_once_stay_within_the_limits() {
    let place = Place::new();
    // The first ones wait for each other, so that as many run at once as may.
    let script = "echo + >> marks; until test $(grep -c + marks) -ge 3; do sleep 0.05; done; sleep 0.3; echo - >> marks";
    let all: Vec<_> = (0..20).map(|_| place.start(&[], script)).collect();
    for running in all {
        let output = running.end();
        assert!(output.status.success(), "{}", errors(&output));
    }
    let marks = fs::read_to_string(place.work().join("marks")).unwrap();
    let (mut now, mut most, mut started) = (0, 0, 0);
    for mark in marks.lines() {
        if mark == "+" {
            now += 1;
            started += 1;
        } else {
            now -= 1;
        }
        most = most.max(now);
    }
    // 600 MB for 200 MB each.
    assert_eq!((started, most), (20, 3), "{marks}");
    assert_eq!(
        fs::read_to_string(place.state().join("counter")).unwrap(),
        "20"
    );
    assert!(place.is_empty());
}

#[test]
fn a_killed_waiter_holds_nobody_up_and_a_halted_one_not_for_long() {
    let place = Place::new();
    let holder = place.start(
        &["--memory", "0.6"],
        "echo $$ > holder; until test -e go; do sleep 0.05; done",
    );
    place.pid("holder");
    let killed = place.start(&["--memory", "0.6"], "touch killed");
    waits(&place, 1);
    let halted = place.start(&["--memory", "0.6"], "touch halted");
    waits(&place, 2);
    let last = place.start(&["--memory", "0.6"], "true");
    waits(&place, 3);
    signal(halted.pid(), libc::SIGSTOP);
    drop(killed);
    fs::write(place.work().join("go"), "").unwrap();
    let start = Instant::now();
    assert!(last.end().status.success());
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "{:?}",
        start.elapsed()
    );
    assert!(!place.has("killed") && !place.has("halted"));
    signal(halted.pid(), libc::SIGCONT);
    assert!(halted.end().status.success(), "it had kept its place");
    assert!(place.has("halted") && holder.end().status.success());
}

#[test]
fn a_waiter_that_no_longer_fits_is_refused() {
    let place = Place::new();
    let holder = place.start(&["--memory", "0.6"], "echo $$ > holder; sleep 300");
    let pid = place.pid("holder");
    let waiter = place.start(&["--memory", "0.5"], "touch ran");
    waits(&place, 1);
    place.set(r#""memory_gb": 0.4"#);
    let output = waiter.end();
    assert_eq!(output.status.code(), Some(87), "{}", errors(&output));
    assert!(errors(&output).contains("0.40 GB"), "{}", errors(&output));
    assert!(runs(pid), "what runs may go on");
    place.write_settings("{\"memory_gb\": 0.6,, }");
    let output = place.run(&[], "touch ran");
    assert_eq!(output.status.code(), Some(87));
    assert!(
        errors(&output).contains("settings.json"),
        "{}",
        errors(&output)
    );
    std::thread::sleep(Duration::from_secs(1));
    assert!(runs(pid) && !place.has("ran"));
    drop(holder);
}

/// A process that takes the lock of the queue and does nothing more.
fn hold_the_lock(place: &Place) -> i32 {
    let path = place.state().join("queue.lock");
    fs::write(&path, "").unwrap();
    let path = CString::new(path.into_os_string().into_vec()).unwrap();
    // The new process makes calls of the system only.
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe {
            let file = libc::open(path.as_ptr(), libc::O_RDWR);
            let mut range: libc::flock = std::mem::zeroed();
            range.l_type = libc::F_WRLCK as _;
            if libc::fcntl(file, libc::F_SETLKW, &range) != 0 {
                libc::_exit(1);
            }
            loop {
                libc::pause();
            }
        }
    }
    let lock = heavy::lock::Lock::open(&place.state().join("queue.lock")).unwrap();
    wait_for("it has the lock", || lock.holder() == Some(pid));
    pid
}

#[test]
fn whoever_holds_the_lock_is_named_and_a_killed_holder_lets_go() {
    let place = Place::new();
    let holder = hold_the_lock(&place);
    let mut waiter = place.start(&[], "true");
    std::thread::sleep(Duration::from_secs(6));
    assert!(!waiter.has_ended());
    let status = || String::from_utf8(place.heavy("status").output().unwrap().stdout).unwrap();
    assert!(
        !status().contains("HELD UP"),
        "it is not halted: {}",
        status()
    );
    signal(holder, libc::SIGSTOP);
    wait_for("status names it", || {
        status().contains(&format!("HELD UP by process {holder},"))
    });
    signal(holder, libc::SIGKILL);
    unsafe { libc::waitpid(holder, std::ptr::null_mut(), 0) };
    let output = waiter.end();
    assert!(output.status.success());
    let line = format!("heavy: waiting for process {holder}, which holds the lock of the queue");
    assert!(errors(&output).contains(&line), "{}", errors(&output));
}

#[test]
fn status_needs_no_right_to_write_and_writes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let place = Place::new();
    let allow = |mode| {
        fs::set_permissions(place.state(), fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o500);
    let output = place.heavy("status").output().unwrap();
    allow(0o700);
    assert!(output.status.success(), "{}", errors(&output));
    let files = fs::read_dir(place.state()).unwrap();
    let names: Vec<_> = files.map(|file| file.unwrap().file_name()).collect();
    assert_eq!(names, ["settings.json"]);
    // Nobody has used it yet.
    fs::remove_dir_all(place.state()).unwrap();
    let output = place.heavy("status").output().unwrap();
    assert!(output.status.success(), "{}", errors(&output));
    assert!(!place.state().exists());
}

/// Whoever waits for a disk or a network can well share cores, so the limits are what the file says.
#[test]
fn the_limits_can_be_above_what_the_machine_has() {
    let place = Place::new();
    let machine = std::thread::available_parallelism().unwrap().get();
    let cores = 32.max(2 * machine);
    let gb = 96.max(2 * processes::total_memory().unwrap() / heavy::settings::GIB);
    place.set(&format!(
        "\"memory_gb\": {gb}, \"cores\": {cores}, \"jobs\": 10"
    ));
    let (memory, half) = (gb.to_string(), (cores / 2).to_string());
    let first = place.start(
        &["--memory", "1", "--cores", &half],
        "echo $$ > first; until test -e go; do sleep 0.05; done",
    );
    place.pid("first");
    // Together they reserve every core of the limit.
    let second = place.run(
        &["--memory", "1", "--cores", &half],
        "echo $CARGO_BUILD_JOBS",
    );
    assert_eq!(
        second.stdout,
        format!("{half}\n").into_bytes(),
        "{}",
        errors(&second)
    );
    let output = place.heavy("status").arg("--json").output().unwrap();
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["limits"]["memory"], gb * heavy::settings::GIB);
    assert_eq!(json["limits"]["cores"], cores);
    assert_eq!(json["limits"]["jobs"], 10);
    fs::write(place.work().join("go"), "").unwrap();
    assert!(first.end().status.success());
    // One job may also ask for all of it.
    let all = place.run(
        &["--memory", &memory, "--cores", &cores.to_string()],
        "exit 5",
    );
    assert_eq!(all.status.code(), Some(5), "{}", errors(&all));
}

#[test]
fn status_shows_what_runs_and_what_waits() {
    let place = Place::new();
    let nothing = place.heavy("status").output().unwrap();
    let text = String::from_utf8(nothing.stdout).unwrap();
    assert_eq!(
        text,
        "reserved: 0 GB of 0.60 GB, 0 of 8 cores, 0 of 6 jobs. Memory of the machine: normal\n"
    );
    let project = place.work().join("some-project");
    fs::create_dir_all(project.join(".git")).unwrap();
    let mut command = place.job(&["--memory", "0.5"], "echo $$ > ../runs; sleep 300");
    command.current_dir(&project).process_group(0);
    let mut running = command.spawn().unwrap();
    let main = place.pid("runs");
    let waiter = place.start(&["--memory", "0.3"], "true");
    waits(&place, 1);
    let output = place.heavy("status").output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(
        lines[0].starts_with("reserved: 0.50 GB of 0.60 GB, 1 of 8 cores, 1 of 6 jobs."),
        "{text}"
    );
    assert!(
        lines[1].starts_with("1 some-project: 0.50 GB, 1 cores, runs for "),
        "{text}"
    );
    assert!(
        lines[1].contains(&format!("process {main}: sh -c ")),
        "{text}"
    );
    assert!(lines[2].contains("it waits for memory"), "{text}");
    let output = place.heavy("status").arg("--json").output().unwrap();
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["jobs"][0]["pid"], main);
    assert_eq!(json["jobs"][0]["is_unguarded"], false);
    // Without its front and its guard.
    let job = place.guarded_first();
    signal(waiter.pid(), libc::SIGSTOP);
    signal(job.file.front.pid, libc::SIGSTOP);
    signal(job.file.guard_is.unwrap().pid, libc::SIGKILL);
    wait_for("status says so", || {
        let output = place.heavy("status").output().unwrap();
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("UNGUARDED")
    });
    signal(job.file.front.pid, libc::SIGCONT);
    running.kill().unwrap();
    running.wait().unwrap();
    signal(waiter.pid(), libc::SIGCONT);
    assert!(waiter.end().status.success());
    assert!(!runs(main));
}
