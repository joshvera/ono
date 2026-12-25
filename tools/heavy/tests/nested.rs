//! `heavy` that is called inside a job of `heavy`.

mod common;

use common::{Place, Running, errors, runs, signal, wait_for};
use std::fs;
use std::process::{Command, Stdio};

/// The script knows `heavy run` for the same queue as $HEAVY.
fn job(place: &Place, script: &str) -> Command {
    let mut command = place.job(&["--memory", "0.6"], script);
    let heavy = format!(
        "{} run --state {}",
        env!("CARGO_BIN_EXE_heavy"),
        place.state().display()
    );
    command.env("HEAVY", heavy);
    command
}

fn start(mut command: Command) -> Running {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    Running::from(command.spawn().unwrap())
}

#[test]
fn it_runs_within_the_outer_reservation() {
    let place = Place::new();
    // The outer job has all there is.
    let output = job(&place, "$HEAVY --memory 0.6 sh -c 'echo $JOBS; exit 9'")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9), "{}", errors(&output));
    assert_eq!(output.stdout, b"1\n");
    let output = job(&place, "$HEAVY $HEAVY env -u HEAVY_JOB $HEAVY echo deep")
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"deep\n", "{}", errors(&output));
}

#[test]
fn it_knows_without_the_mark() {
    let place = Place::new();
    // In a session of its own, after its parent has ended, and without the variables.
    let script = "perl -MPOSIX -e 'fork and exit; setsid; select undef, undef, undef, 0.5; exec @ARGV' env -u HEAVY_JOB $HEAVY sh -c 'echo $$ > inner'; until test -e inner; do sleep 0.05; done";
    let output = start(job(&place, script)).end();
    assert_eq!(output.status.code(), Some(0), "{}", errors(&output));
    assert_eq!(
        fs::read_to_string(place.state().join("counter")).unwrap(),
        "1"
    );
}

#[test]
fn it_refuses_under_a_dead_guard() {
    let place = Place::new();
    let script = "echo $$ > main; until test -e go; do sleep 0.05; done; $HEAVY touch ran 2> said; echo $? > code; sleep 300";
    let running = start(job(&place, script));
    place.pid("main");
    let outer = place.guarded();
    signal(running.pid(), libc::SIGSTOP);
    signal(outer.file.guard_is.unwrap().pid, libc::SIGKILL);
    fs::write(place.work().join("go"), "").unwrap();
    assert_eq!(place.pid("code"), 86);
    let said = fs::read_to_string(place.work().join("said")).unwrap();
    assert!(said.contains("has no guard"), "{said}");
    assert!(!place.has("ran"));
    signal(running.pid(), libc::SIGCONT);
    wait_for("another guard looks, and stops the rest after this", || {
        let job = place.folder().job(outer.file.id).unwrap().unwrap();
        job.file.guard == 2 && job.guard().is_some()
    });
}

#[test]
fn it_refuses_once_the_outer_command_has_ended() {
    let place = Place::new();
    let script = "(sleep 0.8; $HEAVY touch ran 2> said; echo $? > code) & exit 0";
    let output = start(job(&place, script)).end();
    assert_eq!(output.status.code(), Some(0), "{}", errors(&output));
    assert_eq!(place.pid("code"), 86);
    let said = fs::read_to_string(place.work().join("said")).unwrap();
    assert!(said.contains("has ended"), "{said}");
    assert!(!place.has("ran"));
}

#[test]
fn a_mark_of_no_living_job_is_ignored() {
    let place = Place::new();
    let mut command = place.job(&[], "echo $HEAVY_JOB");
    let output = command
        .env("HEAVY_JOB", "0123456789abcdef")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", errors(&output));
    assert_ne!(
        output.stdout, b"0123456789abcdef\n",
        "it got one of its own"
    );
    assert!(!runs(
        place.jobs().first().map_or(-1, |job| job.file.front.pid)
    ));
}
