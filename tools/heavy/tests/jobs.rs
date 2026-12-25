//! What belongs to a job, and when it is stopped.

mod common;

use common::{Place, eat, errors, runs, signal, wait_for};
use std::fs;
use std::time::{Duration, Instant};

/// Starts a program in a session of its own that writes its process ID there. The parents have ended by then.
fn orphan(name: &str, before: &str) -> String {
    format!(
        "perl -MPOSIX -e 'fork and exit; setsid; fork and exit; {before} open F, \">\", \"{name}.new\"; print F \"$$\\n\"; close F; rename \"{name}.new\", \"{name}\"; exec \"sleep\", \"300\"'"
    )
}

const EMPTY: &str = "%ENV = (PATH => \"/bin:/usr/bin\");";
const CLOSED: &str = "POSIX::close($_) for 3..400;";

#[test]
fn a_job_over_its_budget_is_stopped_with_all_that_it_started() {
    let place = Place::new();
    let script = format!("{}; echo $$ > main; {}", orphan("orphan", EMPTY), eat(120));
    let output = place.start(&["--memory", "0.06"], &script).end();
    assert_eq!(output.status.code(), Some(88), "{}", errors(&output));
    let (main, orphan) = (place.pid("main"), place.pid("orphan"));
    assert!(!runs(main) && !runs(orphan));
    let said = errors(&output);
    assert!(said.contains("heavy: stopped the job: it used "), "{said}");
    assert!(said.contains("and had reserved 0.06 GB"), "{said}");
    for text in [&said, &place.log()] {
        // It is still perl if it was stopped at once.
        assert!(text.contains(&format!(" (process {orphan}, ")), "{text}");
        assert!(text.contains("stopped perl (process "), "{text}");
    }
    assert!(place.is_empty());
}

#[test]
fn what_a_command_leaves_behind_is_stopped_and_named() {
    let place = Place::new();
    let script = format!(
        "{}; {}; sleep 0.2; exit 4",
        orphan("plain", ""),
        orphan("empty", EMPTY)
    );
    let start = Instant::now();
    let output = place.start(&[], &script).end();
    assert_eq!(output.status.code(), Some(4), "{}", errors(&output));
    assert!(
        start.elapsed() >= Duration::from_secs(2),
        "it is given a moment"
    );
    for name in ["plain", "empty"] {
        let pid = place.pid(name);
        assert!(!runs(pid), "{name}");
        let line = format!("stopped sleep (process {pid}, ");
        assert!(errors(&output).contains(&line), "{}", errors(&output));
        assert!(place.log().contains(&line), "{}", place.log());
    }
}

#[test]
fn what_ends_by_itself_in_time_is_not_stopped() {
    let place = Place::new();
    let output = place.run(&[], "(sleep 0.7; echo late > late) & exit 0");
    assert_eq!(output.status.code(), Some(0));
    assert!(place.has("late"), "the reservation lasts until then");
    assert_eq!(errors(&output), "");
}

#[test]
fn what_ignores_sigterm_is_killed() {
    let place = Place::new();
    let script = "(trap '' TERM; exec perl -e 'open F, \">\", \"left\"; print F \"$$\\n\"; close F; sleep 300') & sleep 0.3";
    let output = place.start(&[], script).end();
    assert_eq!(output.status.code(), Some(0), "{}", errors(&output));
    assert!(!runs(place.pid("left")));
}

/// It keeps neither the inherited file nor the environment, and its parents end at once. The kernel tells of most of them. They
/// write to nowhere, because one that is missed would otherwise hold the output of the job open.
#[cfg(target_os = "macos")]
#[test]
fn most_that_hide_and_lose_their_parent_at_once_are_found() {
    const ALL: usize = 10;
    let place = Place::new();
    let hide = format!("{EMPTY} {CLOSED}");
    let script: String = (0..ALL)
        .map(|n| orphan(&format!("o{n}"), &hide) + "; ")
        .collect();
    let script = format!("({script}) > /dev/null 2>&1; sleep 0.5");
    let output = place.start(&[], &script).end();
    assert_eq!(output.status.code(), Some(0), "{}", errors(&output));
    let left: Vec<i32> = (0..ALL)
        .map(|n| place.pid(&format!("o{n}")))
        .filter(|pid| runs(*pid))
        .collect();
    left.iter().for_each(|pid| signal(*pid, libc::SIGKILL));
    println!("{} of {ALL} were not found", left.len());
    assert!(
        left.len() < ALL / 2,
        "{} of {ALL} were not found",
        left.len()
    );
}

/// Linux makes the front the parent of all orphans, so none is lost.
#[cfg(target_os = "linux")]
#[test]
fn all_that_hide_and_lose_their_parent_are_found() {
    let place = Place::new();
    let hide = format!("{EMPTY} {CLOSED}");
    let output = place
        .start(&[], &(orphan("hidden", &hide) + "; sleep 0.5"))
        .end();
    assert_eq!(output.status.code(), Some(0), "{}", errors(&output));
    assert!(!runs(place.pid("hidden")));
}

/// Several programs in one process before it starts another, which then loses it.
#[test]
fn a_chain_of_programs_is_followed() {
    let place = Place::new();
    let last = orphan(
        "last",
        &format!("{EMPTY} {CLOSED} select undef, undef, undef, 0.4;"),
    );
    fs::write(
        place.work().join("inner"),
        format!("{last}; exec sleep 300"),
    )
    .unwrap();
    let script = "exec env A=1 env B=2 sh -c 'exec env C=3 sh inner'";
    let running = place.start(&[], script);
    let last = place.pid("last");
    let job = place.guarded();
    wait_for("the guard has it in its file", || {
        let job = place.folder().job(job.file.id).unwrap().unwrap();
        job.known().any(|member| member.id.pid == last)
    });
    signal(job.file.main.unwrap().id.pid, libc::SIGKILL);
    let output = running.end();
    assert!(!runs(last), "{}", errors(&output));
}

#[test]
fn a_bystander_is_never_stopped() {
    let place = Place::new();
    let mut opens_all = std::process::Command::new("perl")
        .arg("-e")
        .arg("while (1) { opendir D, $ARGV[0]; for (readdir D) { open my $h, \"<\", \"$ARGV[0]/$_\"; $h{$_} = $h if $h } closedir D }")
        .arg(place.state())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = i32::try_from(opens_all.id()).unwrap();
    for _ in 0..10 {
        let output = place.start(&["--memory", "0.03"], &eat(80)).end();
        assert_eq!(output.status.code(), Some(88), "{}", errors(&output));
        assert!(runs(pid), "{}", errors(&output));
    }
    opens_all.kill().unwrap();
    opens_all.wait().unwrap();
}

#[test]
fn when_the_machine_is_low_the_job_that_uses_most_goes_first() {
    let place = Place::new();
    let small = place.start(&[], &format!("echo $$ > small; {}", eat(20)));
    let middle = place.start(&[], &format!("echo $$ > middle; {}", eat(70)));
    let large = place.start(&[], &format!("echo $$ > large; {}", eat(110)));
    wait_for("the guards see what they use", || {
        let mut used: Vec<u64> = place
            .jobs()
            .iter()
            .filter_map(|job| Some(job.guard()?.used >> 20))
            .collect();
        used.sort_unstable();
        used.len() == 3 && used[0] >= 20 && used[1] >= 70 && used[2] >= 110
    });
    place.set_memory(5);
    let output = large.end();
    assert_eq!(output.status.code(), Some(89), "{}", errors(&output));
    assert!(
        errors(&output).contains("critically low"),
        "{}",
        errors(&output)
    );
    let at = Instant::now();
    assert!(runs(place.pid("middle")), "one at a time");
    assert_eq!(middle.end().status.code(), Some(89));
    assert!(
        at.elapsed() >= Duration::from_millis(1_000),
        "{:?}",
        at.elapsed()
    );
    std::thread::sleep(Duration::from_secs(4));
    let small_pid = place.pid("small");
    assert!(runs(small_pid), "it uses too little to matter");
    drop(small);
}

#[test]
fn nothing_starts_while_memory_is_short_and_nothing_is_stopped() {
    let place = Place::new();
    let running = place.start(&[], &format!("echo $$ > first; {}", eat(70)));
    let first = place.pid("first");
    place.set_memory(15);
    let waits = place.start(&[], "echo $$ > second");
    std::thread::sleep(Duration::from_secs(3));
    assert!(!place.has("second"), "it would be the next to be stopped");
    assert!(runs(first));
    place.set_memory(50);
    let output = waits.end();
    assert_eq!(output.status.code(), Some(0));
    assert!(
        errors(&output).contains("short of memory"),
        "{}",
        errors(&output)
    );
    drop(running);
}
