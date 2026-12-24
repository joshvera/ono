//! Spock stdio adapter. Only the environment and the last API answer live here.
#[path = "../tests/common/mod.rs"]
mod common;
use common::*;
use ono_harnesses::event::*;
use ono_rex::{Change, RecordId, Status};
use onod::delivery::{Receipt, Slot};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Request {
    Reset,
    Step { action: String },
    Quit,
}

#[derive(Serialize)]
struct Reply {
    outcome: &'static str,
    state: View,
}
#[derive(Serialize)]
#[serde(untagged)]
enum View {
    Holds {
        held: bool,
        ready: bool,
        answer: u8,
        pasted: bool,
        working: bool,
        fresh: bool,
        allowed: bool,
    },
    Link {
        submitted: bool,
        typing: bool,
        working: bool,
        waiting: bool,
        linked: bool,
        known: bool,
    },
    Delivery {
        slot: u8,
        attempt: bool,
        receipt: u8,
        answer: u8,
        composer: u8,
        refused: bool,
        pastes: u32,
        enters: u32,
        frees: bool,
        turn_seen: bool,
        resent: u8,
        linked: bool,
        working: bool,
    },
    Stop {
        working: bool,
        blocked: bool,
        answer: u8,
        escapes: u32,
        retired: bool,
        stored: u8,
        reported: bool,
    },
    Composer {
        working: bool,
        held: bool,
        allowed: bool,
        wipes: u32,
        escapes: u32,
        answer: u8,
        ready: bool,
    },
    Closing {
        there: bool,
        moving: bool,
        home: u8,
        known_home: u8,
        late: u8,
        working: bool,
        closing: bool,
        waiting: bool,
        heard: bool,
        quiet: u64,
        ended: bool,
        reason: u8,
        ready: bool,
        stranded: bool,
        answer: u8,
    },
}
fn answer(d: DeliveryResult) -> u8 {
    match d {
        DeliveryResult::Delivered => 1,
        DeliveryResult::Busy { state } => match state {
            BusyState::Typing => 2,
            BusyState::Submitted => 3,
            BusyState::Dirty => 4,
            BusyState::Unconfirmed => 5,
            BusyState::Closing => 6,
            BusyState::Held => 7,
            BusyState::RexUnavailable => 8,
            BusyState::Working => 9,
            BusyState::Blocked => 10,
            BusyState::Starting => 11,
            BusyState::Composer => 13,
        },
        DeliveryResult::SessionEnded => 12,
    }
}
fn stop_answer(r: StopResult) -> u8 {
    match r {
        StopResult::Sent => 1,
        StopResult::Uncertain => 2,
        StopResult::AlreadyOver => 3,
        StopResult::Lost => 4,
        StopResult::Blocked => 5,
        StopResult::Unavailable => 6,
    }
}
struct Driver {
    host: Host,
    answer: u8,
    moving: bool,
    /// The kind of event that Rex has sent and onod has not handled.
    late: u8,
    /// Whether another attempt was sent back to the person, or typed.
    resent: u8,
}
/// The agent takes our text, with something of the person's before it.
fn takes_ours(h: &mut Host) {
    if h.tab.composer == typed_text("a") {
        h.tab.composer.clear();
    }
    h.hook(&format!("x{}", typed_text("a")));
}
fn first(h: &Host) -> String {
    h.s()
        .events()
        .iter()
        .find(|e| e.event == Lifecycle::Working)
        .map(|e| e.id.clone())
        .unwrap_or_default()
}
impl Driver {
    fn new(model: &str) -> Self {
        let mut host = Host::new(if model == "delivery" || model == "links" {
            Harness::Pi
        } else {
            Harness::Claude
        });
        host.report(if model == "stop" || model == "composer" {
            Status::Working
        } else {
            Status::Idle
        });
        if model == "links" {
            host.send("a");
        }
        Self {
            host,
            answer: 0,
            moving: false,
            late: 0,
            resent: 0,
        }
    }
    fn view(&self, model: &str) -> View {
        let h = &self.host;
        let s = h.s();
        let working = s.turn().is_some();
        let answer = self.answer;
        let escapes = h.tab.escapes;
        let ready = s.gate_open();
        match model {
            "holds" => View::Holds {
                held: s.hold().is_some(),
                ready,
                answer,
                pasted: !h.tab.pastes.is_empty(),
                working,
                allowed: s.may_wipe(),
                fresh: s.hold().is_some_and(|id| {
                    s.events()
                        .iter()
                        .rev()
                        .find(|e| matches!(e.event, Lifecycle::TurnEnded { .. }))
                        .is_some_and(|e| e.id == id)
                }),
            },
            "links" => View::Link {
                submitted: matches!(s.slot(), Slot::Submitted { .. }),
                typing: matches!(s.slot(), Slot::Typing { .. }),
                working,
                waiting: s.awaiting_link(),
                linked: s.links().next().is_some(),
                known: matches!(s.slot(), Slot::Submitted { after: Some(_), .. }),
            },
            "delivery" => {
                let (slot, attempt) = match s.slot() {
                    Slot::Free => (0, false),
                    Slot::Typing { key: k, .. } => (1, *k == key()),
                    Slot::Submitted { key: k, .. } => (2, *k == key()),
                    Slot::Unconfirmed(k) => (3, *k == key()),
                    Slot::Dirty(k) => (4, *k == key()),
                };
                let receipt = match s.receipt(&key()) {
                    None => 0,
                    Some(Receipt::Typed) => 1,
                    Some(Receipt::Taken | Receipt::Confirmed { .. }) => 2,
                    Some(Receipt::Abandoned) => 3,
                };
                View::Delivery {
                    slot,
                    attempt,
                    receipt,
                    answer: if answer == 13 { 6 } else { answer },
                    composer: match h.tab.composer.as_str() {
                        "" => 0,
                        text if text == typed_text("a") => 1,
                        _ => 2,
                    },
                    refused: s.is_refused(),
                    pastes: h.tab.pastes.len() as u32,
                    enters: h.tab.enters,
                    frees: s.frees_itself(),
                    turn_seen: s.last_turn(&key()).is_some(),
                    resent: self.resent,
                    linked: s.links().next().is_some(),
                    working,
                }
            }
            "stop" => View::Stop {
                working,
                blocked: s
                    .records()
                    .values()
                    .any(|r| matches!(r.status, Status::Blocked { .. })),
                answer,
                escapes,
                retired: s.turn() != Some(first(h).as_str()),
                stored: s.stop_answer(&first(h)).map_or(0, stop_answer),
                reported: s
                    .events()
                    .iter()
                    .any(|e| e.event == Lifecycle::Working && e.id != first(h)),
            },
            "composer" => View::Composer {
                working,
                held: s.hold().is_some(),
                allowed: s.may_wipe(),
                wipes: h.tab.wipes,
                escapes,
                answer,
                ready,
            },
            "closing" => {
                let end = s.events().iter().find_map(|e| match &e.event {
                    Lifecycle::Ended {
                        reason,
                        stranded,
                        evidence,
                    } => Some((*reason, *stranded, evidence.is_some())),
                    _ => None,
                });
                View::Closing {
                    there: !h.tab.missing,
                    moving: self.moving,
                    home: h.tab.home,
                    known_home: u8::from(s.place().is_some_and(|p| p.tab == tab_in(1).0)),
                    late: self.late,
                    working,
                    closing: s.closing(),
                    waiting: s.absence_since().is_some(),
                    heard: s.block_closed(),
                    quiet: s.quiet_since().map_or(0, |at| (h.time.0 - at) / 1000 + 1),
                    ended: s.ended(),
                    reason: match end {
                        None => 0,
                        Some((EndReason::Normal, _, false)) => 1,
                        Some((EndReason::Crashed, _, false)) => 2,
                        Some((EndReason::Crashed, _, true)) => 3,
                        other => panic!("{other:?}"),
                    },
                    ready,
                    stranded: end.is_some_and(|(_, stranded, _)| stranded),
                    answer,
                }
            }
            _ => unreachable!(),
        }
    }
    fn step(mut self, action: &str) -> (Self, &'static str) {
        if let Some(action) = action.strip_prefix("Closing::") {
            let took = self.close_or_move(action);
            return (self, if took { "took" } else { "refused" });
        }
        let h = &mut self.host;
        let s = h.s();
        let a = action.split_once("::").unwrap().1;
        let typing = matches!(s.slot(), Slot::Typing { .. });
        let working = s.turn().is_some();
        let first = first(h);
        let original = s.turn() == Some(first.as_str());
        let blocked = s
            .records()
            .values()
            .any(|r| matches!(r.status, Status::Blocked { .. }));
        let submitted = matches!(s.slot(), Slot::Submitted { .. });
        if action.starts_with("Tab::") {
            return self.deliver(a);
        }
        if action.starts_with("Holds::") {
            h.log.drain_reports();
            match a {
                "onod_pastes" if h.s().gate_open() => {
                    h.queue(RecordId::Main, Status::Working);
                    h.queue(RecordId::Main, Status::Idle);
                    self.answer = answer(h.send("a"));
                    return (self, "took");
                }
                "boot_interrupted" if !working => {
                    h.log.gap("s").unwrap();
                    h.queue(RecordId::Main, Status::Idle);
                    h.tab.pending.clear();
                    h.read()
                }
                "hold_is_lifted" if h.s().hold().is_some() => {
                    h.log
                        .clear(Clear::Hold(HoldKey {
                            session: "s".into(),
                            hold: h.s().hold().unwrap().into(),
                        }))
                        .unwrap();
                }
                "agent_works" if !working && h.s().hold().is_some() => {
                    h.report(Status::Working);
                    return (self, "took");
                }
                "later_stop" if working && h.s().hold().is_some() => {
                    let turn = h.s().turn().unwrap().to_owned();
                    self.answer = stop_answer(h.stop(&turn));
                    return (self, "took");
                }
                "person_prompts" if h.s().hold().is_some() && !working => {
                    h.report(Status::Working);
                    h.hook("person");
                }
                "turn_is_interrupted" if working => h.report(Status::Idle),
                "clear_hook" if h.s().hold().is_some() => {
                    h.log
                        .hook("s", ono_harnesses::Moment::Clear, None, &mut h.tab, &h.time)
                        .unwrap();
                    return (self, "took");
                }
                "reconnect" => {
                    self.answer = match h.log.replay("host".into()).first() {
                        Some(HostReport::TabHolds { holds, .. }) if holds.is_empty() => 4,
                        Some(HostReport::TabHolds { .. }) => 3,
                        _ => 0,
                    };
                    return (self, "took");
                }
                _ => return (self, "refused"),
            }
            self.answer = match h.log.drain_reports().last() {
                Some(HostReport::TabHold {
                    change: ClearState::Active(ActiveHold::Held { .. }),
                }) => 1,
                Some(HostReport::TabHold {
                    change: ClearState::Freed { .. },
                }) => 2,
                _ => 0,
            };
            return (self, "took");
        }
        match a {
            "our_hook" | "timeout" if typing => {
                h.tab.timeout = a == "timeout";
                h.take();
                h.tab.timeout = false;
            }
            "late_read" if matches!(s.slot(), Slot::Submitted { after: None, .. }) => h.tick(10),
            "other_hook" if s.awaiting_link() => {
                h.hook("person");
            }
            "lose_and_regain_sight" if submitted => {
                h.log.gap("s").unwrap();
                h.read()
            }
            "new_idle" if matches!(s.slot(), Slot::Submitted { after: Some(_), .. }) => {
                h.log.gap("s").unwrap();
                h.queue(RecordId::Main, Status::Idle);
                h.tab.pending.clear();
                h.read();
            }
            "reconnect" if action.starts_with("Link::") => {
                if !working || submitted {
                    return (self, "refused");
                }
                self.host = self.host.reopen();
                self.host.read();
            }
            "hear_report" if submitted && !working => h.report(Status::Working),
            "ask_to_stop" | "lose_reply" | "withdraw" | "stale_stop" => {
                h.tab.lost = a == "lose_reply";
                h.tab.timeout = a == "withdraw";
                self.answer = stop_answer(h.stop(if a == "stale_stop" { "other" } else { &first }));
                h.tab.lost = false;
                h.tab.timeout = false;
            }
            "question_opens" if original && !blocked => {
                h.report(Status::Blocked { kind: "ask".into() })
            }
            "person_answers" if blocked => h.report(Status::Working),
            "newer_working" | "newer_blocked" if original && h.tab.escapes == 0 => {
                h.log.gap("s").unwrap();
                h.queue(
                    RecordId::Main,
                    if a == "newer_working" {
                        Status::Working
                    } else {
                        Status::Blocked { kind: "ask".into() }
                    },
                );
                h.tab.pending.clear();
                h.read()
            }
            "catch_up" if original && h.tab.escapes == 0 => {
                h.queue(RecordId::Main, Status::Done);
                h.queue(RecordId::Main, Status::Working);
                self.answer = stop_answer(h.stop(&first));
            }
            "restart" if h.tab.escapes != 0 => {
                self.host = self.host.reopen();
                self.host.read()
            }
            "turn_is_interrupted" if working => h.report(Status::Idle),
            "press_escape" | "uncertain" if working && h.tab.escapes == 0 => {
                h.tab.lost = a == "uncertain";
                self.answer = stop_answer(h.stop(&first));
                h.tab.lost = false;
            }
            "late_wipe" if s.hold().is_some() && s.may_wipe() => {
                h.queue(RecordId::Main, Status::Working);
                h.tick(1);
                h.tick(2000)
            }
            "onod_wipes" if s.hold().is_some() => {
                h.tick(1);
                h.tick(2000)
            }
            "old_hold" if s.hold().is_some() => {
                h.log
                    .clear(Clear::Hold(HoldKey {
                        session: "s".into(),
                        hold: "old".into(),
                    }))
                    .unwrap();
            }
            "agent_prompts_itself" if s.hold().is_some() => {
                h.log
                    .hook(
                        "s",
                        ono_harnesses::Moment::AgentPrompt,
                        Some("agent"),
                        &mut h.tab,
                        &h.time,
                    )
                    .unwrap();
            }
            _ => return (self, "refused"),
        }
        (self, "took")
    }
}
impl Driver {
    fn deliver(mut self, action: &str) -> (Self, &'static str) {
        let h = &mut self.host;
        let s = h.s();
        let receipt = s.receipt(&key());
        let free = s.slot() == &Slot::Free;
        let typing = matches!(s.slot(), Slot::Typing { .. });
        let submitted = matches!(s.slot(), Slot::Submitted { .. });
        let dirty = matches!(s.slot(), Slot::Dirty(_));
        let unconfirmed = matches!(s.slot(), Slot::Unconfirmed(_));
        let held = dirty || unconfirmed;
        let refused = s.is_refused();
        let given_up = receipt == Some(Receipt::Abandoned);
        let last = s.last_turn(&key());
        let unsent = typing && !h.tab.composer.is_empty();
        match action {
            "paste" | "paste_unsent" if receipt.is_none() && !refused => {
                h.tab.swallows = action == "paste_unsent";
                self.answer = answer(h.send("a"));
                h.tab.swallows = false;
            }
            "draft_refuses" if receipt.is_none() => {
                h.tab.composer = "a draft".into();
                self.answer = answer(h.send("a"));
            }
            "draft_is_deleted" if refused => {
                h.tab.composer.clear();
                h.tick(2000)
            }
            "retry" if receipt.is_some() => self.answer = answer(h.send("a")),
            "busy" if !free => self.answer = answer(h.send("b")),
            "press_enter" if unsent => h.tick(5000),
            "second_enter_is_swallowed" if unsent => {
                h.tab.deaf = true;
                h.tick(5000);
                h.tick(5000);
                h.tab.deaf = false;
            }
            "check_fails" if unsent => {
                h.tab.blind = true;
                h.tick(5000);
                h.tab.blind = false;
            }
            "dialog_before_enter" if unsent => {
                let dialog = || RecordId::Named("dialog".into());
                h.queue(dialog(), Status::Blocked { kind: "ask".into() });
                h.tick(5000);
                h.queue(dialog(), Status::Done);
                h.flush();
            }
            "person_changes_the_text" if unsent => {
                h.tab.composer = "changed".into();
                h.tick(5000)
            }
            "give_up" if typing && !unsent => {
                h.tick(5000);
                h.tick(5000)
            }
            "quoted_marker" if held => {
                let text = typed_text("a");
                h.hook(&format!("{} was that?", text.lines().next().unwrap()));
            }
            "hook_arrives" if typing || held => takes_ours(h),
            "hook_after_the_tab_is_free" if free && given_up && self.resent < 2 => takes_ours(h),
            "confirm_working" if typing => {
                h.queue(RecordId::Main, Status::Working);
                takes_ours(h);
            }
            "unmarked_hook_arrives" if typing => {
                h.hook("person");
            }
            "boot_onod" | "boot_onod_later"
                if if action == "boot_onod" {
                    typing
                } else {
                    held || refused
                } =>
            {
                self.host = self.host.reopen();
                self.host.read()
            }
            "hear_report" if submitted => h.report(Status::Working),
            "own_turn" if held => {
                h.report(Status::Working);
                h.report(Status::Done)
            }
            "person_deletes_the_text" if held && !h.tab.composer.is_empty() => {
                h.tab.composer.clear()
            }
            "look" if held => h.seconds(4),
            "release_arrives" if unconfirmed => {
                let release = Settle {
                    action: SettleAction::Release,
                    ..settle()
                };
                h.settle(release);
            }
            "read_arrives" if unconfirmed => {
                if h.settle(settle()).is_none() {
                    h.tick(1000)
                }
            }
            "wrong_clear" if submitted || dirty => {
                h.clear(clear("b"));
            }
            "clear_arrives" if submitted || dirty => {
                if h.clear(clear("a")).is_none() {
                    h.seconds(3)
                }
            }
            "clear_fails" if dirty && !h.tab.composer.is_empty() => {
                h.tab.stubborn = u32::MAX;
                h.clear(clear("a"));
                h.seconds(60);
                h.tab.stubborn = 0;
            }
            "resend_too_early" if free && given_up && last.is_some() && self.resent == 0 => {
                self.answer = answer(h.deliver(&again("b", Some(0))));
                self.resent = 1;
            }
            "resend" if free && given_up && self.resent < 2 => {
                let attempt = if self.resent == 0 { "b" } else { "c" };
                self.answer = answer(h.deliver(&again(attempt, last)));
                h.take();
                h.report(Status::Working);
                self.resent = 2;
            }
            "resend_of_a_taken_one"
                if free && receipt == Some(Receipt::Taken) && self.resent == 0 =>
            {
                self.answer = answer(h.deliver(&again("b", None)))
            }
            _ => return (self, "refused"),
        }
        (self, "took")
    }
    /// Whether the action was possible.
    fn close_or_move(&mut self, action: &str) -> bool {
        let h = &mut self.host;
        let s = h.s();
        let there = !h.tab.missing;
        let (closing, ended, heard) = (s.closing(), s.ended(), s.block_closed());
        let (waiting, working) = (s.absence_since().is_some(), s.turn().is_some());
        let quiet = s.quiet_since().map_or(0, |at| (h.time.0 - at) / 1000 + 1);
        let at_rest = there && !closing && !ended && self.late == 0;
        let away = closing && !there && self.late == 0;
        let in_a_gap = waiting && !heard;
        let exit = || Change::ChildExited {
            exit_code: 7,
            error: None,
        };
        match action {
            "turn_starts" if at_rest && !working => h.report(Status::Working),
            "turn_ends" if at_rest && working => h.report(Status::Done),
            "program_exits" if at_rest => {
                h.tab.missing = true;
                h.log.change("s", exit(), &h.time).unwrap();
            }
            "handle_window_event" if at_rest => h.log.change("s", Change::Hidden, &h.time).unwrap(),
            "read_finds_the_tab" if closing && there => h.read(),
            "return_working" if closing && there && self.late == 0 && !working => {
                h.queue(RecordId::Main, Status::Working);
                h.tab.pending.clear();
                h.read();
            }
            "person_undoes" if away && in_a_gap => h.tab.missing = false,
            "handle_block_closed"
                if !ended && !self.moving && !heard && self.late == 0 && !(waiting && there) =>
            {
                if there {
                    h.block_closes()
                } else {
                    h.log.change("s", Change::BlockClosed, &h.time).unwrap()
                }
            }
            "person_moves" if there && !ended && !waiting && self.late == 0 => {
                h.block_closes();
                self.moving = true;
            }
            "tab_arrives" if self.moving => {
                self.moving = false;
                self.late = 1;
                h.tab.missing = false;
                h.tab.home = 1 - h.tab.home;
                h.tab.seq += 1;
            }
            "fails_out_of_sight" if away && (self.moving || in_a_gap) => {
                self.moving = false;
                self.late = 2;
                h.tab.seq += 1;
            }
            "hear_arrival" | "hear_exit"
                if self.late == if action == "hear_exit" { 2 } else { 1 } =>
            {
                h.log.change("s", Change::Returned, &h.time).unwrap();
                if self.late == 2 {
                    h.log.change("s", exit(), &h.time).unwrap();
                }
                h.tab.processed = h.tab.seq;
                self.late = 0;
            }
            "second" if away && heard && !(self.moving && quiet == 10) => h.seconds(1),
            "nine_seconds" if away && heard && quiet == 1 => h.seconds(9),
            // The next answer is due before this one can count.
            "second_behind_the_stream" if self.late == 2 && heard => h.seconds(2),
            "second_without_an_answer" if away && quiet != 0 => {
                h.tab.timeout = true;
                h.seconds(1);
                h.tab.timeout = false;
            }
            "skip_a_second" if away && quiet != 0 => h.tick(2000),
            // Just when the next read is due.
            "second_answered_late" if away && quiet != 0 => {
                h.tab.seq += 1;
                h.seconds(1);
                h.tab.processed = h.tab.seq;
                h.seconds(1);
            }
            "reconnect" if !ended => {
                h.log.gap("s").unwrap();
                h.tab.processed = h.tab.seq;
                h.tab.missing = true;
                self.moving = false;
                self.late = 0;
                h.read()
            }
            "reconnect_after_a_move" if at_rest => {
                h.log.gap("s").unwrap();
                h.tab.home = 1 - h.tab.home;
                h.read()
            }
            "break_stream" if away && in_a_gap => {
                h.log.gap("s").unwrap();
                h.time.0 += 120000;
                h.read();
            }
            "behind" if away && in_a_gap => {
                self.late = 3;
                h.tab.seq += 1;
                h.tick(120000)
            }
            "catch_up" if self.late == 3 => {
                self.late = 0;
                h.tab.processed = h.tab.seq;
                h.tick(0)
            }
            "wait_runs_out" if away && waiting => h.tick(120000),
            "delivery" if closing || ended => self.answer = answer(h.send("a")),
            _ => return false,
        }
        true
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let model = std::env::args().nth(1).ok_or("model required")?;
    let mut driver = Driver::new(&model);
    for line in io::stdin().lock().lines() {
        let (next, outcome) = match serde_json::from_str(&line?)? {
            Request::Quit => break,
            Request::Reset => (Driver::new(&model), "took"),
            Request::Step { action } => driver.step(&action),
        };
        driver = next;
        println!(
            "{}",
            serde_json::to_string(&Reply {
                outcome,
                state: driver.view(&model)
            })?
        );
    }
    Ok(())
}
