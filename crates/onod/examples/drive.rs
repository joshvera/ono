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
        pastes: u32,
        enters: u32,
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
        closing: bool,
        waiting: bool,
        ended: bool,
        ready: bool,
        stranded: bool,
        answer: u8,
        working: bool,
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
        Self { host, answer: 0 }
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
                    answer,
                    pastes: h.tab.pastes.len() as u32,
                    enters: h.tab.enters,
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
            "closing" => View::Closing {
                closing: s.closing(),
                waiting: s.absence_since().is_some() && !s.ended(),
                ended: s.ended(),
                ready,
                stranded: s
                    .events()
                    .iter()
                    .any(|e| matches!(e.event, Lifecycle::Ended { stranded: true, .. })),
                answer,
                working,
            },
            _ => unreachable!(),
        }
    }
    fn step(mut self, action: &str) -> (Self, &'static str) {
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
            "paste" if s.receipt(&key()).is_none() => self.answer = answer(h.send("a")),
            "retry" if s.receipt(&key()).is_some() => self.answer = answer(h.send("a")),
            "busy" if s.slot() != &Slot::Free => self.answer = answer(h.send("b")),
            "hook_arrives" if typing => {
                h.take();
            }
            "wrong_hook" if typing => {
                h.hook("[ono [\"m\",\"b\"]]\nlate");
            }
            "unmarked_hook_arrives" if typing => {
                h.hook("person");
            }
            "press_enter" if typing && h.tab.enters < 2 => {
                h.tick(if h.tab.enters == 0 { 200 } else { 5000 })
            }
            "dialog_before_enter" if typing && h.tab.enters < 2 => {
                h.queue(RecordId::Main, Status::Blocked { kind: "ask".into() });
                h.tick(5000)
            }
            "give_up" if typing && h.tab.enters == 2 => h.tick(5000),
            "settle_arrives" if matches!(s.slot(), Slot::Unconfirmed(_)) => {
                h.log.settle(settle()).unwrap();
            }
            "clear_arrives" | "wrong_clear"
                if matches!(s.slot(), Slot::Dirty(_) | Slot::Submitted { .. }) =>
            {
                h.log
                    .clear(clear(if a == "clear_arrives" { "a" } else { "b" }))
                    .unwrap();
            }
            "hear_report" if submitted && !working => h.report(Status::Working),
            "confirm_working" if typing => {
                h.queue(RecordId::Main, Status::Working);
                h.take();
            }
            "boot_onod" if typing => {
                self.host = self.host.reopen();
                self.host.read()
            }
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
            "wait_runs_out" | "behind" if s.absence_since().is_some() && !s.ended() => {
                h.tab.seq = 1;
                h.tab.processed = u64::from(a == "wait_runs_out");
                h.tick(120000)
            }
            "turn_starts" if !s.ended() && !working && !s.closing() => h.report(Status::Working),
            "late_wipe" if s.hold().is_some() && s.may_wipe() => {
                h.queue(RecordId::Main, Status::Working);
                h.tick(1);
            }
            "onod_wipes" if s.hold().is_some() => h.tick(1),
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
            "return_working" if s.closing() && !working => {
                h.tab.missing = false;
                h.queue(RecordId::Main, Status::Working);
                h.tab.pending.clear();
                h.read();
            }
            "break_stream" if s.absence_since().is_some() => {
                h.log.gap("s").unwrap();
                h.tab.missing = true;
                h.tab.seq = 0;
                h.tab.processed = 0;
                h.time.0 += 120000;
                h.read();
            }
            "handle_window_event" if !s.ended() && !s.closing() => {
                h.log.change("s", Change::Hidden).unwrap()
            }
            "read_finds_the_tab" if s.closing() => {
                h.tab.missing = false;
                h.read()
            }
            "reconnect" if !s.ended() => {
                h.log.gap("s").unwrap();
                h.tab.seq = 0;
                h.tab.processed = 0;
                h.tab.missing = true;
                h.read()
            }
            "handle_block_closed" if !s.ended() => h.log.change("s", Change::BlockClosed).unwrap(),
            "delivery" if s.closing() || s.ended() => self.answer = answer(h.send("a")),
            _ => return (self, "refused"),
        }
        (self, "took")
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
