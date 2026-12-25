//! What the caller sees of `heavy run`: as if it had started the command itself.

mod common;

use common::{Place, errors, runs, signal, wait_for};
use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::Stdio;
use std::{fs, thread};

#[test]
fn streams_arguments_folder_and_exit_code_are_those_of_the_command() {
    let place = Place::new();
    let mut command = place.heavy("run");
    let script = r#"cat; printf '%s|' "$@"; pwd; echo oops >&2; exit 7"#;
    command.args(["--", "sh", "-c", script, "sh", "a b", "", "*", "--memory"]);
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let writer = thread::spawn(move || {
        input.write_all(&vec![b'x'; 300_000]).unwrap();
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let text = String::from_utf8(output.stdout.clone()).unwrap();
    let rest = text.trim_start_matches('x');
    assert_eq!(text.len() - rest.len(), 300_000);
    assert_eq!(
        rest,
        format!("a b||*|--memory|{}\n", place.work().display())
    );
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(errors(&output), "oops\n", "heavy itself has nothing to say");
    assert!(place.is_empty());
}

#[test]
fn a_command_that_cannot_run_ends_as_in_a_shell() {
    let place = Place::new();
    let run = |program: &str| place.heavy("run").arg(program).output().unwrap();
    let missing = run("no-such-program-anywhere");
    assert_eq!(missing.status.code(), Some(127), "{}", errors(&missing));
    assert_eq!(
        errors(&missing),
        "heavy: no-such-program-anywhere: not found\n"
    );
    fs::write(place.work().join("text"), "no program").unwrap();
    let not_a_program = run("./text");
    assert_eq!(
        not_a_program.status.code(),
        Some(126),
        "{}",
        errors(&not_a_program)
    );
    assert_eq!(errors(&not_a_program), "heavy: ./text: cannot be run\n");
    assert!(place.is_empty());
    assert!(!place.log().contains("used at most"), "{}", place.log());
}

#[test]
fn a_signal_that_ended_the_command_ends_heavy() {
    let place = Place::new();
    assert_eq!(place.run(&[], "kill -TERM $$").status.signal(), Some(15));
    assert_eq!(place.run(&[], "kill -KILL $$").status.signal(), Some(9));
    // Where that would write a crash report, only the exit code says it.
    assert_eq!(place.run(&[], "kill -ABRT $$").status.code(), Some(134));
    // Nobody reads what it writes.
    let mut command = place.job(&[], "while echo y; do :; done");
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let status = child.wait().unwrap();
    assert!(!status.success(), "{status}");
}

#[test]
fn signals_are_passed_on() {
    let place = Place::new();
    for (name, number) in [
        ("INT", libc::SIGINT),
        ("TERM", libc::SIGTERM),
        ("HUP", libc::SIGHUP),
        ("QUIT", libc::SIGQUIT),
        ("USR1", libc::SIGUSR1),
        ("USR2", libc::SIGUSR2),
    ] {
        let script = format!(
            "trap 'echo got; exit 5' {name}; echo $$ > {name}; while :; do sleep 0.05; done"
        );
        let running = place.start(&[], &script);
        place.pid(name);
        signal(running.pid(), number);
        let output = running.end();
        assert_eq!(output.status.code(), Some(5), "{name}: {}", errors(&output));
        assert_eq!(output.stdout, b"got\n");
    }
}

#[test]
fn the_job_is_told_what_it_has() {
    let place = Place::new();
    place.set(r#""memory_gb": 64, "cores": 12"#);
    let script = "echo $JOBS $CARGO_BUILD_JOBS $LEAN_NUM_THREADS $SPOCK_MAX_MEMORY";
    let output = place.run(&["--memory", "20", "--cores", "4"], script);
    assert_eq!(output.stdout, b"2 4 4 16G\n");
    let mut command = place.job(&[], script);
    command.env("HEAVY_GB", "50").env("HEAVY_CPUS", "5");
    command.env("JOBS", "3").env("CARGO_BUILD_JOBS", "12");
    let output = command.output().unwrap();
    assert_eq!(output.stdout, b"3 5 5 40G\n");
    let said = errors(&output);
    assert_eq!(
        said,
        "heavy: lowered CARGO_BUILD_JOBS to what the job reserved\n"
    );
}

#[test]
fn a_request_that_makes_no_sense_is_refused() {
    let place = Place::new();
    for options in [
        &["--memory", "much"][..],
        &["--memory", "0"],
        &["--cores", "1.5"],
        &["--cores", "0"],
        &["--wrong"],
        &["--memory", "0.7"],
        &["--cores", "9"],
    ] {
        let output = place.run(options, "touch ran");
        assert_eq!(output.status.code(), Some(87), "{options:?}");
        assert!(errors(&output).starts_with("heavy: "), "{options:?}");
    }
    let nothing = place.heavy("run").output().unwrap();
    assert_eq!(nothing.status.code(), Some(87));
    assert!(!place.has("ran"));
}

/// A shell with a terminal of its own, as a person has it.
struct Shell {
    terminal: fs::File,
    child: std::process::Child,
}

impl Shell {
    fn new(place: &Place) -> Shell {
        use std::os::fd::{FromRawFd, OwnedFd};
        use std::os::unix::process::CommandExt;
        let (mut ours, mut theirs) = (0, 0);
        let null = std::ptr::null_mut();
        let result =
            unsafe { libc::openpty(&mut ours, &mut theirs, null, null.cast(), null.cast()) };
        assert_eq!(result, 0);
        let (ours, theirs) = unsafe { (OwnedFd::from_raw_fd(ours), OwnedFd::from_raw_fd(theirs)) };
        unsafe {
            libc::fcntl(
                std::os::fd::AsRawFd::as_raw_fd(&ours),
                libc::F_SETFD,
                libc::FD_CLOEXEC,
            )
        };
        let mut command = std::process::Command::new("bash");
        command.args(["--norc", "--noprofile", "-i"]);
        command
            .current_dir(place.work())
            .env("PS1", "")
            .env_remove("HEAVY_GB")
            .env_remove("HEAVY_CPUS");
        command.stdin(theirs.try_clone().unwrap());
        command.stdout(theirs.try_clone().unwrap()).stderr(theirs);
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                Ok(())
            });
        }
        let child = command.spawn().unwrap();
        let terminal = fs::File::from(ours);
        // Nothing may wait for its output to be read.
        let mut output = terminal.try_clone().unwrap();
        thread::spawn(move || {
            let mut bytes = [0; 4096];
            while output.read(&mut bytes).is_ok_and(|count| count > 0) {}
        });
        Shell { terminal, child }
    }

    fn enter(&mut self, text: &str) {
        self.terminal.write_all(text.as_bytes()).unwrap();
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn is_halted(pid: i32) -> bool {
    processes::about(pid).is_some_and(|about| about.is_halted)
}

#[test]
fn ctrl_c_in_a_terminal_reaches_the_command_once() {
    let place = Place::new();
    let mut shell = Shell::new(&place);
    let (heavy, state) = (env!("CARGO_BIN_EXE_heavy"), place.state());
    // A shell would take two that come in a row for one.
    fs::write(
        place.work().join("script"),
        "$SIG{INT} = sub { open my $file, '>>', 'caught'; print $file \"x\\n\" };
        open my $file, '>', 'main'; print $file \"$$\\n\"; close $file;
        sleep 1 until -e 'caught'; select undef, undef, undef, 0.2 for 1..5; exit 3",
    )
    .unwrap();
    // The last command needs the terminal's input.
    shell.enter(&format!(
        "{heavy} run --state {} perl script; echo $? > code\n",
        state.display()
    ));
    let main = place.pid("main");
    shell.enter("\x03");
    assert_eq!(place.pid("code"), 3);
    assert_eq!(
        fs::read_to_string(place.work().join("caught")).unwrap(),
        "x\n"
    );
    assert!(!runs(main));
    assert!(place.is_empty());
}

/// The terminal sends it to the front alone, because the command waits for its guard and is not there yet.
#[test]
fn ctrl_c_before_the_command_is_there_reaches_it() {
    let place = Place::new();
    let mut shell = Shell::new(&place);
    let (heavy, state) = (env!("CARGO_BIN_EXE_heavy"), place.state());
    shell.enter(&format!(
        "{heavy} run --state {} sleep 300\n",
        state.display()
    ));
    let folder = place.folder();
    // The front waits for a guard that looks, so there is no command yet.
    let guard = loop {
        let jobs = folder.jobs().unwrap();
        if let Some(guard) = jobs.first().and_then(|job| job.file.guard_is) {
            break guard;
        }
    };
    signal(guard.pid, libc::SIGSTOP);
    shell.enter("\x03");
    wait_for("the end", || place.is_empty());
    // On a line of its own, because Ctrl-C ends a whole line.
    shell.enter("echo $? > code\n");
    assert_eq!(place.pid("code"), 130);
}

#[test]
fn ctrl_z_halts_both_and_fg_continues_both() {
    let place = Place::new();
    let mut shell = Shell::new(&place);
    let (heavy, state) = (env!("CARGO_BIN_EXE_heavy"), place.state());
    fs::write(
        place.work().join("script"),
        "echo $$ > main; read line; echo $line > line",
    )
    .unwrap();
    shell.enter(&format!(
        "{heavy} run --state {} sh script\n",
        state.display()
    ));
    let main = place.pid("main");
    let job = place.guarded();
    let front = job.file.front.pid;
    for _ in 0..3 {
        shell.enter("\x1a");
        wait_for("both are halted", || is_halted(main) && is_halted(front));
        // For longer than a guard of a front that is gone would wait.
        thread::sleep(std::time::Duration::from_millis(700));
        assert!(is_halted(main), "nobody stops a halted job");
        shell.enter("fg\n");
        wait_for("both go on", || !is_halted(main) && !is_halted(front));
        thread::sleep(std::time::Duration::from_millis(300));
        assert!(!is_halted(front), "it halted again by itself");
    }
    shell.enter("hello\n");
    wait_for("the terminal's input reaches it", || place.has("line"));
    wait_for("the job ends", || place.is_empty());
    assert_eq!(
        fs::read_to_string(place.work().join("line")).unwrap(),
        "hello\n"
    );
}
