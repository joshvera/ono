//! Why a turn failed (RFD 0008, section 2). The failure itself never waits for it.
mod common;
use common::*;
use ono_harnesses::{Moment, event::*};
use ono_rex::*;
use onod::{delivery::Conversation, names::Names, process::ProcessIdentity};
use serde_json::{Value, json};
use std::{fs, io::Write, path::PathBuf};

/// In seconds since 1970, and when a limit ends.
const NOW: u64 = 1_798_130_528;
const RESET: u64 = NOW + 7_980;

fn host(harness: Harness) -> Host {
    let mut h = Host::new(harness);
    converse(&mut h);
    h.report(Status::Idle);
    h
}

fn converse(h: &mut Host) {
    h.time.0 = NOW * 1000;
    let transcript = transcript(h);
    h.log
        .converse(
            "s",
            Conversation {
                id: "c".into(),
                transcript: Some(transcript),
            },
            &Moment::Start,
            false,
        )
        .unwrap();
}

fn transcript(h: &Host) -> PathBuf {
    h.dir.0.join("transcript.jsonl")
}

fn write(h: &Host, line: Value) {
    let mut file = fs::OpenOptions::new();
    let mut file = file.create(true).append(true).open(transcript(h)).unwrap();
    writeln!(file, "{line}").unwrap();
}

/// What Claude Code writes when it takes a prompt, and when the turn fails.
fn prompt(h: &mut Host, id: &str) {
    h.log.prompted("s", id).unwrap();
    write(h, json!({"type": "user", "promptId": id}));
}
fn write_limit(h: &Host) {
    write(
        h,
        json!({
            "type": "assistant", "isApiErrorMessage": true, "apiError": "usage_limit_reached",
            "quotaLimits": {"resetsAt": RESET},
        }),
    );
}

fn limit() -> FailureCause {
    FailureCause::UsageLimit {
        resets_at: ResetsAt::new(RESET, NOW),
    }
}

/// The outcome of each turn with its cause, and each cause that came later.
fn told(h: &Host) -> Vec<(Option<Outcome>, Option<FailureCause>)> {
    let events = h.s().events().iter();
    events
        .filter_map(|e| match e.event {
            Lifecycle::TurnEnded { outcome, cause, .. } => Some((Some(outcome), cause)),
            Lifecycle::FailureExplained { cause, .. } => Some((None, Some(cause))),
            _ => None,
        })
        .collect()
}
const FAILED: (Option<Outcome>, Option<FailureCause>) = (Some(Outcome::Errored), None);

/// Long enough for every further look at the transcript.
fn wait(h: &mut Host) {
    for _ in 0..100 {
        h.tick(100);
    }
}

#[test]
fn a_cause_that_is_known_by_then_goes_with_the_failure() {
    let mut h = host(Harness::Claude);
    prompt(&mut h, "p1");
    h.report(Status::Working);
    write_limit(&h);
    h.report(Status::Error);
    let expected = [(Some(Outcome::Errored), Some(limit()))];
    assert_eq!(told(&h), expected);
    wait(&mut h);
    assert_eq!(told(&h), expected);
}

#[test]
fn a_turn_that_ends_one_at_rest_beside_a_shell_has_the_cause_of_its_own_prompt() {
    for status_first in [true, false] {
        let mut h = host(Harness::Claude);
        prompt(&mut h, "p1");
        h.report(Status::Working);
        h.report(Status::Resting);
        // Its hook finds the turn before still open.
        if status_first {
            h.queue(RecordId::Main, Status::Working);
        }
        prompt(&mut h, "p2");
        h.hook("a person's");
        if !status_first {
            h.report(Status::Working);
        }
        write_limit(&h);
        h.report(Status::Error);
        let expected = [
            (Some(Outcome::Completed), None),
            (Some(Outcome::Errored), Some(limit())),
        ];
        assert_eq!(told(&h), expected);
    }
}

#[test]
fn a_prompt_without_an_id_does_not_get_the_cause_of_the_turn_at_rest() {
    let mut h = host(Harness::Claude);
    prompt(&mut h, "p1");
    h.report(Status::Working);
    write_limit(&h);
    h.report(Status::Resting);
    h.log.unprompted("s", None).unwrap();
    h.hook("a person's");
    h.report(Status::Working);
    h.report(Status::Error);
    wait(&mut h);
    assert_eq!(told(&h), [(Some(Outcome::Completed), None), FAILED]);
}

#[test]
fn a_failure_is_out_at_once_and_its_cause_follows() {
    for (steps, delay) in [(1, 50), (2, 200), (3, 1_000), (4, 5_000)] {
        let mut h = host(Harness::Claude);
        prompt(&mut h, "p1");
        h.report(Status::Working);
        let turn = h.s().turn().unwrap().to_owned();
        h.report(Status::Error);
        assert_eq!(told(&h), [FAILED]);
        // Each look before this one finds nothing.
        let mut passed = 0;
        for at in [50, 200, 1_000, 5_000].into_iter().take(steps - 1) {
            h.tick(at - passed);
            passed = at;
        }
        write_limit(&h);
        h.tick(delay - passed - 1);
        assert_eq!(told(&h), [FAILED], "not before {delay} ms");
        h.tick(1);
        assert_eq!(told(&h), [FAILED, (None, Some(limit()))], "{delay} ms");
        let last = h.s().events().back().unwrap();
        assert_eq!(
            last.event,
            Lifecycle::FailureExplained {
                turn,
                cause: limit()
            }
        );
        // It is told once, whatever the transcript still says.
        wait(&mut h);
        assert_eq!(told(&h).len(), 2);
    }
}

#[test]
fn a_transcript_without_the_line_holds_up_nothing() {
    type Spoil = fn(&Host);
    let spoils: [Spoil; 4] = [
        |_| {},
        |h| fs::remove_file(transcript(h)).unwrap(),
        |h| {
            fs::remove_file(transcript(h)).unwrap();
            fs::create_dir(transcript(h)).unwrap();
        },
        |h| {
            // Reading it would wait for a writer.
            fs::remove_file(transcript(h)).unwrap();
            let made = std::process::Command::new("mkfifo")
                .arg(transcript(h))
                .status();
            assert!(made.unwrap().success());
        },
    ];
    for spoil in spoils {
        let mut h = host(Harness::Claude);
        prompt(&mut h, "p1");
        h.report(Status::Working);
        spoil(&h);
        h.report(Status::Error);
        assert_eq!(told(&h), [FAILED]);
        assert!(h.s().gate_open());
        wait(&mut h);
        assert_eq!(told(&h), [FAILED]);
    }
}

#[test]
fn nobody_looks_for_a_cause_after_five_seconds() {
    let mut h = host(Harness::Claude);
    prompt(&mut h, "p1");
    h.report(Status::Working);
    h.report(Status::Error);
    wait(&mut h);
    write_limit(&h);
    wait(&mut h);
    assert_eq!(told(&h), [FAILED]);
}

#[test]
fn no_later_turn_gets_the_cause() {
    let mut h = host(Harness::Claude);
    prompt(&mut h, "p1");
    h.report(Status::Working);
    h.report(Status::Error);
    write_limit(&h);
    prompt(&mut h, "p2");
    h.report(Status::Working);
    wait(&mut h);
    assert_eq!(told(&h), [FAILED]);
    h.report(Status::Error);
    wait(&mut h);
    assert_eq!(told(&h), [FAILED, FAILED]);
}

#[test]
fn a_session_that_has_ended_gets_no_cause() {
    let mut h = host(Harness::Claude);
    prompt(&mut h, "p1");
    h.report(Status::Working);
    h.report(Status::Error);
    write_limit(&h);
    h.log.leave("s").unwrap();
    wait(&mut h);
    assert_eq!(told(&h), [FAILED]);
}

#[test]
fn a_restart_leaves_the_failure_without_a_cause() {
    for (harness, by_hook) in [(Harness::Claude, false), (Harness::Agy, true)] {
        let mut h = host(harness);
        prompt(&mut h, "p1");
        h.report(Status::Working);
        h.report(Status::Error);
        let mut h = h.reopen();
        h.read();
        write_limit(&h);
        if by_hook {
            h.log.stopped("s", Some(limit())).unwrap();
        }
        wait(&mut h);
        assert_eq!(told(&h), [FAILED], "{harness:?}");
        h.report(Status::Working);
        h.report(Status::Error);
        wait(&mut h);
        assert_eq!(told(&h), [FAILED, FAILED], "{harness:?}");
    }
}

/// Before the prompt's turn or in it, and of several prompts the last.
#[test]
fn the_prompt_hook_names_the_turn_whoever_wrote_the_prompt() {
    let fails = |h: &mut Host| {
        write_limit(h);
        h.report(Status::Error);
        told(h).pop().unwrap().1
    };
    let mut h = host(Harness::Claude);
    prompt(&mut h, "p1");
    h.report(Status::Working);
    assert_eq!(fails(&mut h), Some(limit()), "a hook before the turn");

    h.report(Status::Working);
    prompt(&mut h, "p2");
    assert_eq!(fails(&mut h), Some(limit()), "a hook in the turn");

    prompt(&mut h, "p3");
    h.report(Status::Working);
    prompt(&mut h, "p4");
    assert_eq!(fails(&mut h), Some(limit()), "two prompts");

    // Nothing says whose error it is.
    h.report(Status::Working);
    assert_eq!(fails(&mut h), None, "no hook");
    wait(&mut h);
    assert_eq!(told(&h).len(), 4);

    // The launch prompt, with a turn that is over before anybody has seen it begin.
    let mut h = host(Harness::Claude);
    prompt(&mut h, "p1");
    h.log.gap("s").unwrap();
    write_limit(&h);
    h.queue(RecordId::Main, Status::Error);
    h.read();
    assert_eq!(told(&h), [(Some(Outcome::Errored), Some(limit()))]);
}

/// Nobody saw the turn of the first prompt begin. The next one has no prompt with an ID,
/// as when a background job starts it.
#[test]
fn a_turn_without_a_prompt_does_not_get_the_cause_of_the_one_before() {
    let mut h = host(Harness::Claude);
    prompt(&mut h, "p1");
    write_limit(&h);
    h.log.gap("s").unwrap();
    h.queue(RecordId::Main, Status::Idle);
    h.read();
    assert_eq!(told(&h), [(Some(Outcome::Unknown), None)]);
    h.report(Status::Working);
    h.report(Status::Error);
    wait(&mut h);
    assert_eq!(told(&h), [(Some(Outcome::Unknown), None), FAILED]);
}

/// Nobody acknowledges its events, so this one would stay on file, and an onod from before
/// it does not start with one there.
#[test]
fn a_late_cause_of_an_agent_that_nobody_adopted_is_not_kept() {
    for is_adopted in [false, true] {
        let agent = ProcessIdentity::of(std::process::id()).unwrap();
        let mut h = Host::with_agent(Harness::Pi, Some(agent));
        h.tab.reporter = Some(agent.pid);
        h.report(Status::Idle);
        if is_adopted {
            h.log.adopt("s", Names::adopted(None, None)).unwrap();
        }
        h.report(Status::Working);
        h.report(Status::Error);
        h.log.stopped("s", Some(limit())).unwrap();
        let late = (None, Some(limit()));
        let expected = if is_adopted {
            vec![FAILED, late]
        } else {
            vec![FAILED]
        };
        assert_eq!(told(&h), expected);
    }
}

#[test]
fn an_adopted_agent_does_not_bring_along_an_earlier_prompt() {
    let agent = ProcessIdentity::of(std::process::id()).unwrap();
    let mut h = Host::with_agent(Harness::Claude, Some(agent));
    h.tab.reporter = Some(agent.pid);
    converse(&mut h);
    h.report(Status::Idle);
    prompt(&mut h, "p1");
    write_limit(&h);
    h.log.adopt("s", Names::adopted(None, None)).unwrap();
    h.report(Status::Working);
    h.report(Status::Error);
    wait(&mut h);
    assert_eq!(told(&h), [FAILED]);
}

#[test]
fn a_hook_can_say_it_before_the_status_or_after() {
    for harness in [Harness::Agy, Harness::Pi] {
        let mut h = host(harness);
        h.report(Status::Working);
        h.log.stopped("s", Some(limit())).unwrap();
        h.report(Status::Error);
        let first = (Some(Outcome::Errored), Some(limit()));
        assert_eq!(told(&h), [first]);

        h.report(Status::Working);
        h.report(Status::Error);
        assert_eq!(told(&h), [first, FAILED]);
        h.log.stopped("s", Some(FailureCause::Auth)).unwrap();
        let late = (None, Some(FailureCause::Auth));
        assert_eq!(told(&h), [first, FAILED, late]);
        // A second one is no news, whatever it says.
        h.log.stopped("s", Some(limit())).unwrap();
        assert_eq!(told(&h), [first, FAILED, late]);
    }
}

#[test]
fn a_cause_is_dropped_if_the_turn_does_not_fail() {
    for (end, outcome) in [
        (Status::Done, Outcome::Completed),
        (Status::Idle, Outcome::Interrupted),
    ] {
        let mut h = host(Harness::Pi);
        h.report(Status::Working);
        h.log.stopped("s", Some(limit())).unwrap();
        h.report(end);
        // Nor does it wait for the next one.
        h.log.stopped("s", Some(limit())).unwrap();
        h.report(Status::Working);
        h.report(Status::Error);
        assert_eq!(told(&h), [(Some(outcome), None), FAILED]);
    }
    // agy stops, and goes on by itself.
    let mut h = host(Harness::Agy);
    h.report(Status::Working);
    h.log.stopped("s", Some(limit())).unwrap();
    h.log.stopped("s", None).unwrap();
    h.report(Status::Error);
    assert_eq!(told(&h), [FAILED]);
}

/// A turn could have come and gone unseen, and a hook does not say which one it means.
#[test]
fn a_hook_after_a_gap_explains_nothing() {
    let mut h = host(Harness::Agy);
    h.report(Status::Working);
    h.report(Status::Error);
    h.log.change("s", Change::Hidden, &h.time).unwrap();
    h.log.stopped("s", Some(limit())).unwrap();
    assert_eq!(told(&h), [FAILED]);
}

#[test]
fn a_hook_while_the_tab_is_out_of_sight_counts_for_no_turn() {
    for is_before in [false, true] {
        let mut h = host(Harness::Agy);
        h.report(Status::Working);
        if is_before {
            h.log.stopped("s", Some(limit())).unwrap();
        }
        h.log.change("s", Change::Hidden, &h.time).unwrap();
        if !is_before {
            h.log.stopped("s", Some(limit())).unwrap();
        }
        h.queue(RecordId::Main, Status::Error);
        h.read();
        assert_eq!(told(&h), [FAILED]);
    }
}

/// The hooks of agy and Pi do not name a turn, and the status can be behind them.
#[test]
fn a_hook_after_the_next_prompt_does_not_explain_the_turn_before() {
    let mut h = host(Harness::Agy);
    h.report(Status::Working);
    h.report(Status::Error);
    h.log.begins("s").unwrap();
    h.log.stopped("s", Some(limit())).unwrap();
    h.report(Status::Working);
    h.report(Status::Error);
    assert_eq!(told(&h), [FAILED, FAILED]);
}

#[test]
fn a_time_that_onods_clock_does_not_believe_is_left_out() {
    let mut h = host(Harness::Claude);
    h.time.0 = RESET * 1000;
    prompt(&mut h, "p1");
    h.report(Status::Working);
    write_limit(&h);
    h.report(Status::Error);
    let cause = FailureCause::UsageLimit { resets_at: None };
    assert_eq!(told(&h), [(Some(Outcome::Errored), Some(cause))]);
}
