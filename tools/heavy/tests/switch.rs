//! How another queue is replaced, with a small one that stands in for it. Both never run a job at the same time.
//! The steps are those of the README, with its commands.

mod common;

use common::{Place, Running, errors, runs, signal, wait_for};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

/// One job at a time, by a folder that only one can make. Its jobs run within the same turn when they call it again.
const OLDER: &str = r#"#!/bin/sh
[ "${1-}" = --status ] && exec echo "status of the older queue"
[ -n "${HEAVY_JOB-}" ] && exec "$@"
here=$(dirname "$0")
until mkdir "$here/turn" 2> /dev/null; do echo > "$here/waits"; sleep 0.05; done
HEAVY_JOB=older "$@"
code=$?
rmdir "$here/turn"
exit $code
"#;

struct Scripts {
    place: Place,
    folder: PathBuf,
}

impl Scripts {
    fn new() -> Scripts {
        let place = Place::new();
        let folder = place.work().join("bin");
        fs::create_dir(&folder).unwrap();
        let scripts = Scripts { place, folder };
        scripts.replace(OLDER);
        // What is on the PATH uses the queue of this test.
        let (heavy, state) = (env!("CARGO_BIN_EXE_heavy"), scripts.place.state());
        let state = state.display();
        let text =
            format!("#!/bin/sh\nword=$1; shift\nexec {heavy} $word --state {state} \"$@\"\n");
        scripts.put("heavy", &text);
        scripts
    }

    fn put(&self, name: &str, text: &str) {
        let new = self.folder.join(format!("{name}.new"));
        fs::write(&new, text).unwrap();
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(new, self.folder.join(name)).unwrap();
    }

    /// At once, so whoever calls it sees the one or the other.
    fn replace(&self, text: &str) {
        self.put("heavy.sh", text);
    }

    fn call(&self, script: &str) -> Command {
        let mut command = Command::new(self.folder.join("heavy.sh"));
        let path = std::env::var("PATH").unwrap();
        command.args(["sh", "-c", script]);
        command.env("PATH", format!("{}:{path}", self.folder.display()));
        command.env("CALL", self.folder.join("heavy.sh"));
        for name in ["HEAVY_JOB", "HEAVY_GB", "HEAVY_CPUS"] {
            command.env_remove(name);
        }
        command.current_dir(self.place.work()).stdin(Stdio::null());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    }

    fn start(&self, script: &str) -> Running {
        self.call(script).spawn().unwrap().into()
    }

    /// Runs this in the folder of the scripts, as somebody who follows the README.
    fn step(&self, line: &str) {
        let mut shell = Command::new("sh");
        shell.args(["-ec", line]).current_dir(&self.folder);
        shell.env("SWITCH", concat!(env!("CARGO_MANIFEST_DIR"), "/switch"));
        let output = shell.output().unwrap();
        assert!(output.status.success(), "{line}: {}", errors(&output));
    }

    fn drain(&self) {
        self.step("ln heavy.sh older-heavy.sh");
        self.step("install -m 755 \"$SWITCH/drain.sh\" new && mv new heavy.sh");
    }

    fn close(&self) {
        self.step("ln older-heavy.sh closed-heavy.sh");
        self.step("install -m 755 \"$SWITCH/drain.sh\" new && mv new older-heavy.sh");
    }

    fn switch(&self) {
        self.step("install -m 755 \"$SWITCH/heavy.sh\" new && mv new heavy.sh");
    }

    /// Who has the script open that is being drained. It has another name once its queue is closed.
    fn older_shells(&self, name: &str) -> Vec<i32> {
        let mut lsof = Command::new("lsof");
        lsof.arg("-t").arg(self.folder.join(name));
        let found = String::from_utf8(lsof.output().unwrap().stdout).unwrap();
        found.lines().map(|pid| pid.parse().unwrap()).collect()
    }

    /// A call that has come to wait for the switch.
    fn start_waiter(&self, script: &str) -> Running {
        let mut waiter = self.start(script);
        self.wait_until_it_waits(&mut waiter);
        waiter
    }

    fn wait_until_it_waits(&self, waiter: &mut Running) {
        wait_for("it waits for the switch", || {
            assert!(!waiter.has_ended(), "it does not wait");
            waits_for_the_switch(waiter.pid())
        });
    }

    fn done(&self) -> String {
        fs::read_to_string(self.place.work().join("done")).unwrap_or_default()
    }
}

/// By what a list of processes shows.
fn waits_for_the_switch(pid: i32) -> bool {
    let mut ps = Command::new("ps");
    ps.args(["-ww", "-o", "command=", "-p", &pid.to_string()]);
    let output = ps.output().unwrap();
    String::from_utf8_lossy(&output.stdout).starts_with("/bin/sh -c : heavy-waits-for-the-switch")
}

/// Longer than a waiter takes to look twice.
fn let_it_look() {
    thread::sleep(Duration::from_millis(3500));
}

#[test]
fn an_older_queue_runs_empty_before_this_one_starts() {
    let scripts = Scripts::new();
    let place = &scripts.place;
    // It still has a step to do that calls the script again.
    let running = scripts.start("echo $$ > running; until test -e go; do sleep 0.05; done; $CALL sh -c 'echo inner >> done'");
    place.pid("running");
    // This one has been called before the drain, and has not got its turn yet.
    let waiting = scripts.start("echo waited >> done");
    wait_for("it waits", || scripts.folder.join("waits").exists());
    scripts.drain();
    let status = Command::new(scripts.folder.join("heavy.sh"))
        .arg("--status")
        .output()
        .unwrap();
    assert_eq!(status.stdout, b"status of the older queue\n");

    let mut late = scripts.call("cat; echo \"$HEAVY_JOB|$1|$2\"; echo late >> done; exit 7");
    late.args(["sh", "two  words\nand a line", ""]);
    let mut late = late.stdin(Stdio::piped()).spawn().unwrap();
    late.stdin
        .take()
        .unwrap()
        .write_all(b"its input\n")
        .unwrap();
    let mut late = Running::from(late);
    scripts.wait_until_it_waits(&mut late);
    // Whoever switches can tell it from what is left of the older queue.
    let older = scripts.older_shells("older-heavy.sh");
    assert!(older.contains(&running.pid()) && older.contains(&waiting.pid()));
    assert!(!older.contains(&late.pid()), "{older:?}");

    fs::write(place.work().join("go"), "").unwrap();
    for child in [running, waiting] {
        let output = child.end();
        assert!(output.status.success(), "{}", errors(&output));
    }
    scripts.close();
    wait_for("nothing is left of the older queue", || {
        scripts.older_shells("closed-heavy.sh").is_empty()
    });
    // The same script once more, as a new file, is not the switch.
    scripts.step("install -m 755 \"$SWITCH/drain.sh\" new && mv new heavy.sh");
    let_it_look();
    assert_eq!(scripts.done(), "inner\nwaited\n");
    assert!(waits_for_the_switch(late.pid()));
    assert!(place.is_empty(), "nothing went to the new one");

    scripts.switch();
    let output = late.end();
    let why = errors(&output);
    assert_eq!(output.status.code(), Some(7), "{why}");
    assert_eq!(why.matches("is being replaced").count(), 1, "{why}");
    let told = String::from_utf8(output.stdout).unwrap();
    let told = told.strip_prefix("its input\n").unwrap();
    let (job, arguments) = told.split_once('|').unwrap();
    assert!(!job.is_empty() && job != "older", "{told}");
    assert_eq!(arguments, "two  words\nand a line|\n");
    assert_eq!(scripts.done(), "inner\nwaited\nlate\n");

    let mut command = scripts.call("echo $HEAVY_JOB $JOBS; $CALL sh -c 'exit 6'");
    let output = command.env("HEAVY_GB", "0.3").output().unwrap();
    assert_eq!(output.status.code(), Some(6), "{}", errors(&output));
    let told = String::from_utf8(output.stdout).unwrap();
    assert!(
        told.ends_with(" 1\n") && !told.starts_with("older"),
        "{told}"
    );
    assert!(place.log().contains("of 0.30 GB"), "{}", place.log());
}

#[test]
fn the_way_back_is_the_same() {
    let scripts = Scripts::new();
    let place = &scripts.place;
    scripts.drain();
    scripts.close();
    scripts.switch();
    let running = scripts.start("echo $$ > running; until test -e go; do sleep 0.05; done; $CALL sh -c 'echo inner >> done'");
    place.pid("running");
    // Now this one is the older.
    scripts.step("mv closed-heavy.sh before-heavy.sh");
    scripts.step("ln heavy.sh new && mv new older-heavy.sh");
    scripts.step("install -m 755 \"$SWITCH/drain.sh\" new && mv new heavy.sh");
    let late = scripts.start_waiter("echo $HEAVY_JOB >> done");
    fs::write(place.work().join("go"), "").unwrap();
    let output = running.end();
    assert!(output.status.success(), "{}", errors(&output));
    scripts.close();
    wait_for("nothing is left of this one", || {
        place.is_empty() && scripts.older_shells("closed-heavy.sh").is_empty()
    });
    let_it_look();
    assert_eq!(scripts.done(), "inner\n");
    scripts.step("mv before-heavy.sh heavy.sh");
    let output = late.end();
    assert!(output.status.success(), "{}", errors(&output));
    assert_eq!(scripts.done(), "inner\nolder\n");
    assert!(place.is_empty());
}

#[test]
fn a_drain_that_is_given_up_sends_its_waiters_to_the_older_queue() {
    let scripts = Scripts::new();
    scripts.drain();
    let late = scripts.start_waiter("echo $HEAVY_JOB >> done");
    scripts.step("ln older-heavy.sh new && mv new heavy.sh");
    let output = late.end();
    assert!(output.status.success(), "{}", errors(&output));
    assert_eq!(scripts.done(), "older\n");
}

/// A process that an older job has left behind can call at any time, also after the last look.
#[test]
fn a_closed_queue_takes_no_call_from_inside_its_jobs() {
    let scripts = Scripts::new();
    scripts.drain();
    let start = |script: &str| {
        let mut command = scripts.call(script);
        let child = command.env("HEAVY_JOB", "of-a-job-that-has-ended").spawn();
        let mut waiter = Running::from(child.unwrap());
        scripts.wait_until_it_waits(&mut waiter);
        waiter
    };
    scripts.close();
    let first = start("echo first >> done");
    let status = Command::new(scripts.folder.join("older-heavy.sh"))
        .arg("--status")
        .output()
        .unwrap();
    assert_eq!(status.stdout, b"status of the older queue\n");
    let_it_look();
    assert_eq!(scripts.done(), "");
    // Something was left, so it is opened again.
    scripts.step("mv closed-heavy.sh older-heavy.sh");
    let output = first.end();
    assert!(output.status.success(), "{}", errors(&output));
    assert_eq!(scripts.done(), "first\n");

    scripts.close();
    let second = start("echo $HEAVY_JOB > mark; echo second >> done");
    scripts.switch();
    let output = second.end();
    assert!(output.status.success(), "{}", errors(&output));
    assert_eq!(scripts.done(), "first\nsecond\n");
    let mark = fs::read_to_string(scripts.place.work().join("mark")).unwrap();
    assert_ne!(mark, "of-a-job-that-has-ended\n", "the new queue ran it");
}

/// Sent to it alone, not to all that the terminal runs.
#[test]
fn a_waiter_that_is_interrupted_ends_so_and_never_runs() {
    let scripts = Scripts::new();
    scripts.drain();
    let sent = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT];
    let waiters = sent.map(|number| (number, scripts.start_waiter("echo ran >> done")));
    for (number, waiter) in &waiters {
        signal(waiter.pid(), *number);
    }
    for (number, waiter) in waiters {
        let pid = waiter.pid();
        let status = waiter.end().status;
        if number == libc::SIGQUIT {
            // Without a crash report.
            assert_eq!(status.code(), Some(128 + number));
        } else {
            assert_eq!(status.signal(), Some(number), "{status}");
        }
        assert!(!runs(pid));
    }
    scripts.switch();
    let_it_look();
    assert_eq!(scripts.done(), "");
}

#[test]
fn a_waiter_takes_no_script_that_is_not_whole() {
    let scripts = Scripts::new();
    scripts.drain();
    let script = scripts.folder.join("heavy.sh");
    let late = scripts.start_waiter("echo ran >> done");
    fs::remove_file(&script).unwrap();
    let_it_look();
    assert!(waits_for_the_switch(late.pid()), "it is gone for a while");
    fs::write(&script, "").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let_it_look();
    assert!(waits_for_the_switch(late.pid()), "it is empty");
    // Somebody writes into it. Each part of it would run, and do nothing.
    for part in 0..12 {
        let text = "#!/bin/sh\n".to_owned() + &"# more\n".repeat(part);
        fs::write(&script, text).unwrap();
        thread::sleep(Duration::from_millis(300));
        assert!(waits_for_the_switch(late.pid()), "it still changes");
    }
    fs::write(&script, include_str!("../switch/heavy.sh")).unwrap();
    let not_for_running = fs::Permissions::from_mode(0o644);
    fs::set_permissions(&script, not_for_running).unwrap();
    let_it_look();
    assert!(waits_for_the_switch(late.pid()), "nobody can run it");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let output = late.end();
    assert!(output.status.success(), "{}", errors(&output));
    assert_eq!(scripts.done(), "ran\n");
}

#[test]
fn a_waiter_gives_up_if_the_script_stays_away() {
    let scripts = Scripts::new();
    // Its minute is to pass faster.
    scripts.put("sleep", "#!/bin/sh\nexec /bin/sleep 0.05\n");
    scripts.drain();
    let late = scripts.start_waiter("echo ran >> done");
    fs::remove_file(scripts.folder.join("heavy.sh")).unwrap();
    let output = late.end();
    let why = errors(&output);
    assert_eq!(output.status.code(), Some(86), "{why}");
    assert!(why.contains("was not run"), "{why}");
    assert_eq!(scripts.done(), "");
}

/// Without a folder in its name, a shell would look for the new script on the PATH.
#[test]
fn a_waiter_finds_the_script_that_was_called_by_its_name_alone() {
    let scripts = Scripts::new();
    scripts.drain();
    let mut command = Command::new("sh");
    command.args(["heavy.sh", "printf", "%s", "it ran"]);
    let path = std::env::var("PATH").unwrap();
    command.env("PATH", format!("{path}:{}/none", scripts.folder.display()));
    command.current_dir(&scripts.folder).env_remove("HEAVY_JOB");
    command.stdin(Stdio::null()).stdout(Stdio::piped());
    let mut late = Running::from(command.stderr(Stdio::piped()).spawn().unwrap());
    scripts.wait_until_it_waits(&mut late);
    scripts.step("ln older-heavy.sh new && mv new heavy.sh");
    let output = late.end();
    assert_eq!(output.stdout, b"it ran", "{}", errors(&output));
}

/// As a program that was not started from a shell has it.
#[test]
fn a_caller_with_a_short_path_finds_it_where_cargo_installs() {
    let scripts = Scripts::new();
    scripts.replace(include_str!("../switch/heavy.sh"));
    let home = scripts.place.work().join("home of somebody");
    let run = || {
        let mut command = Command::new(scripts.folder.join("heavy.sh"));
        command.env_clear().env("PATH", "/usr/bin:/bin");
        command.env("HOME", &home).args(["sh", "-c", "echo $PATH"]);
        command.output().unwrap()
    };
    fs::create_dir_all(home.join(".cargo/bin")).unwrap();
    fs::rename(scripts.folder.join("heavy"), home.join(".cargo/bin/heavy")).unwrap();
    let output = run();
    assert!(output.status.success(), "{}", errors(&output));
    assert_eq!(output.stdout, b"/usr/bin:/bin\n", "the job gets the same");
}

#[test]
fn the_script_passes_everything_on() {
    let scripts = Scripts::new();
    scripts.replace(include_str!("../switch/heavy.sh"));
    let run = |arguments: &[&str]| {
        let mut command = Command::new(scripts.folder.join("heavy.sh"));
        let path = std::env::var("PATH").unwrap();
        command.env("PATH", format!("{}:{path}", scripts.folder.display()));
        command.env_remove("HEAVY_GB").env_remove("HEAVY_CPUS");
        command.args(arguments).output().unwrap()
    };
    let output = run(&["printf", "%s|", "a b", "", "--status"]);
    assert_eq!(output.stdout, b"a b||--status|", "{}", errors(&output));
    let status = run(&["--status"]);
    assert!(
        status.stdout.starts_with(b"reserved: 0 GB"),
        "{}",
        errors(&status)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&run(&["--status", "--json"]).stdout).unwrap();
    assert_eq!(json["memory_of_machine"], "normal");
    assert_eq!(run(&[]).status.code(), Some(87));
}
