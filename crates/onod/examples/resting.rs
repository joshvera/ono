//! Spock stdio adapter for drive/resting.spock. Rex, the clock and Claude Code are simulated, and
//! hooks come in the order in which `Engine::hook` passes them on. What the log knows of doubt is
//! not in the state, only what follows from it.
#[path = "../tests/common/mod.rs"]
mod common;
use common::*;
use ono_harnesses::{Moment, event::*};
use ono_rex::{Change, RecordId, Removal, Status};
use onod::delivery::{Slot, Unrest};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead};

type Failure = Box<dyn std::error::Error>;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Request {
    Reset,
    Step {
        action: String,
        #[serde(default)]
        args: Vec<Argument>,
    },
    Quit,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(untagged)]
enum Argument {
    Is(bool),
    Says(Says),
    Tasks(Tasks),
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
enum Says {
    Idle,
    Rests,
    Counts,
    Works,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
enum Tasks {
    Jobs,
    Subagent,
    Unknown,
}

/// IDs that Claude Code gave to such tasks.
const SHELL: &str = "b71sqdh6s";
const MCP_TASK: &str = "k4g2knq6r";
const SUBAGENT: &str = "a0e955207acd75bfe";

impl Tasks {
    fn records(self) -> &'static [&'static str] {
        match self {
            Self::Jobs => &[SHELL, MCP_TASK],
            Self::Subagent => &[SHELL, MCP_TASK, SUBAGENT],
            Self::Unknown => &[SHELL],
        }
    }
}

#[derive(Serialize)]
struct Reply {
    outcome: &'static str,
    state: View,
}

#[derive(Serialize, Clone, Copy, PartialEq)]
enum Attempt {
    Free,
    Sent,
    Unread,
    Taken,
}

#[derive(Serialize, Clone, Copy)]
enum Answer {
    Silence,
    Typed,
    Busy,
    Pressed,
    Refused,
}

#[derive(Serialize, Clone)]
struct View {
    turn: bool,
    gate: bool,
    slot: Attempt,
    answer: Answer,
    began: bool,
    goes_on: bool,
    ended: bool,
    ready: bool,
    linked: bool,
    keeps_the_tab: bool,
    stopped: bool,
}

struct Driver {
    host: Host,
    /// The last thing that Rex has said, and whether onod has yet to hear of it.
    said: Says,
    is_late: bool,
    tasks: Tasks,
    /// Claude Code's ID of the last prompt.
    native: Option<String>,
    count: usize,
    seen: View,
}

impl Driver {
    /// The first turn may be over already, but for a shell.
    fn new(beside_shells: bool) -> Self {
        let mut host = Host::new(Harness::Claude);
        host.report(Status::Idle);
        for id in Tasks::Jobs.records() {
            host.queue(RecordId::Named((*id).into()), Status::Working);
        }
        host.flush();
        if beside_shells {
            host.report(Status::Working);
            host.report(Status::Resting);
        }
        let mut driver = Self {
            host,
            said: if beside_shells {
                Says::Rests
            } else {
                Says::Idle
            },
            is_late: false,
            tasks: Tasks::Jobs,
            native: None,
            count: 0,
            seen: View {
                turn: false,
                gate: true,
                slot: Attempt::Free,
                answer: Answer::Silence,
                began: false,
                goes_on: false,
                ended: false,
                ready: false,
                linked: false,
                keeps_the_tab: false,
                stopped: false,
            },
        };
        driver.look(Answer::Silence, false, driver.events(), driver.links());
        driver
    }

    fn events(&self) -> usize {
        self.host.s().events().len()
    }

    fn links(&self) -> usize {
        self.host.s().links().count()
    }

    /// What onod shows now, with what it has said since there were so many events and links.
    fn look(&mut self, answer: Answer, keeps_the_tab: bool, events: usize, links: usize) {
        let s = self.host.s();
        let news = || s.events().iter().skip(events).map(|e| &e.event);
        self.seen = View {
            turn: s.turn().is_some(),
            gate: s.gate_open(),
            slot: match s.slot() {
                Slot::Free => Attempt::Free,
                Slot::Submitted { after: None, .. } => Attempt::Unread,
                Slot::Submitted { .. } => Attempt::Taken,
                _ => Attempt::Sent,
            },
            answer,
            began: news().any(|e| matches!(e, Lifecycle::Working)),
            goes_on: news().any(|e| matches!(e, Lifecycle::Continued { .. })),
            ended: news().any(|e| matches!(e, Lifecycle::TurnEnded { .. })),
            ready: news().any(|e| matches!(e, Lifecycle::Ready)),
            linked: self.links() > links,
            keeps_the_tab,
            stopped: s.turn().and_then(|turn| s.stop_answer(turn)) == Some(StopResult::Sent),
        };
    }

    fn queue(&mut self, says: Says, status: Status) {
        self.host.queue(RecordId::Main, status);
        self.said = says;
        self.is_late = true;
    }

    /// One by one, and never by way of records that would open the gate for a moment.
    fn change_records(&mut self, to: Tasks) {
        let (before, after) = (self.tasks.records(), to.records());
        for id in before.iter().filter(|id| !after.contains(id)) {
            let record = RecordId::Named((*id).into());
            self.host.tab.records.remove(&record);
            let why = Removal::Cleared;
            let gone = Change::Removed { record, why };
            self.host.tab.pending.push_back(gone);
        }
        for id in after.iter().rev().filter(|id| !before.contains(id)) {
            let record = RecordId::Named((*id).into());
            self.host.queue(record, Status::Working);
        }
        self.tasks = to;
        self.host.flush();
    }

    /// Whether Rex can say this now.
    fn may_say(&self, says: Says) -> bool {
        !self.is_late && (self.said == Says::Works) != (says == Says::Works)
    }

    fn hook(&mut self, moment: Moment, text: Option<&str>, is_read: bool) -> Result<(), Failure> {
        let h = &mut self.host;
        h.tab.timeout = !is_read;
        h.log.hook("s", moment, text, &mut h.tab, &h.time)?;
        h.tab.timeout = false;
        Ok(())
    }

    /// The next prompt has an ID of its own, unless Claude Code keeps it.
    fn names_prompt(&mut self) -> String {
        self.count += 1;
        let native = format!("p{}", self.count);
        self.native = Some(native.clone());
        native
    }

    fn step(&mut self, action: &str, args: &[Argument]) -> Result<bool, Failure> {
        let (events, links) = (self.events(), self.links());
        let is_free = self.seen.slot == Attempt::Free;
        let is_sent = self.seen.slot == Attempt::Sent;
        let rests = matches!(self.said, Says::Rests | Says::Counts) && !self.is_late;
        let mut answer = Answer::Silence;
        let mut keeps_the_tab = false;
        match (action, args) {
            ("rex_says" | "rex_will_say", [Argument::Says(says)]) if self.may_say(*says) => {
                self.queue(
                    *says,
                    match says {
                        Says::Idle => Status::Done,
                        Says::Rests => Status::Resting,
                        Says::Counts => Status::RestingBeside { tasks: 2 },
                        Says::Works => Status::Working,
                    },
                );
                if action == "rex_says" {
                    self.host.flush();
                }
            }
            ("the_report_comes", []) if self.is_late => self.host.flush(),
            ("records_change", [Argument::Tasks(to)])
                if !self.is_late && !is_sent && self.tasks != *to =>
            {
                self.change_records(*to)
            }
            ("person_clears", []) if rests && is_free && self.seen.gate => {
                self.queue(Says::Idle, Status::Idle);
                self.host.flush();
            }
            ("person_prompts", [Argument::Is(is_read)]) if !is_sent => {
                let native = self.names_prompt();
                self.host.log.prompted("s", &native)?;
                self.hook(Moment::Prompt, Some("a person's"), *is_read)?;
            }
            ("a_job_prompts", [Argument::Is(is_read)]) => {
                let native = self.names_prompt();
                self.host.log.unprompted("s", Some(&native))?;
                self.hook(Moment::AgentPrompt, None, *is_read)?;
            }
            ("persons_prompt_is_kept", []) if !is_sent => {
                let Some(native) = self.native.clone() else {
                    return Ok(false);
                };
                self.host.log.prompted("s", &native)?;
                self.hook(Moment::Prompt, Some("a person's"), true)?;
            }
            ("prompt_is_refused", []) if is_sent && self.said == Says::Works => {
                let native = self.names_prompt();
                let text = self.host.tab.pastes.last().ok_or("no paste")?.clone();
                self.host.log.prompted("s", &native)?;
                self.host.tab.upon_read = Some(Status::Done);
                self.said = Says::Idle;
                self.hook(Moment::Prompt, Some(&text), true)?;
            }
            ("prompt_is_taken" | "prompt_is_kept", [Argument::Is(is_read)]) if is_sent => {
                let native = match action {
                    "prompt_is_taken" => self.names_prompt(),
                    _ => match self.native.clone() {
                        Some(native) => native,
                        None => return Ok(false),
                    },
                };
                let text = self.host.tab.pastes.last().ok_or("no paste")?.clone();
                self.host.log.prompted("s", &native)?;
                self.hook(Moment::Prompt, Some(&text), *is_read)?;
            }
            ("deliver", []) if is_free => {
                self.count += 1;
                let pastes = self.host.tab.pastes.len();
                self.host.send(&format!("a{}", self.count));
                answer = if self.host.tab.pastes.len() > pastes {
                    Answer::Typed
                } else {
                    Answer::Busy
                };
            }
            ("stop_comes", []) => {
                let Some(turn) = self.host.s().turn().map(str::to_owned) else {
                    return Ok(false);
                };
                let h = &mut self.host;
                let escapes = h.tab.escapes;
                h.log.stop(&stop(&turn), &mut h.tab, &h.time)?;
                answer = if h.tab.escapes > escapes {
                    Answer::Pressed
                } else {
                    Answer::Refused
                };
            }
            ("time_passes", [Argument::Is(half)]) if !is_sent => {
                self.host.tick(if *half { 2_500 } else { 5_000 })
            }
            ("person_drafts", []) if is_free && self.host.tab.composer.is_empty() => {
                self.host.tab.composer = "a draft".into();
            }
            ("person_deletes_that", []) if is_free && !self.host.tab.composer.is_empty() => {
                self.host.tab.composer.clear();
            }
            ("onod_loses_rex", []) if is_free => {
                self.host.log.gap("s")?;
                self.host.tab.pending.clear();
                self.host.read();
            }
            ("onod_starts_again", []) if is_free => {
                let host = std::mem::replace(&mut self.host, Host::new(Harness::Claude));
                self.host = host.reopen();
                self.host.tab.pending.clear();
                self.host.read();
                self.native = None;
            }
            ("looks_whether_to_close", []) if is_free => {
                let h = &mut self.host;
                let found = h.log.unrest("s", &mut h.tab, &h.time)?;
                keeps_the_tab = found == Some(Unrest::Background);
            }
            _ => return Ok(false),
        }
        self.is_late = !self.host.tab.pending.is_empty();
        self.look(answer, keeps_the_tab, events, links);
        Ok(true)
    }
}

fn main() -> Result<(), Failure> {
    let beside_shells = std::env::args().any(|arg| arg == "beside_shells");
    let mut driver = Driver::new(beside_shells);
    for line in io::stdin().lock().lines() {
        let took = match serde_json::from_str(&line?)? {
            Request::Quit => break,
            Request::Reset => {
                driver = Driver::new(beside_shells);
                true
            }
            Request::Step { action, args } => {
                driver.step(action.rsplit("::").next().unwrap_or(&action), &args)?
            }
        };
        let reply = Reply {
            outcome: if took { "took" } else { "refused" },
            state: driver.seen.clone(),
        };
        println!("{}", serde_json::to_string(&reply)?);
    }
    Ok(())
}
