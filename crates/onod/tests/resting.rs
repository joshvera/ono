//! Claude Code whose turn is over while jobs that it started still run (RFD 0001,
//! section 2). Its order of events is in `specs/resting.spock`.
mod common;
use common::*;
use ono_harnesses::{Moment, event::*};
use ono_rex::{Change, RecordId, Removal, Status};
use onod::delivery::{Slot, Unrest};

/// At rest beside a shell, with the turn that started it.
fn beside_a_shell() -> (Host, String) {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h.report(Status::Working);
    h.queue(shell(), Status::Working);
    h.flush();
    let turn = h.s().turn().unwrap().to_owned();
    h.report(Status::Resting);
    (h, turn)
}

fn shell() -> RecordId {
    RecordId::Named("shell".into())
}

fn hook(h: &mut Host, moment: Moment) {
    h.log.hook("s", moment, None, &mut h.tab, &h.time).unwrap();
}

/// A person's prompt, or one of onod's, with the ID that Claude Code gives it.
fn prompted(h: &mut Host, native: &str, text: &str) -> bool {
    h.log.prompted("s", native).unwrap();
    h.hook(text)
}

/// What a job gives Claude Code when it ends.
fn notified(h: &mut Host, native: &str) {
    h.log.unprompted("s", Some(native)).unwrap();
    hook(h, Moment::AgentPrompt);
}

fn events(h: &Host) -> Vec<Lifecycle> {
    h.s().events().iter().map(|e| e.event.clone()).collect()
}

fn since(h: &Host, before: usize) -> Vec<Lifecycle> {
    events(h).split_off(before)
}

fn completed(turn: &str) -> Lifecycle {
    Lifecycle::TurnEnded {
        turn: turn.into(),
        outcome: Outcome::Completed,
        subagents: Subagents::Count(0),
        asked: false,
        cause: None,
    }
}

fn linked(h: &mut Host) -> Vec<(String, String)> {
    let links = h.s().links();
    links
        .map(|link| match link {
            HostReport::TurnLinked { key, turn } => (key.attempt, turn),
            other => panic!("not a link: {other:?}"),
        })
        .collect()
}

#[test]
fn a_prompt_is_typed_beside_a_shell_and_has_a_turn_of_its_own() {
    for status_first in [true, false] {
        let (mut h, first) = beside_a_shell();
        assert!(h.s().gate_open());
        let before = events(&h).len();
        assert_eq!(h.send("a"), busy(BusyState::Typing));
        assert_eq!(h.tab.pastes.len(), 1);
        let text = h.tab.pastes[0].clone();
        if status_first {
            h.queue(RecordId::Main, Status::Working);
            assert!(prompted(&mut h, "p2", &text));
        } else {
            assert!(prompted(&mut h, "p2", &text));
            h.report(Status::Working);
        }
        let own = h.s().turn().unwrap().to_owned();
        assert_ne!(own, first);
        assert_eq!(linked(&mut h), [("a".into(), own.clone())]);
        assert_eq!(h.s().slot(), &Slot::Free);
        assert!(!h.s().gate_open());
        let news = since(&h, before);
        assert!(news.contains(&completed(&first)), "{news:?}");
        h.report(Status::Done);
        assert_eq!(events(&h)[events(&h).len() - 2], completed(&own));
        assert!(h.s().gate_open());
    }
}

#[test]
fn nothing_is_typed_once_a_job_has_given_the_agent_a_prompt() {
    let (mut h, turn) = beside_a_shell();
    notified(&mut h, "n1");
    // `working` is not out yet, and the worker still thinks that the gate is open.
    assert!(!h.s().gate_open());
    assert_eq!(h.send("a"), busy(BusyState::Working));
    assert!(h.tab.pastes.is_empty());
    let before = events(&h).len();
    h.report(Status::Working);
    let goes_on = Lifecycle::Continued { turn: turn.clone() };
    assert_eq!(since(&h, before), [goes_on]);
    h.report(Status::Resting);
    assert_eq!(h.s().turn(), Some(turn.as_str()));
    assert_eq!(h.send("a"), busy(BusyState::Typing));
}

#[test]
fn a_turn_that_goes_on_unexplained_is_ended_by_a_prompt_for_five_seconds_only() {
    for (ms, is_ended) in [(4_999, true), (5_000, false)] {
        let (mut h, turn) = beside_a_shell();
        // The hook of what set it going was lost, or is still to come.
        h.report(Status::Working);
        h.tick(ms);
        let before = events(&h).len();
        prompted(&mut h, "p2", "a person's");
        assert_eq!(since(&h, before).contains(&completed(&turn)), is_ended);
        assert_eq!(h.s().turn() != Some(turn.as_str()), is_ended);
    }
}

#[test]
fn the_turn_that_a_prompt_has_ended_at_rest_is_over_for_a_stop() {
    let (mut h, first) = beside_a_shell();
    // One turn ends and the next begins at once.
    h.queue(RecordId::Main, Status::Working);
    prompted(&mut h, "p2", "a person's");
    assert_ne!(h.s().turn(), Some(first.as_str()));
    assert_eq!(h.stop(&first), StopResult::AlreadyOver);
    assert_eq!(h.tab.escapes, 0);
}

#[test]
fn a_rest_that_a_gap_hid_proves_that_the_prompts_turn_has_begun() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    let text = h.tab.pastes[0].clone();
    assert!(prompted(&mut h, "p1", &text));
    assert!(matches!(h.s().slot(), Slot::Submitted { .. }));
    h.log.gap("s").unwrap();
    h.queue(RecordId::Main, Status::Working);
    h.queue(RecordId::Main, Status::Resting);
    h.tab.pending.clear();
    h.read();
    // The hook is five seconds old by then.
    h.tick(5_000);
    assert_eq!(h.s().slot(), &Slot::Free);
    assert!(h.s().gate_open());
}

#[test]
fn an_agent_that_goes_on_may_have_taken_a_prompt_that_was_given_up() {
    let (mut h, _) = beside_a_shell();
    h.tab.swallows = true;
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    h.tab.blind = true;
    h.seconds(20);
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
    assert_eq!(h.s().last_turn(&key()), None);
    h.report(Status::Working);
    let last = h.s().events().back().unwrap();
    assert!(matches!(last.event, Lifecycle::Continued { .. }));
    assert_eq!(h.s().last_turn(&key()), Some(last.sequence));
}

#[test]
fn the_prompts_of_other_agents_are_handled_as_before() {
    let mut h = Host::new(Harness::Codex);
    h.report(Status::Idle);
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    let text = h.tab.pastes[0].clone();
    // The hook does not wait for Rex.
    h.queue(RecordId::Main, Status::Working);
    prompted(&mut h, "t1", "a person's");
    assert_eq!(h.s().turn(), None);
    h.flush();
    let turn = h.s().turn().unwrap().to_owned();
    // Codex gives several prompts one turn, and that is theirs.
    assert!(prompted(&mut h, "t1", &text));
    assert_eq!(linked(&mut h), [("a".into(), turn)]);
}

#[test]
fn a_prompt_that_claude_code_queues_ends_no_turn_and_is_linked_to_none() {
    for status_first in [true, false] {
        let (mut h, turn) = beside_a_shell();
        assert_eq!(h.send("a"), busy(BusyState::Typing));
        let text = h.tab.pastes[0].clone();
        // The shell has ended between the look and the Enter.
        notified(&mut h, "n1");
        if status_first {
            h.report(Status::Working);
        }
        let before = events(&h).len();
        assert!(prompted(&mut h, "n1", &text));
        assert_eq!(since(&h, before), []);
        if !status_first {
            h.report(Status::Working);
        }
        assert_eq!(h.s().turn(), Some(turn.as_str()));
        assert_eq!(linked(&mut h), []);
        assert_eq!(h.s().slot(), &Slot::Free);
    }
}

#[test]
fn while_a_subagent_runs_nothing_is_typed() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h.report(Status::Working);
    hook(&mut h, Moment::Stopped { background: true });
    h.report(Status::Working);
    assert!(!h.s().gate_open());
    assert_eq!(h.send("a"), busy(BusyState::Working));
}

#[test]
fn nothing_is_typed_beside_counted_tasks_while_a_subagent_is_among_them() {
    let subagent = || RecordId::Named("a0e955207acd75bfe".into());
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h.report(Status::Working);
    let turn = h.s().turn().unwrap().to_owned();
    for job in ["b71sqdh6s", "k4g2knq6r"] {
        h.queue(RecordId::Named(job.into()), Status::Working);
    }
    h.queue(subagent(), Status::Working);
    h.report(Status::RestingBeside { tasks: 2 });
    assert!(!h.s().gate_open());
    assert_eq!(h.send("a"), busy(BusyState::Working));
    // Longer than a rest takes to be told.
    h.seconds(601);
    let told = Lifecycle::Resting { turn: turn.clone() };
    assert!(!events(&h).contains(&told));
    assert_eq!(h.stop(&turn), StopResult::Unavailable);
    assert_eq!((h.tab.pastes.len(), h.tab.escapes), (0, 0));

    let ended = Change::Removed {
        record: subagent(),
        why: Removal::Cleared,
    };
    h.tab.records.remove(&subagent());
    h.log.change("s", ended, &h.time).unwrap();
    assert!(h.s().gate_open());
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    let text = h.tab.pastes[0].clone();
    assert!(prompted(&mut h, "p2", &text));
    assert!(events(&h).contains(&completed(&turn)));
}

#[test]
fn a_stop_beside_an_unknown_task_never_reaches_a_persons_prompt() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h.report(Status::Working);
    let turn = h.s().turn().unwrap().to_owned();
    // Neither of the two has a record.
    h.report(Status::RestingBeside { tasks: 2 });
    assert!(!h.s().gate_open());
    // A person's prompt runs, and its hook is still to come.
    h.report(Status::Working);
    assert_eq!(h.stop(&turn), StopResult::Unavailable);
    assert_eq!(h.tab.escapes, 0);
    prompted(&mut h, "p2", "a person's");
    assert!(events(&h).contains(&completed(&turn)));
    assert_ne!(h.s().turn(), Some(turn.as_str()));
}

#[test]
fn a_worker_that_was_stuck_beside_a_shell_is_free_after_a_restart() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h.report(Status::Working);
    let turn = h.s().turn().unwrap().to_owned();
    // The onod before this one took it for work. The report is still the same one.
    let mut h = h.reopen();
    let main = h.tab.records.get_mut(&RecordId::Main).unwrap();
    main.status = Status::Resting;
    h.read();
    assert!(h.s().gate_open());
    assert_eq!(h.s().turn(), Some(turn.as_str()));
    assert_eq!(h.send("a"), busy(BusyState::Typing));
}

#[test]
fn a_rest_survives_a_restart_and_is_reported_after_a_while() {
    let (h, turn) = beside_a_shell();
    let mut h = h.reopen();
    assert!(!h.s().gate_open());
    h.read();
    assert!(h.s().gate_open());
    assert_eq!(h.s().turn(), Some(turn.as_str()));
    let resting = Lifecycle::Resting { turn };
    h.tick(599_999);
    assert!(!events(&h).contains(&resting));
    h.tick(1);
    assert!(events(&h).contains(&resting));
    assert!(h.s().gate_open());
}

#[test]
fn an_agent_that_has_gone_on_is_reported_after_its_own_rest() {
    let (mut h, turn) = beside_a_shell();
    let resting = Lifecycle::Resting { turn };
    h.tick(599_999);
    h.report(Status::Working);
    h.report(Status::Resting);
    h.tick(599_999);
    assert!(!events(&h).contains(&resting));
    h.tick(1);
    assert!(events(&h).contains(&resting));
}

#[test]
fn the_end_of_the_last_turn_does_not_open_the_gate_for_the_next_if_it_comes_late() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h.report(Status::Working);
    h.queue(RecordId::Main, Status::Resting);
    // Rex does not answer when the person's prompt comes.
    h.tab.timeout = true;
    let late = h.tab.pending.pop_front().unwrap();
    prompted(&mut h, "p2", "a person's");
    h.tab.timeout = false;
    h.log.change("s", late, &h.time).unwrap();
    assert!(!h.s().gate_open());
    assert_eq!(h.send("a"), busy(BusyState::Working));
    h.report(Status::Working);
    h.report(Status::Resting);
    h.tick(4_999);
    assert!(!h.s().gate_open());
    h.tick(1);
    assert!(h.s().gate_open());
}

#[test]
fn a_prompt_that_nothing_follows_leaves_the_gate_shut_for_five_seconds_only() {
    let (mut h, _) = beside_a_shell();
    prompted(&mut h, "p2", "a person's");
    h.tick(4_999);
    assert!(!h.s().gate_open());
    h.tab.timeout = true;
    h.tick(1);
    assert!(!h.s().gate_open());
    h.tab.timeout = false;
    h.tick(5_000);
    assert!(h.s().gate_open());
}

#[test]
fn a_lost_stream_does_not_bring_back_a_rest_that_a_prompt_has_ended() {
    let (mut h, _) = beside_a_shell();
    prompted(&mut h, "p2", "a person's");
    h.log.gap("s").unwrap();
    h.read();
    assert!(!h.s().closing());
    assert!(!h.s().gate_open());
}

#[test]
fn a_clear_beside_a_shell_leaves_the_tab_free() {
    let (mut h, turn) = beside_a_shell();
    let before = events(&h).len();
    h.report(Status::Idle);
    // The worker takes the end of a turn for a shut gate.
    assert_eq!(since(&h, before), [completed(&turn), Lifecycle::Ready]);
    assert_eq!(h.s().hold(), None);
    assert!(h.s().gate_open());
}

#[test]
fn a_stop_presses_nothing_at_rest() {
    let (mut h, turn) = beside_a_shell();
    assert_eq!(h.stop(&turn), StopResult::Unavailable);
    assert_eq!(h.tab.escapes, 0);
}

#[test]
fn a_stop_for_the_turn_at_rest_never_reaches_a_prompt_that_a_person_sends_then() {
    for status_first in [true, false] {
        let (mut h, turn) = beside_a_shell();
        if status_first {
            h.queue(RecordId::Main, Status::Working);
            // The hook is still to come. It looks as if the agent had gone on by itself.
            assert_eq!(h.stop(&turn), StopResult::Unavailable);
            prompted(&mut h, "p2", "a person's");
        } else {
            prompted(&mut h, "p2", "a person's");
            assert_eq!(h.stop(&turn), StopResult::AlreadyOver);
            h.report(Status::Working);
        }
        assert!(h.s().turn().is_some());
        assert_eq!(h.stop(&turn), StopResult::AlreadyOver);
        assert_eq!(h.tab.escapes, 0);
    }
}

#[test]
fn a_turn_that_goes_on_can_be_stopped_once_a_hook_has_said_why_or_five_seconds_later() {
    for is_lost in [false, true] {
        let (mut h, turn) = beside_a_shell();
        h.report(Status::Working);
        if is_lost {
            h.tick(4_999);
        }
        assert_eq!(h.stop(&turn), StopResult::Unavailable);
        assert_eq!(h.tab.escapes, 0);
        if is_lost {
            h.tick(1);
        } else {
            notified(&mut h, "n1");
        }
        assert_eq!(h.stop(&turn), StopResult::Sent);
        assert_eq!(h.tab.escapes, 1);
    }
}

#[test]
fn a_hook_that_came_unread_keeps_a_stop_away_from_the_next_prompt() {
    let (mut h, turn) = beside_a_shell();
    // Rex does not answer when the job's hook comes, so that no rest counts for a while.
    h.tab.timeout = true;
    notified(&mut h, "n1");
    h.tab.timeout = false;
    h.report(Status::Working);
    h.report(Status::Resting);
    // A person's prompt. Its hook is still to come.
    h.report(Status::Working);
    assert_eq!(h.stop(&turn), StopResult::Unavailable);
    assert_eq!(h.tab.escapes, 0);
}

/// At rest beside another shell, 50 ms before what is known of the job's hook is five
/// seconds old. Rex did not answer when that hook came.
fn beside_a_shell_after_an_unread_hook() -> (Host, String) {
    let (mut h, turn) = beside_a_shell();
    h.tab.timeout = true;
    notified(&mut h, "n1");
    h.tab.timeout = false;
    h.report(Status::Working);
    h.tick(4_000);
    h.report(Status::Resting);
    h.tick(950);
    (h, turn)
}

#[test]
fn a_stop_waits_five_seconds_for_the_hook_of_the_next_prompt_whatever_came_unread_before() {
    let (mut h, turn) = beside_a_shell_after_an_unread_hook();
    // A person's prompt.
    h.report(Status::Working);
    for ms in [50, 4_949] {
        h.tick(ms);
        assert_eq!(h.stop(&turn), StopResult::Unavailable);
        assert_eq!(h.tab.escapes, 0);
    }
    // There was none.
    h.tick(1);
    assert_eq!(h.stop(&turn), StopResult::Sent);
}

#[test]
fn a_stop_waits_for_the_hook_of_a_prompt_that_onod_learns_of_as_it_settles_its_doubt() {
    let (mut h, turn) = beside_a_shell_after_an_unread_hook();
    h.queue(RecordId::Main, Status::Working);
    h.tick(50);
    assert!(h.tab.pending.is_empty());
    assert_eq!(h.stop(&turn), StopResult::Unavailable);
    assert_eq!(h.tab.escapes, 0);
    h.tick(5_000);
    assert_eq!(h.stop(&turn), StopResult::Sent);
}

/// Another hook of Claude Code's refuses the prompt, and it waits for no other hook then.
#[test]
fn a_prompt_that_is_refused_at_rest_holds_neither_the_tab_nor_a_later_turn() {
    #[derive(Debug, PartialEq)]
    enum Refused {
        AfterTheRead,
        BeforeTheRead,
        BeforeTheHook,
    }
    for refused in [
        Refused::AfterTheRead,
        Refused::BeforeTheRead,
        Refused::BeforeTheHook,
    ] {
        for (hook_first, has_turn) in [(true, true), (false, true), (true, false)] {
            let (mut h, _) = beside_a_shell();
            if !has_turn {
                // A person's prompt has ended it. Rex has heard nothing of that one.
                prompted(&mut h, "p1", "a person's");
                h.tick(5_000);
                assert_eq!(h.s().turn(), None);
            }
            assert_eq!(h.send("a"), busy(BusyState::Typing));
            let text = h.tab.pastes[0].clone();
            h.queue(RecordId::Main, Status::Working);
            if refused == Refused::AfterTheRead {
                h.tab.upon_read = Some(Status::Done);
            } else {
                h.queue(RecordId::Main, Status::Done);
            }
            if refused == Refused::BeforeTheHook {
                h.flush();
            }
            assert!(prompted(&mut h, "p2", &text));
            h.flush();
            assert_eq!(h.s().turn(), None);
            assert_eq!(h.s().slot(), &Slot::Free, "{refused:?}");
            let own = linked(&mut h);
            if refused == Refused::AfterTheRead {
                assert_eq!(own.len(), 1);
            } else {
                assert_eq!(own, []);
                // Claude Code puts the text back a moment later.
                assert!(!h.s().gate_open());
                h.tab.composer = text;
                h.tick(2_000);
                assert_eq!(h.send("b"), busy(BusyState::Composer));
                h.tab.composer.clear();
                h.tick(2_000);
            }
            assert!(h.s().gate_open(), "{refused:?}");
            // The shell ends, and Claude Code goes on by itself.
            if hook_first {
                notified(&mut h, "n1");
            }
            h.report(Status::Working);
            if !hook_first {
                notified(&mut h, "n1");
            }
            assert!(h.s().turn().is_some());
            assert_eq!(linked(&mut h), own, "{refused:?}");
        }
    }
}

#[test]
fn no_other_prompt_gets_the_turn_of_one_that_never_began() {
    for is_a_jobs in [true, false] {
        let (mut h, _) = beside_a_shell();
        assert_eq!(h.send("a"), busy(BusyState::Typing));
        let text = h.tab.pastes[0].clone();
        assert!(prompted(&mut h, "p2", &text));
        // Rex has heard nothing of it. The read for the next hook finds that one at work.
        h.queue(RecordId::Main, Status::Working);
        if is_a_jobs {
            notified(&mut h, "n1");
        } else {
            prompted(&mut h, "p3", "a person's");
        }
        assert!(h.s().turn().is_some());
        assert_eq!(linked(&mut h), [], "a job's: {is_a_jobs}");
        assert_eq!(h.s().slot(), &Slot::Free);
    }
}

#[test]
fn a_job_that_ends_in_the_turn_of_a_prompt_does_not_take_that_from_it() {
    let (mut h, first) = beside_a_shell();
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    let text = h.tab.pastes[0].clone();
    assert!(prompted(&mut h, "p2", &text));
    // Claude Code keeps the job's notice, so it has the ID of the prompt that runs.
    notified(&mut h, "p2");
    h.report(Status::Working);
    let own = h.s().turn().unwrap().to_owned();
    assert_ne!(own, first);
    assert_eq!(linked(&mut h), [("a".into(), own)]);
}

#[test]
fn a_persons_text_shuts_the_gate_only_until_the_next_rest() {
    let (mut h, turn) = beside_a_shell();
    h.tab.composer = "a draft".into();
    assert_eq!(h.send("a"), busy(BusyState::Composer));
    assert!(!h.s().gate_open());
    notified(&mut h, "n1");
    let before = events(&h).len();
    h.report(Status::Working);
    assert_eq!(h.send("b"), busy(BusyState::Working));
    h.report(Status::Resting);
    // As at the end of any other work. The worker takes silence for work.
    assert_eq!(
        since(&h, before),
        [Lifecycle::Continued { turn }, Lifecycle::Ready]
    );
    assert!(h.s().gate_open());
    assert_eq!(h.send("b"), busy(BusyState::Composer));
}

/// A prompt that was given up on at rest, with its text still in the composer.
fn given_up_beside_a_shell() -> Host {
    let (mut h, _) = beside_a_shell();
    h.tab.swallows = true;
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    h.tab.blind = true;
    h.seconds(20);
    h.tab.blind = false;
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
    h
}

#[test]
fn a_clear_at_rest_does_not_settle_a_prompt_that_was_given_up() {
    let mut h = given_up_beside_a_shell();
    h.report(Status::Idle);
    h.tab.composer.clear();
    h.seconds(20);
    // Nothing has run that could have taken it.
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
}

/// At rest beside a shell and an MCP task that are only counted, with a prompt typed. Then
/// the shell's record goes.
fn typed_as_a_record_goes(swallows: bool) -> (Host, String) {
    let shell = RecordId::Named("b71sqdh6s".into());
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h.report(Status::Working);
    let turn = h.s().turn().unwrap().to_owned();
    h.queue(shell.clone(), Status::Working);
    h.queue(RecordId::Named("k4g2knq6r".into()), Status::Working);
    h.report(Status::RestingBeside { tasks: 2 });
    h.tab.swallows = swallows;
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    h.tab.records.remove(&shell);
    let gone = Change::Removed {
        record: shell,
        why: Removal::Cleared,
    };
    h.log.change("s", gone, &h.time).unwrap();
    (h, turn)
}

#[test]
fn a_clear_settles_no_prompt_that_was_given_up_beside_an_unknown_task() {
    let (mut h, _) = typed_as_a_record_goes(true);
    h.log.gap("s").unwrap();
    h.read();
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
    h.report(Status::Idle);
    h.tab.composer.clear();
    h.seconds(20);
    // Nothing has run that could have taken it.
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
}

#[test]
fn a_prompt_has_its_own_turn_also_if_a_job_ends_while_it_is_on_its_way() {
    let (mut h, turn) = typed_as_a_record_goes(false);
    h.report(Status::Working);
    assert_eq!(h.stop(&turn), StopResult::Unavailable);
    let text = h.tab.pastes[0].clone();
    assert!(prompted(&mut h, "p2", &text));
    let own = h.s().turn().unwrap().to_owned();
    assert_ne!(own, turn);
    assert_eq!(linked(&mut h), [("a".into(), own)]);
}

#[test]
fn work_after_a_rest_can_settle_a_prompt_that_was_given_up() {
    let mut h = given_up_beside_a_shell();
    h.report(Status::Working);
    h.tab.composer.clear();
    h.report(Status::Done);
    h.seconds(20);
    assert_eq!(h.s().slot(), &Slot::Free);
}

#[test]
fn a_shell_keeps_a_tab_from_being_closed_although_a_prompt_could_be_typed() {
    let (mut h, _) = beside_a_shell();
    assert!(h.s().gate_open());
    let unrest = h.log.unrest("s", &mut h.tab, &h.time).unwrap();
    assert_eq!(unrest, Some(Unrest::Background));
}

/// An onod from before this one stops over a status or an event that it does not know.
#[test]
fn an_older_onod_can_read_a_rest_on_file() {
    let (h, _) = beside_a_shell();
    let mut files = vec![h.dir.0.clone()];
    let mut read = 0;
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(std::fs::read_dir(path).unwrap().map(|e| e.unwrap().path()));
        } else {
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
            assert!(!text.contains("\"Resting\""), "{}", path.display());
            read += usize::from(text.contains("\"Working\""));
        }
    }
    assert_ne!(read, 0);
}

#[test]
fn a_rest_of_an_agent_started_by_hand_is_not_mistaken_for_its_exit() {
    let agent = onod::process::ProcessIdentity::of(std::process::id()).unwrap();
    let mut h = Host::with_agent(Harness::Claude, Some(agent));
    h.tab.reporter = Some(agent.pid);
    h.report(Status::Idle);
    h.report(Status::Working);
    h.report(Status::Resting);
    h.report(Status::Working);
    h.report(Status::Resting);
    // Rex takes the status away while another program has the foreground.
    h.log.gap("s").unwrap();
    h.tab.records.clear();
    h.read();
    assert!(!h.s().gate_open());
    assert!(h.s().out_of_sight());
    // Nobody has adopted it, so an event for the worker would stay on file.
    h.tab.pending.push_back(Change::Hidden);
    assert!(
        !events(&h)
            .iter()
            .any(|e| matches!(e, Lifecycle::Continued { .. }))
    );
}
