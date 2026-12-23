mod common;
use common::*;
use ono_harnesses::{Moment, event::*};
use ono_rex::*;
use onod::{delivery::Conversation, log::Log};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

fn outcomes(h: &Host) -> Vec<Outcome> {
    h.s()
        .events()
        .iter()
        .filter_map(|e| match e.event {
            Lifecycle::TurnEnded { outcome, .. } => Some(outcome),
            _ => None,
        })
        .collect()
}

#[test]
fn only_one_writer_and_ack_preserves_sequence_and_records() {
    let mut h = Host::new(Harness::Pi);
    assert!(Log::open(&h.dir.0).is_err());
    h.report(Status::Idle);
    h.report(Status::Working);
    let events = h.s().events().clone();
    assert!(!h.log.acknowledge("s", &events[1].id).unwrap());
    assert!(h.log.acknowledge("s", &events[0].id).unwrap());
    assert!(!h.log.acknowledge("s", &events[0].id).unwrap());
    let mut h = h.reopen();
    h.read();
    assert_eq!(h.s().records(), &h.tab.records);
    assert_eq!(h.s().turn(), Some(events[1].id.as_str()));
    assert_eq!(h.s().events().len(), 1);
    h.report(Status::Done);
    assert_eq!(h.s().events().back().unwrap().sequence, 4);
}

#[test]
fn newer_resting_or_missing_main_and_unchanged_idle() {
    for (status, expected) in [
        (Some(Status::Idle), Outcome::Unknown),
        (Some(Status::Done), Outcome::Completed),
        (Some(Status::Error), Outcome::Errored),
        (None, Outcome::Unknown),
    ] {
        let mut h = Host::new(Harness::Claude);
        h.report(Status::Idle);
        let mut h = h.reopen();
        h.read();
        assert!(outcomes(&h).is_empty());
        assert!(h.s().gate_open());
        let mut h = h.reopen();
        if let Some(status) = status.clone() {
            h.queue(RecordId::Main, status)
        } else {
            h.tab.records.clear()
        }
        h.read();
        assert_eq!(outcomes(&h), [expected]);
        assert_eq!(h.s().hold().is_some(), status == Some(Status::Idle));
        assert_eq!(
            h.s().gate_open(),
            matches!(status, Some(Status::Done | Status::Error))
        );
        let end = h
            .s()
            .events()
            .iter()
            .find(|e| matches!(e.event, Lifecycle::TurnEnded { .. }))
            .unwrap();
        assert!(matches!(&end.event,Lifecycle::TurnEnded{turn,..} if turn==&end.id));
    }
}
#[test]
fn newer_working_or_blocked_retires_old_id_and_publishes_once() {
    for status in [Status::Working, Status::Blocked { kind: "ask".into() }] {
        let mut h = Host::new(Harness::Claude);
        h.report(Status::Working);
        let old = h.s().turn().unwrap().to_owned();
        let mut h = h.reopen();
        h.queue(RecordId::Main, status.clone());
        h.read();
        assert_eq!(h.stop(&old), StopResult::Lost);
        assert_eq!(h.s().turn().is_some(), status == Status::Working);
        h.report(Status::Working);
        h.report(Status::Working);
        let id = h.s().turn().unwrap().to_owned();
        assert_ne!(id, old);
        assert_eq!(
            h.s()
                .events()
                .iter()
                .filter(|e| e.event == Lifecycle::Working)
                .count(),
            2
        );
        h.report(Status::Idle);
        assert_eq!(outcomes(&h), [Outcome::Unknown]);
        assert!(
            matches!(&h.s().events().back().unwrap().event,Lifecycle::TurnEnded{turn,..} if *turn==id)
        );
        assert!(h.s().hold().is_some());
    }
}
#[test]
fn missing_tab_needs_unbroken_awake_wait_fresh_absence_and_caught_up_stream() {
    let mut h = Host::new(Harness::Pi);
    h.report(Status::Idle);
    let mut h = h.reopen();
    h.tab.missing = true;
    h.read();
    assert!(h.s().closing());
    assert_eq!(
        h.send("a"),
        DeliveryResult::Busy {
            state: BusyState::Closing
        }
    );
    h.tick(119999);
    assert!(!h.s().ended());
    h.tab.timeout = true;
    h.tick(5000);
    assert!(!h.s().ended());
    h.tab.timeout = false;
    h.tab.seq = 1;
    h.tick(5000);
    assert!(!h.s().ended());
    h.tab.processed = 1;
    h.log.change("s", Change::Returned).unwrap();
    h.read();
    assert!(!h.s().ended());
    h.tick(60000);
    h.log.gap("s").unwrap();
    h.read();
    h.tick(60000);
    assert!(!h.s().ended());
    h.tick(60000);
    assert_eq!(
        h.s().events().back().unwrap().event,
        Lifecycle::Ended {
            reason: EndReason::Crashed,
            stranded: true,
            evidence: None
        }
    );
    h.tab.missing = false;
    h.read();
    h.report(Status::Working);
    assert!(h.s().ended());
}
#[test]
fn different_boot_needs_no_undo_wait() {
    let h = Host::new(Harness::Pi);
    let mut h = h.reopen();
    h.tab.missing = true;
    h.log.reconcile("s", "new", &mut h.tab, &h.time).unwrap();
    assert_eq!(
        h.s().events().back().unwrap().event,
        Lifecycle::Ended {
            reason: EndReason::HostRebooted,
            stranded: true,
            evidence: None
        }
    );
}
#[test]
fn hidden_tab_never_times_out_and_return_clears_missing_block() {
    let mut h = Host::new(Harness::Pi);
    h.report(Status::Idle);
    h.queue(
        RecordId::Named("question".into()),
        Status::Blocked { kind: "ask".into() },
    );
    h.flush();
    h.log.change("s", Change::Hidden).unwrap();
    h.tab.missing = true;
    h.read();
    h.tick(200000);
    assert!(!h.s().ended());
    h.tab.records.remove(&RecordId::Named("question".into()));
    h.tab.missing = false;
    h.log.change("s", Change::Returned).unwrap();
    h.read();
    assert!(h.s().gate_open());
    assert_eq!(h.s().events().back().unwrap().event, Lifecycle::Ready);
    assert!(
        h.s()
            .events()
            .iter()
            .any(|e| matches!(e.event, Lifecycle::Unblocked { .. }))
    );
    h.block_closes();
    h.seconds(11);
    assert!(matches!(
        h.s().events().back().unwrap().event,
        Lifecycle::Ended {
            stranded: false,
            ..
        }
    ));
}
fn end(h: &Host) -> Option<(EndReason, bool)> {
    h.s().events().iter().find_map(|e| match e.event {
        Lifecycle::Ended {
            reason, stranded, ..
        } => Some((reason, stranded)),
        _ => None,
    })
}
#[test]
fn block_closed_ends_a_session_once_nothing_follows_for_ten_seconds() {
    for (working, gap) in [(false, false), (true, false), (false, true)] {
        let mut h = Host::new(Harness::Pi);
        h.report(Status::Idle);
        if working {
            h.report(Status::Working);
        }
        if gap {
            h = h.reopen();
        }
        h.block_closes();
        assert_eq!(
            h.send("a"),
            DeliveryResult::Busy {
                state: BusyState::Closing
            }
        );
        // The first answer starts the ten seconds.
        h.seconds(10);
        assert_eq!(end(&h), None);
        h.tick(999);
        assert_eq!(end(&h), None);
        h.tick(1);
        assert_eq!(end(&h), Some((EndReason::Normal, working || gap)));
    }
}
#[test]
fn whatever_interrupts_the_ten_seconds_starts_them_again() {
    type Interruption = (&'static str, fn(&mut Host));
    let interruptions: [Interruption; 5] = [
        ("Rex does not answer", |h| {
            h.tab.timeout = true;
            h.seconds(1);
            h.tab.timeout = false;
        }),
        ("onod does not ask", |h| h.tick(2000)),
        ("the events lag behind", |h| {
            h.tab.seq = 1;
            h.seconds(1);
            h.tab.processed = 1;
            // The next read is due at this moment.
            h.seconds(1);
        }),
        ("a report comes", |h| h.report(Status::Working)),
        ("it is closed again", |h| {
            h.log.change("s", Change::Returned).unwrap();
            h.block_closes();
        }),
    ];
    for (what, interrupt) in interruptions {
        let mut h = Host::new(Harness::Pi);
        h.report(Status::Idle);
        h.block_closes();
        h.seconds(10);
        interrupt(&mut h);
        h.seconds(9);
        assert_eq!(end(&h), None, "{what}");
        h.seconds(2);
        assert!(h.s().ended(), "{what}");
    }
}
#[test]
fn an_answer_counts_from_when_its_events_are_handled() {
    let mut h = Host::new(Harness::Pi);
    h.block_closes();
    for second in 1..=11 {
        h.tab.seq = second;
        h.seconds(1);
        h.time.0 += 400;
        h.tab.processed = second;
        h.tick(0);
        // The first answer counts from here, so the eleventh read began too early.
        assert_eq!(end(&h), None);
        h.time.0 -= 400;
    }
    h.seconds(1);
    assert_eq!(end(&h), Some((EndReason::Normal, false)));
}
#[test]
fn an_exit_that_is_still_on_its_way_gives_the_reason() {
    for gap in [false, true] {
        let mut h = Host::new(Harness::Pi);
        h.report(Status::Idle);
        if gap {
            h = h.reopen();
        }
        h.block_closes();
        h.seconds(9);
        h.tab.seq = 1;
        h.seconds(130);
        h.tick(120_000);
        assert_eq!(end(&h), None);
        let exit = Change::ChildExited {
            exit_code: 7,
            error: None,
        };
        h.log.change("s", exit).unwrap();
        h.tab.processed = 1;
        h.seconds(1);
        assert_eq!(end(&h), Some((EndReason::Crashed, gap)));
        assert!(matches!(
            h.s().events().back().unwrap().event,
            Lifecycle::Ended {
                evidence: Some(ExitEvidence::ExitCode(7)),
                ..
            }
        ));
    }
}
#[test]
fn a_tab_that_arrives_in_another_session_goes_on_there() {
    let mut h = Host::new(Harness::Pi);
    h.report(Status::Working);
    let turn = h.s().turn().unwrap().to_owned();
    h.block_closes();
    h.seconds(5);
    h.tab.home = 1;
    h.tab.missing = false;
    h.log.change("s", Change::Returned).unwrap();
    h.seconds(1);
    let mut h = h.reopen();
    assert_eq!(h.s().place().unwrap().tab, tab_in(1).0);
    h.read();
    assert_eq!(h.s().turn(), Some(turn.as_str()));
    h.report(Status::Done);
    assert!(h.s().gate_open());
    // Before a word about the next move has come, nothing is typed into it.
    h.tab.home = 0;
    h.send("a");
    assert!(h.tab.pastes.is_empty());
    assert!(h.s().closing());
    h.seconds(1);
    assert!(h.s().gate_open());
    assert_eq!(h.s().place().unwrap().tab, tab_in(0).0);
}
#[test]
fn buffered_reports_do_not_reopen_an_old_turn_and_untimed_removals_require_a_read() {
    let mut h = Host::new(Harness::Pi);
    h.report(Status::Idle);
    let mut h = h.reopen();
    h.queue(RecordId::Main, Status::Working);
    h.queue(RecordId::Main, Status::Done);
    h.read();
    for c in h.tab.pending.drain(..) {
        h.log.held_change("s", c).unwrap()
    }
    assert!(h.s().turn().is_none());
    assert_eq!(outcomes(&h), [Outcome::Completed]);
    h.log
        .held_change(
            "s",
            Change::Removed {
                record: RecordId::Main,
                why: Removal::Cleared,
            },
        )
        .unwrap();
    assert!(h.s().closing());
    h.read();
    assert!(h.s().gate_open());
}
#[test]
fn gap_settles_owed_notices_before_stranded_exit() {
    let mut h = Host::new(Harness::Codex);
    h.report(Status::Working);
    h.log.detail("s", Moment::QuestionAsked).unwrap();
    h.log
        .detail(
            "s",
            Moment::SubagentStarted {
                agent_id: "child".into(),
            },
        )
        .unwrap();
    h.report(Status::Done);
    assert!(h.s().events().iter().any(|e| matches!(
        e.event,
        Lifecycle::TurnEnded {
            asked: true,
            subagents: Subagents::Count(1),
            ..
        }
    )));
    let mut h = h.reopen();
    h.block_closes();
    h.seconds(11);
    let mut events = h.s().events().iter().rev();
    assert!(matches!(
        events.next().unwrap().event,
        Lifecycle::Ended { stranded: true, .. }
    ));
    assert!(matches!(
        events.next().unwrap().event,
        Lifecycle::SubagentsEnded {
            outcome: SubagentOutcome::Unknown,
            ..
        }
    ));
}

#[test]
fn append_child() {
    let Some(path) = std::env::var_os("ONOD_APPEND_TEST") else {
        return;
    };
    let mut log = Log::open(path).unwrap();
    log.register("s", Harness::Pi, "boot").unwrap();
    for n in 1..=10000 {
        log.change(
            "s",
            Change::Reported {
                record: RecordId::Main,
                report: Report {
                    updated_at: n,
                    status: if n % 2 == 1 {
                        Status::Working
                    } else {
                        Status::Done
                    },
                },
                reporter: None,
            },
        )
        .unwrap();
        println!("committed {}", log.session("s").unwrap().events().len());
        std::io::stdout().flush().unwrap();
    }
}
#[test]
fn sigkill_preserves_completed_appends_and_whole_transactions() {
    for count in [1, 8, 31, 64] {
        let dir = Directory::create();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "append_child", "--nocapture"])
            .env("ONOD_APPEND_TEST", &dir.0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        let completed = reader
            .lines()
            .map(Result::unwrap)
            .filter_map(|line| line.strip_prefix("committed ")?.parse::<usize>().ok())
            .nth(count - 1)
            .unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        let log = Log::open(&dir.0).unwrap();
        let s = log.session("s").unwrap();
        assert!(s.events().len() >= completed);
        let n = s.records()[&RecordId::Main].updated_at as usize;
        assert_eq!(s.events().len(), n + n / 2);
        for (i, event) in s.events().iter().enumerate() {
            assert_eq!(event.sequence as usize, i + 1);
            match i % 3 {
                0 => assert_eq!(event.event, Lifecycle::Working),
                1 => assert!(
                    matches!(&event.event,Lifecycle::TurnEnded{turn,outcome:Outcome::Completed,..} if turn==&s.events()[i-1].id)
                ),
                _ => assert_eq!(event.event, Lifecycle::Ready),
            }
        }
    }
}

#[test]
fn session_file_names_cannot_alias_on_case_insensitive_disks() {
    let mut h = Host::new(Harness::Pi);
    h.report(Status::Idle);
    h.log.register("S", Harness::Pi, "boot").unwrap();
    let h = h.reopen();
    assert_eq!(h.log.sessions().count(), 2);
    assert_eq!(h.s().events().len(), 1);
}

#[test]
fn context_goes_to_each_conversation_once_per_revision() {
    let conversation = |id: &str| Conversation {
        id: id.into(),
        transcript: None,
    };
    let assigned = |revision| Assignment {
        role: Role::Worker,
        project_id: None,
        project_name: None,
        instructions: "rules".into(),
        revision,
    };
    let due = |h: &Host, moment| h.s().context(&moment, false).map(|a| a.revision);
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    assert_eq!(due(&h, Moment::Start), None, "nothing is assigned");
    h.log.assign("s", assigned(1)).unwrap();
    h.log.converse("s", conversation("one"), false).unwrap();
    assert_eq!(due(&h, Moment::Start), Some(1));
    h.log.injected("s", 1).unwrap();
    assert_eq!(due(&h, Moment::Prompt), None);
    assert_eq!(due(&h, Moment::Clear), Some(1));
    h.log.converse("s", conversation("two"), false).unwrap();
    assert_eq!(due(&h, Moment::Prompt), Some(1), "another conversation");
    h.log.injected("s", 1).unwrap();
    // onod may have missed a clear or a compaction.
    let mut h = h.reopen();
    h.read();
    assert_eq!(due(&h, Moment::Prompt), Some(1));
    // During our own turn the hooks repeat what was pasted with it.
    h.send("a");
    h.log.assign("s", assigned(2)).unwrap();
    assert!(h.take());
    assert_eq!(due(&h, Moment::Clear), Some(1));
    h.report(Status::Working);
    h.report(Status::Done);
    assert_eq!(due(&h, Moment::Prompt), Some(2));
}

#[test]
fn a_checkpoint_with_the_old_name_of_the_role_opens_and_is_rewritten() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    let assignment = Assignment {
        role: Role::Orchestrator,
        project_id: Some("p".into()),
        project_name: Some("coordinator".into()),
        instructions: "The coordinator decides.".into(),
        revision: 3,
    };
    h.log.assign("s", assignment.clone()).unwrap();
    h.send("a");
    assert!(h.take());
    let file = std::fs::read_dir(&h.dir.0).unwrap().next().unwrap();
    let file = file.unwrap().path();
    let (new, old) = (r#""role":"orchestrator""#, r#""role":"coordinator""#);
    let now = std::fs::read_to_string(&file).unwrap();
    assert_eq!(now.matches(new).count(), 2, "assigned and pasted");
    std::fs::write(&file, now.replace(new, old)).unwrap();

    let h = h.reopen();
    assert_eq!(h.s().context(&Moment::Start, false), Some(&assignment));
    assert_eq!(h.s().pasted_assignment(), Some(&assignment));
    let rewritten = std::fs::read_to_string(&file).unwrap();
    assert_eq!(rewritten.matches(new).count(), 2);
    assert!(!rewritten.contains(old));
}

#[test]
fn an_erased_session_stays_until_its_last_event_is_acknowledged() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h.log.erase("s").unwrap();
    h.block_closes();
    h.seconds(11);
    assert!(h.s().ended());
    let mut h = h.reopen();
    let events: Vec<_> = h.s().events().iter().map(|e| e.id.clone()).collect();
    for event in &events {
        assert!(h.log.session("s").is_ok());
        assert!(h.log.acknowledge("s", event).unwrap());
    }
    assert!(h.log.session("s").is_err());
    let h = h.reopen();
    assert_eq!(h.log.sessions().count(), 0);
}

#[test]
fn no_approval_outlives_the_hook_that_waited_for_it() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h.log.approval("s", true).unwrap();
    assert!(!h.s().gate_open());
    let mut h = h.reopen();
    h.read();
    assert!(h.s().gate_open());
}

#[test]
fn a_report_as_old_as_the_known_one_changes_nothing() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    let mut h = h.reopen();
    h.queue(RecordId::Main, Status::Working);
    h.tab.pending.clear();
    h.read();
    let known = h.s().records().clone();
    let turn = h.s().turn().map(str::to_owned);
    let events = h.s().events().clone();
    assert!(turn.is_some());
    for status in [
        Status::Done,
        Status::Idle,
        Status::Error,
        Status::Blocked { kind: "ask".into() },
    ] {
        for held in [true, false] {
            let change = Change::Reported {
                record: RecordId::Main,
                report: Report {
                    status: status.clone(),
                    updated_at: h.tab.stamp,
                },
                reporter: None,
            };
            if held {
                h.log.held_change("s", change).unwrap();
            } else {
                h.log.change("s", change).unwrap();
            }
            assert_eq!(h.s().records(), &known, "{status:?}, held: {held}");
            assert_eq!(h.s().turn(), turn.as_deref());
            assert_eq!(h.s().events(), &events);
            assert!(!h.s().gate_open());
        }
    }
}
