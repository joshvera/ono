//! Any part can be killed or halted, and files can be lost. No job runs on without a guard, and no reservation outlives its job.

mod common;

use common::{Ends, Place, Running, eat, errors, runs, signal, until, wait_for};
use heavy::files::Job;
use heavy::system::Mark;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::time::{Duration, Instant};

const JOB: &str = "(trap '' TERM; exec sleep 300) & echo $! > helper; echo $$ > main; wait";

fn guard(job: &Job) -> i32 {
    job.file.guard_is.unwrap().pid
}

/// With a command and a helper that it started.
fn start(place: &Place) -> (Running, Job) {
    let running = place.start(&[], JOB);
    place.pid("main");
    let helper = place.pid("helper");
    let id = place.guarded().file.id;
    let job = until("the guard knows the helper", || {
        let job = place.folder().job(id).unwrap()?;
        let knows = job.known().any(|member| member.id.pid == helper);
        knows.then_some(job)
    });
    (running, job)
}

fn is_gone(place: &Place) -> bool {
    !runs(place.pid("main")) && !runs(place.pid("helper"))
}

/// Another job on the same machine, whose guard looks after the others.
fn another(place: &Place) -> Running {
    let running = place.start(&[], "echo $$ > another; sleep 300");
    place.pid("another");
    running
}

fn only_the_other_is_left(place: &Place) -> bool {
    let jobs = place.jobs();
    jobs.len() == 1 && jobs[0].file.command.concat().contains("another")
}

#[test]
fn a_killed_front_ends_the_job() {
    let place = Place::new();
    let (running, job) = start(&place);
    signal(running.pid(), libc::SIGKILL);
    wait_for("the guard stops the job", || is_gone(&place));
    wait_for("and ends", || !runs(guard(&job)));
    wait_for("nothing is reserved", || {
        !place.jobs().iter().any(Job::is_running)
    });
    assert!(
        place.log().contains("its front was killed"),
        "{}",
        place.log()
    );
    let next = place.run(&["--memory", "0.6"], "true");
    assert!(next.status.success(), "{}", errors(&next));
    assert!(place.is_empty(), "the next one removes the files");
}

#[test]
fn a_killed_guard_is_replaced() {
    let place = Place::new();
    let (running, job) = start(&place);
    std::thread::sleep(Duration::from_secs(2));
    signal(guard(&job), libc::SIGKILL);
    let next = until("another guard looks", || {
        let job = place.folder().job(job.file.id).unwrap()?;
        (job.file.guard == 2 && job.guard().is_some()).then_some(job)
    });
    let helper = place.pid("helper");
    assert!(
        next.guard()
            .unwrap()
            .known
            .iter()
            .any(|member| member.id.pid == helper)
    );
    assert!(!is_gone(&place));
    signal(place.pid("main"), libc::SIGTERM);
    let output = running.end();
    assert_eq!(
        output.status.signal(),
        Some(libc::SIGTERM),
        "{}",
        errors(&output)
    );
    assert!(is_gone(&place) && place.is_empty());
}

#[test]
fn a_halted_guard_is_replaced() {
    let place = Place::new();
    let (running, job) = start(&place);
    signal(guard(&job), libc::SIGSTOP);
    wait_for("another guard looks", || {
        let job = place.folder().job(job.file.id).unwrap().unwrap();
        job.file.guard == 2 && job.guard().is_some()
    });
    assert!(!runs(guard(&job)));
    drop(running);
    wait_for("the new one stops the job", || is_gone(&place));
}

#[test]
fn another_job_ends_one_whose_front_and_guard_were_killed() {
    let place = Place::new();
    let (running, job) = start(&place);
    let _other = another(&place);
    signal(running.pid(), libc::SIGSTOP);
    signal(guard(&job), libc::SIGKILL);
    signal(running.pid(), libc::SIGKILL);
    wait_for("the job is stopped", || is_gone(&place));
    wait_for("and released", || only_the_other_is_left(&place));
    assert!(place.log().contains("it had no guard"), "{}", place.log());
}

#[test]
fn another_job_ends_one_whose_front_is_halted_and_whose_guard_was_killed() {
    let place = Place::new();
    let (running, job) = start(&place);
    let _other = another(&place);
    signal(running.pid(), libc::SIGSTOP);
    signal(guard(&job), libc::SIGKILL);
    wait_for("the job is stopped", || is_gone(&place));
    wait_for("and released", || only_the_other_is_left(&place));
    assert_eq!(running.end().status.signal(), Some(libc::SIGKILL));
}

#[test]
fn a_waiter_ends_a_job_whose_front_was_killed_and_whose_guard_is_halted() {
    let place = Place::new();
    let (running, job) = start(&place);
    signal(guard(&job), libc::SIGSTOP);
    signal(running.pid(), libc::SIGKILL);
    let next = place.start(&["--memory", "0.6"], "true").end();
    assert!(next.status.success(), "{}", errors(&next));
    assert!(is_gone(&place) && !runs(guard(&job)) && place.is_empty());
}

#[test]
fn a_front_whose_guards_all_fail_stops_the_job_itself() {
    let place = Place::new();
    let (mut running, job) = start(&place);
    let mut last = guard(&job);
    signal(last, libc::SIGKILL);
    wait_for("the front gives up", || {
        let now = place.folder().job(job.file.id).unwrap();
        let now = now
            .and_then(|job| job.file.guard_is)
            .map_or(last, |guard| guard.pid);
        if now != last {
            // It may just have been replaced.
            unsafe { libc::kill(now, libc::SIGKILL) };
            last = now;
        }
        running.has_ended()
    });
    let output = running.end();
    assert_eq!(output.status.code(), Some(86), "{}", errors(&output));
    assert!(
        errors(&output).contains("no guard could be kept running"),
        "{}",
        errors(&output)
    );
    let line = format!("stopped sleep (process {}, ", place.pid("helper"));
    assert!(errors(&output).contains(&line), "{}", errors(&output));
    assert!(place.log().contains(&line), "{}", place.log());
    assert!(is_gone(&place) && place.is_empty());
}

#[test]
fn a_pause_of_the_whole_machine_changes_nothing() {
    let place = Place::new();
    let (running, job) = start(&place);
    let other = another(&place);
    let parts: Vec<i32> = place
        .jobs()
        .iter()
        .flat_map(|job| [job.file.front.pid, guard(job)])
        .collect();
    parts.iter().for_each(|pid| signal(*pid, libc::SIGSTOP));
    std::thread::sleep(Duration::from_secs(7));
    // Those that watch go on before those that they watch.
    for pid in parts {
        signal(pid, libc::SIGCONT);
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(1));
    let after = place.folder().job(job.file.id).unwrap().unwrap();
    assert_eq!(after.file.guard, 1, "the guard was not late");
    assert!(!is_gone(&place));
    drop((running, other));
}

#[test]
fn a_job_whose_files_are_deleted_is_stopped() {
    let place = Place::new();
    let (running, _) = start(&place);
    fs::remove_dir_all(place.state()).unwrap();
    let output = running.end();
    assert_eq!(output.status.code(), Some(86), "{}", errors(&output));
    assert_eq!(
        errors(&output),
        "heavy: its files are gone, so its job was stopped\n"
    );
    assert!(is_gone(&place));
    assert!(!place.state().exists(), "nobody writes them again");
}

#[test]
fn a_job_whose_files_are_deleted_is_stopped_also_if_its_guard_is_halted() {
    let place = Place::new();
    let (running, job) = start(&place);
    let mut all: Vec<_> = job.known().map(|member| member.id).collect();
    all.extend(job.file.guard_is);
    let _ends = Ends(all);
    signal(guard(&job), libc::SIGSTOP);
    fs::remove_dir_all(place.state()).unwrap();
    let output = running.end();
    assert_eq!(output.status.code(), Some(86), "{}", errors(&output));
    assert!(is_gone(&place) && !runs(guard(&job)));
}

fn allow_writes(place: &Place, may_write: bool) {
    let mode = if may_write { 0o700 } else { 0o500 };
    fs::set_permissions(place.state(), fs::Permissions::from_mode(mode)).unwrap();
}

/// As with a full disk: no guard can show that it looks, but all of them do.
#[test]
fn a_folder_that_cannot_be_written_for_a_while_stops_no_job() {
    let place = Place::new();
    let (mut running, job) = start(&place);
    let mut other = another(&place);
    let guards = || -> Vec<i32> { place.jobs().iter().map(guard).collect() };
    let before = guards();
    allow_writes(&place, false);
    // Longer than a front waits for its guard, and than others wait for both.
    std::thread::sleep(Duration::from_secs(8));
    allow_writes(&place, true);
    assert!(!running.has_ended() && !other.has_ended());
    std::thread::sleep(Duration::from_secs(1));
    assert!(!is_gone(&place) && runs(place.pid("another")));
    assert_eq!(guards(), before, "no guard was replaced");
    signal(place.pid("main"), libc::SIGTERM);
    let output = running.end();
    assert_eq!(output.status.signal(), Some(libc::SIGTERM));
    assert!(is_gone(&place) && only_the_other_is_left(&place));
    drop(job);
}

/// No other guard can be started then, and no job runs on without one.
#[test]
fn a_job_that_loses_its_guard_while_the_folder_cannot_be_written_is_stopped() {
    let place = Place::new();
    let (running, job) = start(&place);
    allow_writes(&place, false);
    signal(guard(&job), libc::SIGKILL);
    let output = running.end();
    allow_writes(&place, true);
    assert_eq!(output.status.code(), Some(86), "{}", errors(&output));
    assert!(is_gone(&place));
}

#[test]
fn a_guard_that_cannot_write_still_stops_its_job() {
    let place = Place::new();
    let script = format!(
        "echo $$ > main; until test -e go; do sleep 0.05; done; {}",
        eat(120)
    );
    let running = place.start(&["--memory", "0.06"], &script);
    let main = place.pid("main");
    let guard = guard(&place.guarded());
    fs::set_permissions(place.state(), fs::Permissions::from_mode(0o500)).unwrap();
    fs::write(place.work().join("go"), "").unwrap();
    let output = running.end();
    assert_eq!(output.status.code(), Some(86), "{}", errors(&output));
    wait_for("the job is stopped", || !runs(main) && !runs(guard));
    let refused = place.run(&[], "touch ran");
    assert_eq!(refused.status.code(), Some(86));
    assert!(!place.has("ran"), "nothing runs outside the queue");
    fs::set_permissions(place.state(), fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn a_lost_counter_gives_no_number_twice() {
    let place = Place::new();
    assert!(place.run(&[], "true").status.success());
    let (running, job) = start(&place);
    assert_eq!(job.file.id, 2);
    fs::remove_file(place.state().join("counter")).unwrap();
    let _other = another(&place);
    let ids: Vec<u64> = place.jobs().iter().map(|job| job.file.id).collect();
    assert_eq!(ids, [2, 3]);
    drop(running);
}

#[test]
fn files_from_before_the_last_start_of_the_machine_count_for_nothing() {
    let place = Place::new();
    let (running, mut job) = start(&place);
    let mut bystander = std::process::Command::new("sleep")
        .arg("300")
        .spawn()
        .unwrap();
    let pid = i32::try_from(bystander.id()).unwrap();
    let found = heavy::system::Real::new().process(pid).unwrap();
    let folder = place.folder();
    // A job of all the memory, whose processes have the IDs of others by now.
    job.file.id = 90;
    job.file.boot = "another".to_owned();
    job.file.need.memory = 600 << 20;
    job.file.main = Some(found.into());
    job.file.mark = Mark {
        word: "old".to_owned(),
        file: None,
    };
    folder.save_job(&job.file).unwrap();
    folder.save_guard(90, &job.guards[0]).unwrap();
    let start = Instant::now();
    let output = place.run(&[], "true");
    assert!(output.status.success(), "{}", errors(&output));
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(!place.state().join("90.job").exists());
    assert!(!place.state().join("90.guard-1").exists());
    assert!(runs(pid) && !is_gone(&place));
    bystander.kill().unwrap();
    bystander.wait().unwrap();
    drop(running);
}
