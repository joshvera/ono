//! How another queue is replaced, with a small one that stands in for it. Both never run a job at the same time.
//! The person who does it calls the real `switch.sh`, which looks for real processes and the real `heavy`.

mod common;

use common::{Place, Running, errors, runs, signal, until, wait_for};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

/// Stands in for the script of the older queue. Its program is a process of its own, as in a real one.
const OLDER: &str = "#!/bin/sh\nexec /bin/sh \"$(dirname \"$0\")/heavy.py\" \"$@\"\n";

/// One job at a time, by a folder that only one can make. It is as strict as a real one: `--status` is a question only if it stands
/// alone, and is a command with anything after it. A call from inside a job is a part of it only while the command of that job runs.
/// While something that the command left behind is looked after (here: while the file `stays` is there), such a call is refused, and
/// later it is a new job. If its program is killed, a job goes on, and only the queue itself still knows of it.
const OLDER_PROGRAM: &str = r##"
here=$(dirname "$0")
say() { echo "heavy.sh: $*" >&2; }
is_there() { kill -0 "$(cat "$here/turn/$1" 2> /dev/null)" 2> /dev/null; }
if [ $# = 0 ]; then say "no command"; exit 86; fi
if [ $# = 1 ] && [ "$1" = --status ]; then
  if ! is_there program && ! is_there command; then echo "reserved: 0 of 4 GB, 0 of 1 jobs"; exit; fi
  echo "reserved: 4 of 4 GB, 1 of 1 jobs"
  if is_there program; then echo "#1 $(cat "$here/turn/state")"; else echo "#1 UNGUARDED"; fi
  exit
fi
if [ -n "${HEAVY_JOB-}" ] && [ "$HEAVY_JOB" = "$(cat "$here/turn/mark" 2> /dev/null)" ]; then
  if [ "$(cat "$here/turn/state")" = running ] && is_there program; then exec "$@"; fi
  say "not started: the job this was called from has ended"
  exit 86
fi
until mkdir "$here/turn" 2> /dev/null; do echo > "$here/waits"; sleep 0.05; done
echo $$ > "$here/turn/program"
echo running > "$here/turn/state"
HEAVY_JOB="older:$$"
export HEAVY_JOB
echo "$HEAVY_JOB" > "$here/turn/mark"
"$@" <&0 &
echo $! > "$here/turn/command"
wait $!
code=$?
if [ -e "$here/stays" ]; then
  echo leftover > "$here/turn/state"
  (
    sh -c 'echo $PPID' > "$here/turn/program"
    while [ -e "$here/stays" ]; do sleep 0.05; done
    rm -r "$here/turn"
  ) > /dev/null 2>&1 &
else
  rm -r "$here/turn"
fi
exit $code
"##;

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
        scripts.put("heavy.py", OLDER_PROGRAM);
        // What is on the PATH uses the queue of this test.
        let (heavy, state) = (env!("CARGO_BIN_EXE_heavy"), scripts.place.state());
        let state = state.display();
        let text =
            format!("#!/bin/sh\nword=$1; shift\nexec {heavy} $word --state {state} \"$@\"\n");
        scripts.put("heavy", &text);
        fs::create_dir(scripts.folder.join("of-the-person")).unwrap();
        // Real queues, and other tests, can run on this machine.
        let pgrep = format!(
            r#"#!/bin/sh
found=$(/usr/bin/pgrep "$@") || exit
code=1
for pid in $found; do
  case $(ps -ww -o command= -p "$pid") in *"{}/"*) echo "$pid" && code=0 ;; esac
done
exit $code
"#,
            scripts.place.work().parent().unwrap().display()
        );
        scripts.for_the_person("pgrep", &pgrep);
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

    /// What the person who makes the switch has first on the PATH.
    fn for_the_person(&self, name: &str, text: &str) {
        self.put(&format!("of-the-person/{name}"), text);
    }

    fn person(&self, word: &str) -> Command {
        let mut command = Command::new(concat!(env!("CARGO_MANIFEST_DIR"), "/switch/switch.sh"));
        command.arg(word).arg(&self.folder);
        let (folder, path) = (self.folder.display(), std::env::var("PATH").unwrap());
        command.env("PATH", format!("{folder}/of-the-person:{folder}:{path}"));
        command.stdin(Stdio::null());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    }

    /// The exit code, and what it says.
    fn try_to(&self, word: &str) -> (i32, String) {
        let output = self.person(word).output().unwrap();
        assert!(!self.has("heavy-switching"), "{}", errors(&output));
        (output.status.code().unwrap(), errors(&output))
    }

    #[track_caller]
    fn does(&self, word: &str) {
        let (code, why) = self.try_to(word);
        assert_eq!(code, 0, "{word}: {why}");
    }

    /// Tries it until nothing of the queue in use is left. The end of a job takes a moment.
    fn finish(&self) {
        until("the switch is made", || {
            let (code, why) = self.try_to("finish");
            assert!(code == 0 || code == 3, "{code}: {why}");
            (code == 0).then_some(())
        });
    }

    /// Somebody who has closed the queue in use, and does not come to look yet.
    fn start_to_finish(&self) -> Running {
        self.for_the_person(
            "lsof",
            "#!/bin/sh\necho > closed\nwhile test -e closed; do sleep 0.05; done\nPATH=${PATH#*:}\nexec lsof \"$@\"\n",
        );
        let person = Running::from(self.person("finish").spawn().unwrap());
        wait_for("it is closed", || self.has("closed"));
        person
    }

    fn let_it_go_on(&self) {
        fs::remove_file(self.folder.join("of-the-person/lsof")).unwrap();
        fs::remove_file(self.folder.join("closed")).unwrap();
    }

    fn has(&self, name: &str) -> bool {
        self.folder.join(name).exists()
    }

    fn older_says(&self) -> String {
        let mut command = Command::new(self.folder.join("before-heavy.sh"));
        if !self.has("before-heavy.sh") {
            command = Command::new(self.folder.join("older-heavy.sh"));
        }
        String::from_utf8(command.arg("--status").output().unwrap().stdout).unwrap()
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
    wait_for("it waits", || scripts.has("waits"));
    scripts.does("drain");
    let status = Command::new(scripts.folder.join("heavy.sh"))
        .arg("--status")
        .output()
        .unwrap();
    let told = String::from_utf8(status.stdout).unwrap();
    assert!(told.ends_with("\n#1 running\n"), "{told}");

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
    // Whoever switches is told what is left of the older queue, and nothing has changed.
    let (code, why) = scripts.try_to("finish");
    assert_eq!(code, 3, "{why}");
    let names = |pid: i32| {
        why.lines()
            .any(|line| line.trim_start().starts_with(&format!("{pid} ")))
    };
    assert!(names(running.pid()) && names(waiting.pid()), "{why}");
    assert!(!names(late.pid()), "{why}");

    fs::write(place.work().join("go"), "").unwrap();
    for child in [running, waiting] {
        let output = child.end();
        assert!(output.status.success(), "{}", errors(&output));
    }
    // The same script once more, as a new file, is not the switch.
    scripts.replace(include_str!("../switch/drain.sh"));
    let_it_look();
    assert_eq!(scripts.done(), "inner\nwaited\n");
    assert!(waits_for_the_switch(late.pid()));
    assert!(place.is_empty(), "nothing went to the new one");

    scripts.finish();
    let output = late.end();
    let why = errors(&output);
    assert_eq!(output.status.code(), Some(7), "{why}");
    assert_eq!(why.matches("is being replaced").count(), 1, "{why}");
    let told = String::from_utf8(output.stdout).unwrap();
    let told = told.strip_prefix("its input\n").unwrap();
    let (job, arguments) = told.split_once('|').unwrap();
    assert!(!job.is_empty() && !job.starts_with("older"), "{told}");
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
    scripts.does("drain");
    scripts.finish();
    let running = scripts.start("echo $$ > running; until test -e go; do sleep 0.05; done; $CALL sh -c 'echo inner >> done'");
    place.pid("running");
    // Now this one is the older.
    scripts.does("drain");
    let late = scripts.start_waiter("echo $HEAVY_JOB >> done");
    // By the name of the real program.
    let (code, why) = scripts.try_to("finish");
    assert_eq!(code, 3, "{why}");
    let front = format!("{} ", running.pid());
    assert!(
        why.contains("programs of the queue run") && why.contains(&front),
        "{why}"
    );
    fs::write(place.work().join("go"), "").unwrap();
    let output = running.end();
    assert!(output.status.success(), "{}", errors(&output));
    let_it_look();
    assert_eq!(scripts.done(), "inner\n");
    scripts.finish();
    let output = late.end();
    assert!(output.status.success(), "{}", errors(&output));
    assert!(
        scripts.done().starts_with("inner\nolder:"),
        "{}",
        scripts.done()
    );
    assert!(place.is_empty());
}

#[test]
fn a_drain_that_is_given_up_sends_its_waiters_to_the_older_queue() {
    let scripts = Scripts::new();
    scripts.does("drain");
    let late = scripts.start_waiter("echo $HEAVY_JOB >> done");
    scripts.does("give-up");
    let output = late.end();
    assert!(output.status.success(), "{}", errors(&output));
    assert!(scripts.done().starts_with("older:"), "{}", scripts.done());
}

/// Each step finds the files that all before it have left.
#[test]
fn it_can_be_given_up_and_repeated_as_often_as_one_likes() {
    let scripts = Scripts::new();
    let runs_in = |queue: &str| {
        let output = scripts.call("echo $HEAVY_JOB").output().unwrap();
        let told = String::from_utf8(output.stdout).unwrap();
        assert_eq!(told.starts_with("older:"), queue == "older", "{told}");
    };
    for _ in 0..2 {
        for (from, to) in [("older", "heavy"), ("heavy", "older")] {
            scripts.does("drain");
            scripts.does("give-up");
            runs_in(from);
            scripts.does("drain");
            scripts.finish();
            runs_in(to);
        }
    }
}

/// A process that an older job has left behind can call at any time, also after the last look.
#[test]
fn a_closed_queue_takes_no_call_from_inside_its_jobs() {
    let scripts = Scripts::new();
    scripts.does("drain");
    let start = |script: &str| {
        let mut command = scripts.call(script);
        let child = command.env("HEAVY_JOB", "of-a-job-that-has-ended").spawn();
        let mut waiter = Running::from(child.unwrap());
        scripts.wait_until_it_waits(&mut waiter);
        waiter
    };
    let person = scripts.start_to_finish();
    let first = start("echo first >> done");
    let_it_look();
    assert_eq!(scripts.done(), "");
    // It is opened again, because the person does not go on.
    signal(person.pid(), libc::SIGTERM);
    scripts.let_it_go_on();
    assert_eq!(person.end().status.code(), Some(143));
    let output = first.end();
    assert!(output.status.success(), "{}", errors(&output));
    assert_eq!(scripts.done(), "first\n");

    wait_for("the job is gone", || {
        scripts.older_says().starts_with("reserved: 0 ")
    });
    let person = scripts.start_to_finish();
    let second = start("echo $HEAVY_JOB > mark; echo second >> done");
    scripts.let_it_go_on();
    let output = person.end();
    assert_eq!(output.status.code(), Some(0), "{}", errors(&output));
    let output = second.end();
    assert!(output.status.success(), "{}", errors(&output));
    assert_eq!(scripts.done(), "first\nsecond\n");
    let mark = fs::read_to_string(scripts.place.work().join("mark")).unwrap();
    assert!(
        !mark.starts_with("older") && mark != "of-a-job-that-has-ended\n",
        "{mark}"
    );
}

/// The older queue takes the longer one for a command, and would start a job after the last look.
#[test]
fn a_question_with_more_words_never_gets_to_the_older_queue() {
    let scripts = Scripts::new();
    // What the older queue would run.
    scripts.put("--status", "#!/bin/sh\necho \"$HEAVY_JOB\" >> done\n");
    let ask = |words: &[&str]| {
        let mut command = scripts.call("");
        command = {
            let mut asks = Command::new(command.get_program());
            asks.args(words).current_dir(scripts.place.work());
            for (name, value) in command.get_envs() {
                match value {
                    Some(value) => asks.env(name, value),
                    None => asks.env_remove(name),
                };
            }
            asks
        };
        command.stdin(Stdio::null()).stdout(Stdio::piped());
        let mut waiter = Running::from(command.stderr(Stdio::piped()).spawn().unwrap());
        scripts.wait_until_it_waits(&mut waiter);
        waiter
    };
    scripts.does("drain");
    let early = ask(&["--status", "--json"]);
    let person = scripts.start_to_finish();
    let late = ask(&["--status", "--json"]);
    // It gets its answer as soon as it is open again.
    let short = ask(&["--status"]);
    let_it_look();
    assert!(waits_for_the_switch(early.pid()) && waits_for_the_switch(late.pid()));
    signal(person.pid(), libc::SIGTERM);
    scripts.let_it_go_on();
    person.end();
    assert!(short.end().stdout.starts_with(b"reserved: 0 of "));
    assert_eq!(scripts.done(), "", "it ran as a job of the older queue");
    scripts.finish();
    for waiter in [early, late] {
        let output = waiter.end();
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(json["memory_of_machine"], "normal", "{}", errors(&output));
    }
    assert_eq!(scripts.done(), "");
}

/// None of these is seen by more than one of the looks.
#[test]
fn whatever_is_left_of_the_older_queue_holds_up_the_switch() {
    let scripts = Scripts::new();
    let work = scripts.place.work();
    let holds_up = |what: &str| {
        let (code, why) = scripts.try_to("finish");
        assert!(code == 3 && why.contains(what), "{code}: {why}");
        assert!(!why.contains("switch.sh finish"), "it names itself: {why}");
        assert!(!scripts.has("closed-heavy.sh"), "it is open again");
    };

    // A shell that has the script open and has not asked yet.
    let wait = format!(
        "\nuntil test -e {}/go; do sleep 0.05; done\n",
        work.display()
    );
    let slow = OLDER.replacen('\n', &wait, 1);
    scripts.replace(&slow);
    let shell = scripts.start("echo it asked >> done");
    wait_for("it has the script open", || {
        let mut lsof = Command::new("lsof");
        lsof.arg("-t").arg(scripts.folder.join("heavy.sh"));
        !lsof.output().unwrap().stdout.is_empty()
    });
    scripts.does("drain");
    holds_up("have the script of the queue open");
    fs::write(work.join("go"), "").unwrap();
    assert!(shell.end().status.success());
    assert_eq!(scripts.done(), "it asked\n");

    // What the command of a job has left behind.
    scripts.does("give-up");
    fs::write(scripts.folder.join("stays"), "").unwrap();
    assert!(scripts.start("true").end().status.success());
    scripts.does("drain");
    holds_up("programs of the queue run");
    fs::remove_file(scripts.folder.join("stays")).unwrap();
    wait_for("it is gone", || {
        scripts.older_says().starts_with("reserved: 0 ")
    });

    // A job whose program was killed. Only the queue itself knows of it.
    scripts.does("give-up");
    let program = scripts.start("echo $$ > job; until test -e over; do sleep 0.05; done");
    let job = scripts.place.pid("job");
    // Whoever waits for its output waits for the job.
    drop(program);
    scripts.does("drain");
    holds_up("UNGUARDED");
    fs::write(work.join("over"), "").unwrap();
    wait_for("the job ends", || !runs(job));
    scripts.finish();
}

/// As an agent whose task tells of it.
#[test]
fn a_program_that_only_names_the_older_queue_does_not_hold_up_the_switch() {
    let scripts = Scripts::new();
    scripts.does("drain");
    let about = format!("look at {}/heavy.py", scripts.folder.display());
    let mut agent = Command::new("sh");
    agent.args([
        "-c",
        "echo > ready; sleep 60; true",
        "agent",
        "--task",
        &about,
    ]);
    let _agent = Running::from(agent.current_dir(&scripts.folder).spawn().unwrap());
    wait_for("it runs", || scripts.has("ready"));
    scripts.finish();
}

#[test]
fn a_switch_that_was_killed_goes_on_with_the_next_call() {
    for word in ["finish", "give-up"] {
        let scripts = Scripts::new();
        scripts.does("drain");
        let person = scripts.start_to_finish();
        // Two at once could open and switch at the same time.
        let another = scripts.person(word).output().unwrap();
        assert_eq!(another.status.code(), Some(2), "{}", errors(&another));
        assert!(errors(&another).contains("another switch.sh"));
        // Kills it.
        drop(person);
        scripts.let_it_go_on();
        assert!(scripts.has("closed-heavy.sh"));
        // As it says.
        fs::remove_dir(scripts.folder.join("heavy-switching")).unwrap();
        if word == "finish" {
            // A doubt opens it again, also if another call has closed it.
            scripts.for_the_person("heavy", "#!/bin/sh\nexit 86\n");
            let (code, why) = scripts.try_to("finish");
            assert_eq!(code, 2, "{why}");
            assert!(!scripts.has("closed-heavy.sh"), "it stays closed");
            fs::remove_file(scripts.folder.join("of-the-person/heavy")).unwrap();
        }
        scripts.does(word);
        let output = scripts.call("echo $HEAVY_JOB").output().unwrap();
        let is_older = output.stdout.starts_with(b"older:");
        assert_eq!(is_older, word == "give-up", "{}", errors(&output));
        assert!(!scripts.has("closed-heavy.sh"));
    }
}

#[test]
fn the_switch_stops_at_the_first_doubt() {
    let scripts = Scripts::new();
    let stops = |word: &str, why: &str| {
        let (code, told) = scripts.try_to(word);
        assert!(code == 2 && told.contains(why), "{word}: {code}, {told}");
        assert!(!scripts.has("closed-heavy.sh"), "{word}");
    };
    stops("finish", "do not wait");
    stops("give-up", "do not wait");
    stops("turn", "usage");
    // By a name without spaces, which not every caller has to use.
    let real = scripts.place.work().join("the bin");
    fs::rename(&scripts.folder, &real).unwrap();
    symlink(&real, &scripts.folder).unwrap();
    stops("drain", "without spaces");
    fs::remove_file(&scripts.folder).unwrap();
    fs::rename(&real, &scripts.folder).unwrap();
    scripts.for_the_person("heavy", "#!/bin/sh\nexit 86\n");
    stops("drain", "heavy does not work");
    fs::remove_file(scripts.folder.join("of-the-person/heavy")).unwrap();
    scripts.replace("#!/bin/sh\nexec something else\n");
    stops("drain", "not clear which queue");
    scripts.replace(OLDER);

    scripts.does("drain");
    stops("drain", "wait already");
    // They find nothing, but do not work.
    scripts.for_the_person("lsof", "#!/bin/sh\nexit 1\n");
    stops("finish", "lsof does not work");
    fs::remove_file(scripts.folder.join("of-the-person/lsof")).unwrap();
    let pgrep = scripts.folder.join("of-the-person/pgrep");
    let real = fs::read_to_string(&pgrep).unwrap();
    scripts.for_the_person("pgrep", "#!/bin/sh\nexit 3\n");
    stops("finish", "pgrep does not work");
    scripts.for_the_person("pgrep", &real);
    scripts.put("heavy.py", "exit 86\n");
    stops("finish", "does not say what runs");
    scripts.put("heavy.py", "echo something else\n");
    assert_eq!(scripts.try_to("finish").0, 3);
    scripts.put("heavy.py", OLDER_PROGRAM);
    scripts.finish();

    fs::remove_file(scripts.folder.join("before-heavy.sh")).unwrap();
    stops("drain", "before-heavy.sh is not");
    fs::remove_file(scripts.folder.join("heavy.sh")).unwrap();
    stops("give-up", "older-heavy.sh is not the script of a queue");
}

/// The usual shell of a Mac takes a `#` for an argument when somebody types it.
#[test]
fn the_commands_of_the_readme_can_be_pasted() {
    let scripts = Scripts::new();
    let readme = include_str!("../README.md");
    let (_, section) = readme
        .split_once("\n## Take over from an older queue\n")
        .unwrap();
    let section = section.split("\n## ").next().unwrap();
    let blocks = section.split("```").skip(1).step_by(2);
    let lines: Vec<_> = blocks
        .flat_map(|block| block.lines().skip(1))
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let words = |line: &str| line.split_whitespace().nth(1).unwrap().to_owned();
    let steps: Vec<_> = lines.iter().map(|line| words(line)).collect();
    assert_eq!(steps, ["drain", "finish", "give-up"], "{lines:?}");
    let paste = |line: &str| {
        let line = line.replace("FOLDER", &scripts.folder.display().to_string());
        let has_zsh = std::path::Path::new("/bin/zsh").exists();
        let mut shell = Command::new(if has_zsh { "/bin/zsh" } else { "sh" });
        shell.args(if has_zsh { ["-f", "-i"] } else { ["-i", "-s"] });
        let of_the_person = scripts.person("");
        let path = of_the_person.get_envs().find(|(name, _)| *name == "PATH");
        shell.env("PATH", path.unwrap().1.unwrap());
        shell.current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
        shell.stdin(Stdio::piped()).stdout(Stdio::piped());
        // With a terminal, zsh would read from that and not from here.
        unsafe {
            shell.pre_exec(|| match libc::setsid() {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        let mut shell = shell.stderr(Stdio::piped()).spawn().unwrap();
        let mut input = shell.stdin.take().unwrap();
        input
            .write_all(format!("{line}\nexit $?\n").as_bytes())
            .unwrap();
        drop(input);
        let output = Running::from(shell).end();
        assert!(output.status.success(), "{line}: {}", errors(&output));
    };
    paste(lines[0]);
    paste(lines[2]);
    paste(lines[0]);
    paste(lines[1]);
    let output = scripts.call("echo $HEAVY_JOB").output().unwrap();
    assert!(!output.stdout.starts_with(b"older"), "{}", errors(&output));
}

/// Sent to it alone, not to all that the terminal runs.
#[test]
fn a_waiter_that_is_interrupted_ends_so_and_never_runs() {
    let scripts = Scripts::new();
    scripts.does("drain");
    let sent = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT];
    let waiters = sent.map(|number| (number, scripts.start_waiter("echo ran >> done")));
    for (_, waiter) in &waiters {
        // Once it sleeps, it knows what to do with them.
        wait_for("it sleeps", || {
            let pid = waiter.pid().to_string();
            let found = Command::new("pgrep").args(["-P", &pid]).output();
            found.unwrap().status.success()
        });
    }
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
    scripts.finish();
    let_it_look();
    assert_eq!(scripts.done(), "");
}

#[test]
fn a_waiter_takes_no_script_that_is_not_whole() {
    let scripts = Scripts::new();
    scripts.does("drain");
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
    scripts.does("drain");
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
    scripts.does("drain");
    let mut command = Command::new("sh");
    command.args(["heavy.sh", "printf", "%s", "it ran"]);
    let path = std::env::var("PATH").unwrap();
    command.env("PATH", format!("{path}:{}/none", scripts.folder.display()));
    command.current_dir(&scripts.folder).env_remove("HEAVY_JOB");
    command.stdin(Stdio::null()).stdout(Stdio::piped());
    let mut late = Running::from(command.stderr(Stdio::piped()).spawn().unwrap());
    scripts.wait_until_it_waits(&mut late);
    scripts.does("give-up");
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
fn a_folder_with_the_name_of_heavy_is_not_heavy() {
    let scripts = Scripts::new();
    scripts.replace(include_str!("../switch/heavy.sh"));
    fs::remove_file(scripts.folder.join("heavy")).unwrap();
    // Nobody has this name, so it finds no real one in the home of the account.
    scripts.put("id", "#!/bin/sh\necho nobody-has-this-name\n");
    let home = scripts.place.work().join("home");
    fs::create_dir_all(home.join(".cargo/bin/heavy")).unwrap();
    let mut command = Command::new(scripts.folder.join("heavy.sh"));
    command.env_clear().env("HOME", &home).arg("true");
    let path = format!("{}:/usr/bin:/bin", scripts.folder.display());
    let output = command.env("PATH", path).output().unwrap();
    assert_eq!(output.status.code(), Some(86), "{}", errors(&output));
    assert!(errors(&output).contains("heavy is not installed"));
}

#[test]
fn the_job_gets_the_variables_of_its_caller() {
    let scripts = Scripts::new();
    scripts.replace(include_str!("../switch/heavy.sh"));
    let mut command = scripts.call("echo $home $heavy");
    command.env("home", "a house").env("heavy", "a weight");
    let output = command.output().unwrap();
    assert_eq!(output.stdout, b"a house a weight\n", "{}", errors(&output));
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
