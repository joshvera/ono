//! Checks that ask another program, each on a thread of its own, because any of them can hang.

use crate::lock;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

const REX_WITHIN: Duration = Duration::from_secs(5);
const SHOWN_WITHIN: Duration = Duration::from_secs(10);
/// Longer than any check may take. One that lasts longer hangs in a place that has no limit of its own.
const LATE: Duration = Duration::from_secs(30);

/// The results of one check that is repeated.
#[derive(Default)]
pub struct Probe(Mutex<State>);

#[derive(Default)]
struct State {
    results: Vec<bool>,
    /// While one runs, when it will count as failed.
    late_at: Option<Duration>,
    is_late: bool,
}

impl Probe {
    pub fn begin(&self, now: Duration) {
        let mut state = lock(&self.0);
        state.late_at = Some(now + LATE);
        state.is_late = false;
    }

    pub fn end(&self, is_good: bool) {
        let mut state = lock(&self.0);
        state.late_at = None;
        // Then it is counted already.
        if !state.is_late {
            state.results.push(is_good);
        }
    }

    /// Those since the last call. One that hangs is a failure, again after each `every`.
    pub fn results(&self, now: Duration, every: Duration) -> Vec<bool> {
        let mut state = lock(&self.0);
        if state.late_at.is_some_and(|at| now >= at) {
            state.late_at = Some(now + every);
            state.is_late = true;
            state.results.push(false);
        }
        std::mem::take(&mut state.results)
    }
}

/// Whether it ended well in time. It is killed if it did not end.
fn runs_within(command: &mut Command, limit: Duration) -> bool {
    let quiet = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = quiet.spawn() else {
        return false;
    };
    let start = Instant::now();
    let mut pause = Duration::from_millis(5);
    while start.elapsed() < limit {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => thread::sleep(pause),
            Err(_) => break,
        }
        pause = (pause * 2).min(Duration::from_millis(100));
    }
    // Only this child, which has not been waited for, so its ID is still its own.
    if child.kill().is_ok() {
        // It can be stuck in the kernel, so nobody waits for it without a limit.
        thread::sleep(Duration::from_millis(100));
        let _ = child.try_wait();
    }
    false
}

/// Whether Rex's server on this Mac answers, and lets ono type. It is never started by this.
pub fn rex_is_usable(rex: &Path) -> bool {
    let asked = |what: &[&str]| {
        let mut command = Command::new(rex);
        command
            .args(["--autostart=false", "--timeout", "5s"])
            .args(what);
        runs_within(&mut command, REX_WITHIN)
    };
    asked(&["server", "status"]) && asked(&["api", "describe", "com.superlogical.terminal.input"])
}

/// As a notification of macOS. The text is an argument, so it is never read as a script.
pub fn show(text: &str) -> bool {
    let mut command = Command::new("/usr/bin/osascript");
    command.args([
        "-e",
        "on run argv",
        "-e",
        "display notification (item 1 of argv) with title \"host-watch\"",
        "-e",
        "end run",
    ]);
    runs_within(command.arg(text), SHOWN_WITHIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn a_program_that_hangs_is_a_failure_and_is_killed() {
        let start = Instant::now();
        assert!(!runs_within(
            &mut sh("exec sleep 60"),
            Duration::from_millis(200)
        ));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(runs_within(&mut sh("exit 0"), Duration::from_secs(5)));
        assert!(!runs_within(&mut sh("exit 3"), Duration::from_secs(5)));
        assert!(!rex_is_usable(Path::new("/nowhere/rex")));
    }

    #[test]
    fn a_check_that_never_ends_fails_once_a_minute() {
        let (probe, every) = (Probe::default(), Duration::from_secs(60));
        let at = |seconds| probe.results(Duration::from_secs(seconds), every);
        probe.begin(Duration::ZERO);
        assert!(at(29).is_empty());
        assert_eq!(at(30), [false]);
        assert!(at(89).is_empty());
        assert_eq!(at(90), [false]);
        // It ends after all, and is not counted again.
        probe.end(true);
        assert!(at(91).is_empty());
        probe.begin(Duration::from_secs(100));
        probe.end(true);
        assert_eq!(at(101), [true]);
    }
}
