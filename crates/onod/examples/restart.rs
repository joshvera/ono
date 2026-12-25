//! Spock stdio adapter for drive/restart.spock. The state is what the host was told and did,
//! and the answers of onod's own calls.
#[path = "../tests/common/mod.rs"]
mod common;
use common::*;
use ono_harnesses::{Moment, event::*};
use ono_rex::{RecordId, Status};
use onod::{
    config::{Config, HarnessConfig},
    delivery::Unrest,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufRead},
    os::unix::fs::PermissionsExt,
};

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

#[derive(Serialize, Clone, Default)]
struct View {
    turn: bool,
    job: bool,
    asks: bool,
    draft: bool,
    prompted: bool,
    held: bool,
    moved: bool,
    written: bool,
    hooked: bool,
    elsewhere: bool,
    look: u8,
    refused: bool,
    answer: u8,
    told: bool,
}

const CONVERSATION: &str = "c";
const HOOKS: &str = "ono hook --harness claude --event Stop";

struct Driver {
    host: Host,
    seen: View,
}

impl Driver {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let mut host = Host::new(Harness::Claude);
        host.report(Status::Idle);
        let conversation = serde_json::from_value(serde_json::json!({
            "id": CONVERSATION, "transcript": host.dir.0.join("transcript.jsonl"),
        }))?;
        host.log
            .converse("s", conversation, &Moment::Start, false)?;
        host.log.drain_reports();
        // What an open needs: the hooks, and the program on the PATH.
        fs::write(host.dir.0.join("hooks.json"), HOOKS)?;
        let program = host.dir.0.join("claude");
        fs::write(&program, "#!/bin/sh\n")?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let seen = View {
            hooked: true,
            ..View::default()
        };
        Ok(Self { host, seen })
    }

    fn readies(&self) -> usize {
        let events = self.host.s().events().iter();
        events.filter(|e| e.event == Lifecycle::Ready).count()
    }

    fn step(&mut self, action: &str) -> Result<&'static str, Box<dyn std::error::Error>> {
        let mut next = View {
            look: 0,
            refused: false,
            answer: 0,
            told: false,
            ..self.seen.clone()
        };
        let h = &mut self.host;
        match action {
            "person_prompts" if !next.turn && !next.held => {
                h.tab.composer.clear();
                h.hook("go on");
                h.report(Status::Working);
                (next.turn, next.prompted, next.draft) = (true, true, false);
            }
            "turn_ends" if next.turn => {
                let stopped = Moment::Stopped { background: false };
                h.log.hook("s", stopped, None, &mut h.tab, &h.time)?;
                h.report(Status::Done);
                next.turn = false;
            }
            "job_starts" if !next.job => {
                h.queue(RecordId::Named("shell".into()), Status::Working);
                h.flush();
                next.job = true;
            }
            "job_ends" if next.job => {
                h.queue(RecordId::Named("shell".into()), Status::Done);
                h.flush();
                next.job = false;
            }
            "a_question_opens" if !next.asks => {
                let kind = "permission".into();
                h.queue(RecordId::Named("ask".into()), Status::Blocked { kind });
                h.flush();
                next.asks = true;
            }
            "the_question_is_answered" if next.asks => {
                h.queue(RecordId::Named("ask".into()), Status::Done);
                h.flush();
                next.asks = false;
            }
            "person_types" if !next.draft => {
                h.tab.composer = "half a thought".into();
                next.draft = true;
            }
            "person_clears" if next.draft => {
                h.tab.composer.clear();
                next.draft = false;
            }
            "five_seconds" => {
                h.time.0 += 5000;
                next.prompted = false;
            }
            "hold" if !next.held => {
                h.log.hold_for_restart("s", true)?;
                next.held = true;
            }
            "release" if next.held => {
                let before = self.readies();
                self.host.log.hold_for_restart("s", false)?;
                next.told = self.readies() > before;
                next.held = false;
            }
            "deliver" if next.held && !next.turn && !next.job && !next.asks && !next.draft => {
                let held = DeliveryResult::Busy {
                    state: BusyState::Closing,
                };
                next.answer = u8::from(h.send("a") == held);
            }
            "look_at_the_tab" => {
                next.look = match h.log.unrest("s", &mut h.tab, &h.time)? {
                    None => 1,
                    Some(Unrest::Busy(BusyState::Working)) => 2,
                    Some(Unrest::Composer | Unrest::Busy(BusyState::Composer)) => 3,
                    Some(Unrest::JustPrompted) => 4,
                    Some(Unrest::Busy(BusyState::Blocked)) => 5,
                    Some(other) => return Err(format!("unexpected: {other}").into()),
                };
            }
            "conversation_moves" if !next.moved => {
                let records = h.dir.0.join("sessions");
                fs::create_dir_all(&records)?;
                let pid = std::process::id();
                let record = serde_json::json!({
                    "pid": pid, "sessionId": CONVERSATION, "parkedJobId": "3342c65f",
                });
                fs::write(records.join(format!("{pid}.json")), record.to_string())?;
                next.moved = true;
            }
            "transcript_is_written" if !next.written => {
                fs::write(h.dir.0.join("transcript.jsonl"), "{}\n")?;
                next.written = true;
            }
            "transcript_is_deleted" if next.written => {
                fs::remove_file(h.dir.0.join("transcript.jsonl"))?;
                next.written = false;
            }
            "settings_are_rewritten" => {
                next.hooked = !next.hooked;
                let text = if next.hooked { HOOKS } else { "{}" };
                fs::write(h.dir.0.join("hooks.json"), text)?;
            }
            "hooks_are_installed_elsewhere" => next.elsewhere = !next.elsewhere,
            "may_restart" => {
                let dir = h.dir.0.clone();
                let entry = HarnessConfig {
                    config_dir: if next.elsewhere {
                        dir.join("other")
                    } else {
                        dir.clone()
                    },
                    hooks: dir.join("hooks.json"),
                };
                let config = Config {
                    harnesses: [("claude".to_owned(), entry)].into(),
                    path: Some(dir.display().to_string()),
                    ..Config::default()
                };
                next.refused = h.s().reopen_refusal(&config).is_some();
            }
            _ => return Ok("refused"),
        }
        self.seen = next;
        Ok("took")
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut driver = Driver::new()?;
    for line in io::stdin().lock().lines() {
        let outcome = match serde_json::from_str(&line?)? {
            Request::Quit => break,
            Request::Reset => {
                driver = Driver::new()?;
                "took"
            }
            Request::Step { action } => {
                driver.step(action.rsplit("::").next().unwrap_or(&action))?
            }
        };
        let state = driver.seen.clone();
        println!("{}", serde_json::to_string(&Reply { outcome, state })?);
    }
    Ok(())
}
