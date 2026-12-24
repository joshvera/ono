//! What the log says of an agent that a person started, from its adoption on (RFD 0003,
//! section 1, "The line at onod"). The names of the rules are those of `World` in
//! `specs/adoption-and-rename.spock`.
mod common;
use common::*;
use ono_harnesses::{Moment, event::*};
use ono_rex::*;
use onod::{delivery::Adoption, names::Names, process::ProcessIdentity};

const AGENT: Reporter = Some(4711);

fn by_hand(harness: Harness, statuses: &[Status]) -> Host {
    let agent = AGENT.map(|pid| ProcessIdentity { pid, started: 0 });
    let mut h = Host::with_agent(harness, agent);
    h.tab.reporter = AGENT;
    for status in statuses {
        h.report(status.clone());
    }
    h.log.drain_reports();
    h
}
fn adopt(h: &mut Host) {
    let names = Names::adopted(Some("Mine".into()), None);
    h.log.adopt("s", names).unwrap();
}
fn events(h: &Host) -> Vec<Lifecycle> {
    h.s().events().iter().map(|e| e.event.clone()).collect()
}
fn sequences(h: &Host) -> Vec<u32> {
    h.s().events().iter().map(|e| e.sequence).collect()
}
fn ids(h: &Host) -> Vec<String> {
    h.s().events().iter().map(|e| e.id.clone()).collect()
}
fn turn(h: &Host) -> String {
    h.s().turn().unwrap().to_owned()
}
fn acknowledge_all(h: &mut Host) {
    for id in ids(h) {
        assert!(h.log.acknowledge("s", &id).unwrap());
    }
}
fn ask() -> Status {
    Status::Blocked { kind: "ask".into() }
}

/// STARTS_AT_THE_LINE
#[test]
fn the_log_of_an_agent_at_rest_starts_over_without_its_old_turns() {
    use Status::*;
    let mut h = by_hand(Harness::Claude, &[Idle, Working, Done, Working, Done]);
    let old = ids(&h);
    assert!(!h.s().is_managed() && old.len() > 2);
    let line = h.s().line();
    adopt(&mut h);
    assert_eq!(h.s().adoption(), Some(Adoption::Adopted));
    assert_ne!(h.s().line(), line);
    assert_eq!(
        (events(&h), sequences(&h)),
        (vec![Lifecycle::Ready], vec![1])
    );
    assert!(ids(&h).iter().all(|id| !old.contains(id)));

    // It is on file, all of it.
    let mut h = h.reopen();
    h.read();
    assert!(h.s().is_managed());
    assert_eq!(
        h.s().names().unwrap().stored().agreed.as_deref(),
        Some("Mine")
    );
    h.report(Working);
    h.report(Done);
    let outcomes = events(&h)
        .into_iter()
        .filter(|e| matches!(e, Lifecycle::TurnEnded { .. }));
    assert_eq!(outcomes.count(), 1);
    assert_eq!(sequences(&h)[..2], [1, 2]);
}

/// OPEN_TURN_IS_TOLD
#[test]
fn an_open_turn_is_told_with_a_new_id_that_its_end_has_too() {
    let mut h = by_hand(Harness::Claude, &[Status::Idle, Status::Working]);
    let (old, old_ids) = (turn(&h), ids(&h));
    adopt(&mut h);
    let new = turn(&h);
    assert_ne!(new, old);
    assert_eq!(events(&h), [Lifecycle::Working]);
    assert_eq!(ids(&h), std::slice::from_ref(&new));
    assert!(!old_ids.contains(&new));
    assert_eq!(h.stop(&old), StopResult::AlreadyOver);
    assert_eq!(h.tab.escapes, 0);
    h.report(Status::Done);
    assert!(
        matches!(
            &events(&h)[1..],
            [
                Lifecycle::TurnEnded {
                    outcome: Outcome::Completed,
                    ..
                },
                Lifecycle::Ready
            ]
        ),
        "{:?}",
        events(&h)
    );
}

#[test]
fn an_adoption_that_failed_is_followed_by_one_in_the_same_turn_with_other_ids() {
    let mut h = by_hand(Harness::Claude, &[Status::Idle, Status::Working]);
    adopt(&mut h);
    let first = ids(&h);
    // The worker has given it up, and says so in its next `hello`.
    h.log.let_go("s").unwrap();
    assert!(!h.s().is_managed());
    adopt(&mut h);
    assert_eq!(events(&h), [Lifecycle::Working]);
    assert_eq!(sequences(&h), [1]);
    assert!(ids(&h).iter().all(|id| !first.contains(id)));
}

#[test]
fn a_resting_turn_is_told_as_resting_under_its_new_id_and_once() {
    let mut h = by_hand(Harness::Claude, &[Status::Idle, Status::Working]);
    let stop = Moment::Stopped { background: true };
    h.log
        .hook("s", stop.clone(), None, &mut h.tab, &h.time)
        .unwrap();
    h.tick(600_000);
    let old = turn(&h);
    assert_eq!(
        events(&h).last(),
        Some(&Lifecycle::Resting { turn: old.clone() })
    );
    adopt(&mut h);
    let new = turn(&h);
    assert_ne!(new, old);
    let told = [Lifecycle::Working, Lifecycle::Resting { turn: new }];
    assert_eq!(events(&h), told);
    let mut h = h.reopen();
    h.read();
    h.log.hook("s", stop, None, &mut h.tab, &h.time).unwrap();
    h.tick(600_000);
    assert_eq!(events(&h), told);
}

#[test]
fn an_open_block_is_told_and_so_is_its_end() {
    let mut h = by_hand(Harness::Claude, &[Status::Idle, Status::Working, ask()]);
    adopt(&mut h);
    let blocked = Lifecycle::Blocked {
        on: "ask".into(),
        record: None,
    };
    assert_eq!(events(&h), [Lifecycle::Working, blocked]);
    h.report(Status::Working);
    assert_eq!(
        events(&h).last(),
        Some(&Lifecycle::Unblocked { record: None })
    );
}

/// Codex asks about its hooks before it has a main record.
#[test]
fn a_question_before_the_first_turn_is_told_without_one() {
    let mut h = by_hand(Harness::Codex, &[]);
    h.queue(RecordId::Named("startup/hooks".into()), ask());
    h.flush();
    adopt(&mut h);
    let record = Some("startup/hooks".into());
    assert_eq!(
        events(&h),
        [Lifecycle::Blocked {
            on: "ask".into(),
            record
        }]
    );
}

/// A turn that ends with a subagent still running owes a second notice.
fn owing() -> Host {
    let mut h = by_hand(Harness::Codex, &[Status::Working]);
    let agent_id = "child".to_owned();
    h.log
        .detail("s", Moment::SubagentStarted { agent_id })
        .unwrap();
    h.report(Status::Done);
    assert!(events(&h).iter().any(|e| matches!(
        e,
        Lifecycle::TurnEnded {
            subagents: Subagents::Count(1),
            ..
        }
    )));
    h
}
fn has_notice(h: &Host) -> bool {
    let is_notice = |e: &Lifecycle| matches!(e, Lifecycle::SubagentsEnded { .. });
    events(h).iter().any(is_notice)
}

#[test]
fn subagents_of_an_earlier_turn_are_not_told_of_when_they_end_or_after_a_gap() {
    for gap in [false, true] {
        for adopted in [false, true] {
            let mut h = owing();
            if adopted {
                adopt(&mut h);
            }
            if gap {
                h = h.reopen();
                h.read();
            } else {
                let agent_id = "child".to_owned();
                h.log
                    .detail("s", Moment::SubagentStopped { agent_id })
                    .unwrap();
            }
            h.seconds(11);
            assert_eq!(has_notice(&h), !adopted, "gap: {gap}, {:?}", events(&h));
        }
    }
}

#[test]
fn a_hold_from_before_can_be_cleared() {
    let mut h = by_hand(
        Harness::Claude,
        &[Status::Idle, Status::Working, Status::Idle],
    );
    let hold = h.s().hold().unwrap().to_owned();
    adopt(&mut h);
    let key = HoldKey {
        session: "s".into(),
        hold,
    };
    assert_eq!(h.s().hold(), Some(key.hold.as_str()));
    // The connection tells of it, after the events of the line.
    assert_eq!(h.log.drain_reports(), []);
    h.log.clear(Clear::Hold(key)).unwrap();
    assert!(h.s().hold().is_none() && h.s().gate_open());
}

#[test]
fn nothing_of_an_agent_that_nobody_adopted_is_for_the_worker_and_little_is_kept() {
    let mut h = by_hand(Harness::Claude, &[Status::Idle]);
    for _ in 0..200 {
        h.report(Status::Working);
        h.report(Status::Idle);
    }
    assert!(h.s().hold().is_some());
    assert!(h.s().names().is_none());
    assert!(h.s().events().len() <= 64);
    assert_eq!(h.log.drain_reports(), []);
    let holds = vec![];
    let host = "mac".to_owned();
    let nothing = HostReport::TabHolds {
        host: host.clone(),
        holds,
    };
    assert_eq!(h.log.replay(host), [nothing]);
}

/// An older onod drops the mark when it writes the file, or never knew one.
#[test]
fn a_file_without_the_mark_keeps_every_event_until_the_worker_has_spoken() {
    let mut h = by_hand(Harness::Claude, &[Status::Idle]);
    adopt(&mut h);
    acknowledge_all(&mut h);
    let file = std::fs::read_dir(&h.dir.0).unwrap();
    let file = file.map(|entry| entry.unwrap().path());
    let file = file
        .filter(|f| f.extension().is_some_and(|e| e == "session"))
        .last()
        .unwrap();
    let mut image: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for field in ["adoption", "line", "names"] {
        assert!(image.as_object_mut().unwrap().remove(field).is_some());
    }
    std::fs::write(&file, serde_json::to_vec(&image).unwrap()).unwrap();

    let mut h = h.reopen();
    h.read();
    for _ in 0..100 {
        h.report(Status::Working);
        h.report(Status::Done);
    }
    assert_eq!(h.s().adoption(), Some(Adoption::Unsaid));
    let before = sequences(&h);
    // The restart itself is worth another `ready`.
    assert_eq!(before, (2..=302).collect::<Vec<_>>());
    // SAYS_WHAT_IT_HAS: the log goes on where the worker has left it.
    h.log.rejoin("s").unwrap();
    assert_eq!(sequences(&h), before);
}

#[test]
fn an_agent_that_another_account_does_not_have_is_as_it_was_for_the_one_that_comes_back() {
    let mut h = by_hand(Harness::Claude, &[Status::Idle]);
    adopt(&mut h);
    acknowledge_all(&mut h);
    let instructions = "Keep builds green.".into();
    let assignment = Assignment {
        role: Role::Worker,
        project_id: None,
        project_name: None,
        instructions,
        revision: 1,
    };
    h.log.assign("s", assignment).unwrap();
    h.log.let_go("s").unwrap();
    let file = serde_json::to_value(h.s()).unwrap();
    assert!(file["assignment"].is_null());
    for _ in 0..100 {
        h.report(Status::Working);
        h.report(Status::Done);
    }
    assert!(!h.s().is_managed());
    h.log.rejoin("s").unwrap();
    assert_eq!(sequences(&h), (2..=301).collect::<Vec<_>>());
}

/// An agent at rest that an account has, with nothing left to tell.
fn adopted() -> Host {
    let mut h = by_hand(Harness::Claude, &[Status::Idle]);
    adopt(&mut h);
    acknowledge_all(&mut h);
    h
}
/// The worker of another account does not have the agent, and then adopts it.
fn changes_accounts(h: &mut Host) {
    h.log.let_go("s").unwrap();
    h.log.drain_reports();
    adopt(h);
}
fn holds(h: &mut Host) -> Vec<ActiveHold> {
    let mut reports = h.log.replay("mac".into()).into_iter();
    reports
        .find_map(|report| match report {
            HostReport::TabHolds { holds, .. } => Some(holds),
            _ => None,
        })
        .unwrap()
}
fn owes_nothing_old(h: &mut Host) {
    assert_eq!(h.log.unresolved().next(), None);
    assert_eq!(h.log.taken_late().next(), None);
    let is_old = |r: &HostReport| {
        matches!(
            r,
            HostReport::Taken { .. } | HostReport::Settled { .. } | HostReport::Cleared { .. }
        )
    };
    let reports = h.log.drain_reports();
    assert!(!reports.iter().any(is_old), "{reports:?}");
}

/// The next worker has never heard of the message, and could not confirm it either.
#[test]
fn a_prompt_that_another_account_left_in_the_tab_is_only_a_hold_for_the_next() {
    for was_given_up in [true, false] {
        let mut h = adopted();
        h.tab.swallows = true;
        assert_eq!(h.send("a"), busy(BusyState::Typing));
        if was_given_up {
            h.tab.blind = true;
            h.seconds(20);
            h.tab.blind = false;
        }
        let left = h.tab.pastes.last().unwrap().clone();
        changes_accounts(&mut h);
        let dirty = ActiveHold::Dirty {
            key: AttemptKey {
                session: "s".into(),
                attempt: "a".into(),
            },
        };
        owes_nothing_old(&mut h);
        assert_eq!(holds(&mut h), [dirty], "given up: {was_given_up}");

        // The person sends it after all.
        h.tab.composer.clear();
        h.hook(&left);
        owes_nothing_old(&mut h);
        h.report(Status::Working);
        h.report(Status::Done);
        h.seconds(5);
        owes_nothing_old(&mut h);
        assert_eq!(holds(&mut h), []);
        assert!(h.s().gate_open());
    }
}

#[test]
fn an_answer_that_another_account_waits_for_is_not_given_to_the_next() {
    let mut h = adopted();
    h.tab.swallows = true;
    h.send("a");
    h.tab.blind = true;
    h.seconds(20);
    h.tab.blind = false;
    h.tab.composer.clear();
    // It takes a second look.
    assert_eq!(h.settle(settle()), None);
    changes_accounts(&mut h);
    h.seconds(5);
    owes_nothing_old(&mut h);
}

#[test]
fn a_composer_that_is_not_empty_is_told_only_while_the_worker_has_the_agent() {
    let mut h = adopted();
    h.tab.menu = true;
    assert_eq!(h.send("a"), busy(BusyState::Composer));
    let refusal = |refused| HostReport::ComposerRefusal {
        session: "s".into(),
        refused,
    };
    assert_eq!(h.log.drain_reports(), [refusal(true)]);
    h.log.let_go("s").unwrap();
    let nobody = HostReport::ComposerRefusals {
        host: "mac".into(),
        sessions: vec![],
    };
    assert_eq!(h.log.refusals("mac".into()), nobody);
    h.tab.menu = false;
    h.seconds(5);
    assert!(!h.s().is_refused());
    assert_eq!(h.log.drain_reports(), []);
}
