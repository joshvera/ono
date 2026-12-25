//! How another queue is replaced, with a small one that stands in for it. Both never run a job at the same time.

mod common;

use common::{Place, errors, wait_for};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// One job at a time, by a folder that only one can make. Its jobs run within the same turn when they call it again.
const OLDER: &str = r#"#!/bin/sh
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

    fn start(&self, script: &str) -> Child {
        self.call(script).spawn().unwrap()
    }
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
    scripts.put("older-heavy.sh", OLDER);
    scripts.replace(include_str!("../switch/drain.sh"));
    let refused = scripts.call("echo refused >> done").output().unwrap();
    assert_eq!(refused.status.code(), Some(87));
    assert!(
        errors(&refused).contains("is being replaced"),
        "{}",
        errors(&refused)
    );
    fs::write(place.work().join("go"), "").unwrap();
    for child in [running, waiting] {
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{}", errors(&output));
    }
    wait_for("the older queue is empty", || {
        !scripts.folder.join("turn").exists()
    });
    let done = fs::read_to_string(place.work().join("done")).unwrap();
    assert_eq!(done, "inner\nwaited\n");
    assert!(place.is_empty(), "nothing went to the new one");

    scripts.replace(include_str!("../switch/heavy.sh"));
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
