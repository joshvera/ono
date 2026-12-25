//! Spock stdio adapter for `onod::background`. Rex, the clock, Claude Code's files and the
//! person live here. The processes are real, so the ancestry and the terminals that `onod`
//! judges them by are too.
#[path = "../tests/common/mod.rs"]
mod common;
#[path = "../tests/common/family.rs"]
mod family;
use common::*;
use family::{Family, NESTED, Terminal, hook_of, hosted, kin, nested, run_as_kin};
use ono_harnesses::{Claude, HarnessAdapter, Moment, event::*};
use ono_rex::{Change, RecordId, Report, Status};
use onod::{
    background::{Background, Heard, Sender, latest},
    caller::{self, Roots},
    delivery::{Conversation, Place, Session, Slot},
    names::Names,
    process::ProcessIdentity,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufRead},
    path::PathBuf,
};

const OLD: &str = "0a0a0a0a-1111-4111-8111-111111111111";
const COPY: &str = "0b0b0b0b-2222-4222-8222-222222222222";
const STRANGE: &str = "0c0c0c0c-3333-4333-8333-333333333333";
const RULES: &str = "Keep builds green.";
/// The processes, by their number in the model. A tool's agents have none.
const WHO: [&str; 5] = ["own", "copy", "later", "a tool", "job"];
/// A session that a person has opened with the old conversation too.
const TWIN: &str = "twin";
/// Longer than onod waits for a hook.
const TOO_LONG: u64 = 5001;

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
struct View {
    shown: usize,
    ended: bool,
    slot: u8,
    window: bool,
    due: bool,
    working: bool,
    tied: usize,
    job_is_new: bool,
    believes: bool,
    full: bool,
    file: u8,
    noted: bool,
    elsewhere: bool,
    has_twin: bool,
    twin_is_noted: bool,
    saved: bool,
    resumes: u8,
    other_waits: bool,
    other_is_tied: bool,
    answer: u8,
}

/// Another session, whose tab shows the copy too.
struct Other {
    id: String,
    tab: Rex,
}
struct Driver<'a> {
    family: &'a Family,
    host: Host,
    background: Background,
    other: Option<Other>,
    /// How many messages were typed so far.
    count: u32,
    shown: usize,
    /// The agent has not taken the text yet.
    due: bool,
    job_is_new: bool,
    saved: bool,
    other_waits: bool,
    /// Of the last hook: 0 there was none, 1 accepted, 2 accepted with the assignment, 3 refused.
    answer: u8,
}

fn number(conversation: &str) -> u8 {
    match conversation {
        OLD => 0,
        COPY => 1,
        STRANGE => 2,
        other => panic!("{other}"),
    }
}
fn assignment() -> Assignment {
    Assignment {
        role: Role::Worker,
        project_id: None,
        project_name: None,
        instructions: RULES.into(),
        revision: 1,
    }
}

/// As onod finds it at its start.
fn background(host: &Host) -> Background {
    let state = host.dir.0.join("state");
    fs::create_dir_all(&state).unwrap();
    Background::open(&state).unwrap()
}

impl<'a> Driver<'a> {
    fn new(family: &'a Family) -> Self {
        let host = Host::new(Harness::Claude);
        let mut driver = Self {
            family,
            background: background(&host),
            host,
            other: None,
            count: 0,
            shown: 0,
            due: false,
            job_is_new: false,
            saved: false,
            other_waits: false,
            answer: 0,
        };
        driver.host.report(Status::Idle);
        driver.host.log.assign("s", assignment()).unwrap();
        driver.hook("own", OLD, "SessionStart", "startup");
        driver.answer = 0;
        driver
    }
    fn s(&self) -> &Session {
        self.host.s()
    }
    fn process(&self, name: &str) -> ProcessIdentity {
        ProcessIdentity::of(self.family.pid(name)).unwrap()
    }
    fn transcript(&self, conversation: &str) -> PathBuf {
        let project = self.host.dir.0.join("config/projects/project");
        project.join(format!("{conversation}.jsonl"))
    }

    fn view(&self) -> View {
        let s = self.s();
        let text = self.host.tab.pastes.last();
        let awaits = |text: &String| s.awaits(text, self.host.time.0);
        let other = self.other.as_ref();
        let other = other.map(|other| self.host.log.session(&other.id).unwrap());
        View {
            shown: self.shown,
            ended: s.ended(),
            slot: match s.slot() {
                Slot::Free => 0,
                Slot::Typing { .. } => 1,
                Slot::Submitted { .. } => 2,
                Slot::Unconfirmed(_) => 3,
                Slot::Dirty(_) => 4,
            },
            window: text.is_some_and(awaits),
            due: self.due,
            working: s.turn().is_some(),
            tied: s.background().map_or(0, |tied| {
                WHO.iter()
                    .position(|who| self.process(who) == tied)
                    .unwrap_or(3)
            }),
            job_is_new: self.job_is_new,
            believes: s.context(&Moment::Prompt, false).is_none(),
            full: text.is_some_and(|text| text.contains(RULES)),
            file: number(&s.conversation().unwrap().id),
            noted: s.copy().is_some(),
            elsewhere: s.goes_on_elsewhere(),
            has_twin: self.host.log.session(TWIN).is_ok(),
            twin_is_noted: self
                .host
                .log
                .session(TWIN)
                .is_ok_and(|s| s.copy().is_some()),
            saved: self.saved,
            resumes: number(&latest(s).unwrap().id),
            other_waits: self.other_waits,
            other_is_tied: other.is_some_and(|o| o.background() == Some(self.process("copy"))),
            answer: self.answer,
        }
    }

    /// As `Engine::hook` does it, without the payload's way there and Rex's events.
    fn hook(&mut self, agent: &str, conversation: &str, event: &str, more: &str) {
        let caller = Some(self.process(&format!("{agent}'s hook")));
        let field = match event {
            "SessionStart" => "source",
            "UserPromptSubmit" => "prompt",
            _ => "unused",
        };
        let transcript = self.transcript(conversation);
        let payload = serde_json::json!({
            "hook_event_name": event,
            "session_id": conversation,
            "transcript_path": transcript,
            field: more,
        });
        let claude = Claude::default();
        let payload = serde_json::to_vec(&payload).unwrap();
        let hook = claude.parse_hook(event, &payload).unwrap();
        let (moment, prompt) = (claude.moment(&hook), claude.submitted_prompt(&hook));
        let host = &mut self.host;
        let mut roots = Roots::new();
        if !host.s().ended() {
            let own = ProcessIdentity::of(self.family.pid("own")).unwrap();
            roots.insert("s".into(), own);
        }
        let found = match caller::session_of(caller, &roots) {
            Ok(id) => Some((id.to_owned(), Sender::Tab)),
            Err(_) => {
                let heard = Heard {
                    caller,
                    origin: hook.origin(),
                    conversation,
                    prompt,
                    at: host.time.0,
                };
                self.background.find(&mut host.log, &heard).unwrap().sender
            }
        };
        self.answer = 3;
        let Some((id, sender)) = found else {
            return;
        };
        if sender
            .refusal(host.log.session(&id).unwrap(), &moment)
            .is_some()
        {
            return;
        }
        let tab = match &mut self.other {
            Some(other) if other.id == id => &mut other.tab,
            _ => &mut host.tab,
        };
        let log = &mut host.log;
        let typed = log
            .hook(&id, moment.clone(), prompt, tab, &host.time)
            .unwrap();
        sender.settle(log, &id, &moment, typed).unwrap();
        let conversation = Conversation {
            id: conversation.into(),
            transcript: Some(transcript),
        };
        log.converse(&id, conversation, &moment, typed).unwrap();
        let session = log.session(&id).unwrap();
        self.answer = 1;
        if let Some(assignment) = session.context(&moment, typed) {
            let injection = session.injection(assignment);
            log.injected(&injection).unwrap();
            self.answer = 2;
        }
    }
    fn prompt(&mut self, agent: &str, conversation: &str, prompt: &str) {
        self.hook(agent, conversation, "UserPromptSubmit", prompt);
    }
    /// The agent that the tab shows, and its conversation.
    fn agent(&self) -> (&'static str, &'static str) {
        let conversation = if self.shown == 0 { OLD } else { COPY };
        (WHO[self.shown], conversation)
    }
    /// Something is added to the conversation that the tab shows.
    fn writes(&mut self) {
        if self.shown != 0 {
            let path = self.transcript(COPY);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "{}\n").unwrap();
            self.saved = true;
        }
    }
    /// A whole turn that a person starts.
    fn persons_turn(&mut self) {
        let is_open = !self.s().ended();
        if is_open {
            self.host.report(Status::Working);
        }
        self.writes();
        let (agent, conversation) = self.agent();
        self.prompt(agent, conversation, "a person's");
        if is_open {
            self.host.report(Status::Done);
        }
    }
    fn is_moved(&mut self) {
        let job = self.host.dir.0.join("config/jobs").join(&COPY[..8]);
        fs::create_dir_all(&job).unwrap();
        let state = serde_json::json!({ "sessionId": COPY, "movedFromSessionId": OLD });
        fs::write(job.join("state.json"), state.to_string()).unwrap();
        self.shown = 1;
        self.answer = 0;
    }
    fn ends(&mut self) {
        let exit = Change::ChildExited {
            exit_code: 0,
            error: None,
        };
        self.host.log.change("s", exit, &self.host.time).unwrap();
        self.answer = 0;
    }
    fn mail(&mut self, session: &str) -> Delivery {
        self.count += 1;
        Delivery {
            session: session.into(),
            ..mail(&format!("a{}", self.count))
        }
    }

    fn twin_opens(&mut self) {
        self.place(TWIN);
        let conversation = Conversation {
            id: OLD.into(),
            transcript: Some(self.transcript(OLD)),
        };
        let log = &mut self.host.log;
        log.converse(TWIN, conversation, &Moment::Start, false)
            .unwrap();
        self.answer = 0;
    }
    fn place(&mut self, id: &str) {
        let place = Place {
            tab: tab_in(0).0,
            ..self.s().place().unwrap().clone()
        };
        let log = &mut self.host.log;
        log.place(id, Harness::Claude, "boot", place, Names::default())
            .unwrap();
    }
    fn other_reports(&mut self, status: Status) {
        let Some(Other { id, tab }) = &mut self.other else {
            return;
        };
        tab.stamp += 1;
        let report = Report {
            status,
            updated_at: tab.stamp,
        };
        tab.records.insert(RecordId::Main, report.clone());
        tab.reporters.insert(RecordId::Main, None);
        let change = Change::Reported {
            record: RecordId::Main,
            report,
            reporter: None,
        };
        self.host.log.change(id, change, &self.host.time).unwrap();
    }
    fn other_delivers(&mut self) {
        let id = format!("t{}", self.count);
        self.place(&id);
        let log = &mut self.host.log;
        log.assign(&id, assignment()).unwrap();
        let tab = Rex {
            harness: Some(Harness::Claude),
            ..Rex::default()
        };
        let mail = self.mail(&id);
        self.other = Some(Other { id, tab });
        self.other_reports(Status::Idle);
        let other = self.other.as_mut().unwrap();
        let answer = self
            .host
            .log
            .deliver(&mail, &mut other.tab, &self.host.time);
        assert_eq!(answer.unwrap(), busy(BusyState::Typing));
        self.other_waits = true;
        self.answer = 0;
    }
    fn other_takes_it(&mut self) {
        let text = self.other.as_ref().unwrap().tab.pastes.last().unwrap();
        let text = text.clone();
        self.writes();
        self.other_reports(Status::Working);
        self.prompt("copy", COPY, &text);
        self.other_reports(Status::Done);
        self.other_waits = false;
    }

    fn step(&mut self, action: &str) -> &'static str {
        let action = action.split_once("::").unwrap().1;
        let v = self.view();
        let rests = !v.due && !v.working && !v.other_waits;
        let is_free = rests && v.slot == 0;
        let text = self.host.tab.pastes.last().cloned().unwrap_or_default();
        let may_move =
            is_free && !v.ended && v.shown == 0 && v.tied == 0 && !v.saved && !v.other_is_tied;
        match action {
            "onod_delivers" if is_free && !v.ended => {
                let mail = self.mail("s");
                assert_eq!(self.host.deliver(&mail), busy(BusyState::Typing));
                self.due = true;
                self.answer = 0;
            }
            "agent_takes_it" | "agent_takes_it_and_its_hook_goes_missing" if v.due => {
                self.due = false;
                self.answer = 0;
                self.writes();
                self.host.report(Status::Working);
                if action == "agent_takes_it" {
                    let (agent, conversation) = self.agent();
                    self.prompt(agent, conversation, &text);
                }
            }
            "turn_ends" if v.working => {
                self.host.report(Status::Done);
                self.answer = 0;
            }
            "window_closes" if v.working && v.window => {
                self.host.time.0 += TOO_LONG;
                self.answer = 0;
            }
            // It looks at the composer, and then waits once more.
            "onod_gives_up" if v.slot == 1 && rests => {
                self.host.tick(TOO_LONG);
                self.host.tick(TOO_LONG);
                self.answer = 0;
            }
            "tools_are_given_it" if v.working => {
                let answers = NESTED.map(|agent| {
                    // As with `claude -p --continue`, and without.
                    [COPY, STRANGE].map(|conversation| {
                        self.prompt(agent, conversation, &text);
                        self.answer
                    })
                });
                let answers = answers.as_flattened();
                self.answer = *answers.iter().find(|a| **a != 3).unwrap_or(&3);
            }
            "job_starts" if v.working && !v.job_is_new && v.tied != 4 => {
                self.hook("job", STRANGE, "SessionStart", "startup");
                self.job_is_new = true;
            }
            "job_is_given_it" if v.working => self.prompt("job", STRANGE, &text),
            "session_is_moved" if may_move => {
                self.is_moved();
                self.hook("copy", COPY, "SessionStart", "fork");
            }
            "session_is_moved_and_its_tab_ends" if may_move => {
                self.is_moved();
                self.ends();
                self.hook("copy", COPY, "SessionStart", "fork");
            }
            "session_is_moved_unheard" if may_move => self.is_moved(),
            "another_opens_the_old_one" if may_move && !v.has_twin => self.twin_opens(),
            "person_opens_the_old_one_in_the_copy"
                if is_free && !v.ended && v.shown == 1 && v.tied == 1 =>
            {
                self.hook("copy", OLD, "SessionStart", "resume");
            }
            "daemon_starts_it_again" if is_free && v.shown == 1 && v.saved => {
                self.shown = 2;
                self.hook("later", COPY, "SessionStart", "resume");
            }
            "person_goes_on_in_the_copy" if is_free && v.shown != 0 => self.persons_turn(),
            "person_goes_back" if is_free && !v.ended && v.shown != 0 => {
                self.shown = 0;
                self.persons_turn();
            }
            "agent_compacts" if rests && !v.ended && v.slot != 3 => {
                self.writes();
                let (agent, conversation) = self.agent();
                self.hook(agent, conversation, "SessionStart", "compact");
            }
            "person_goes_back_and_compacts" if is_free && !v.ended && v.shown != 0 => {
                self.shown = 0;
                self.hook("own", OLD, "SessionStart", "compact");
            }
            "own_process_ends_a_job" if is_free && !v.ended && v.shown != 0 => {
                self.hook("own", OLD, "Stop", "");
            }
            "another_tab_delivers" if is_free && v.shown == 1 && !v.other_is_tied => {
                self.other_delivers();
            }
            "agent_takes_the_other_one" if v.other_waits => self.other_takes_it(),
            "agent_takes_the_other_one_late" if v.other_waits => {
                self.host.time.0 += TOO_LONG;
                self.other_takes_it();
            }
            "tab_ends" if is_free && !v.ended => self.ends(),
            "onod_restarts" if is_free && !v.ended => self.restart(),
            "another_session_opens" => *self = Self::new(self.family),
            _ => return "refused",
        }
        "took"
    }
    fn restart(&mut self) {
        // The other one's directory goes with it.
        let host = std::mem::replace(&mut self.host, Host::new(Harness::Claude));
        self.host = host.reopen();
        self.host.read();
        if let Some(Other { id, tab }) = &mut self.other {
            let log = &mut self.host.log;
            log.reconcile(id, "boot", tab, &self.host.time).unwrap();
        }
        self.background = background(&self.host);
        self.answer = 0;
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if run_as_kin() {
        return Ok(());
    }
    let sessions = vec![
        hosted("copy", nested()),
        hosted("later", vec![]),
        hosted("job", vec![]),
    ];
    let own = vec![
        hook_of("own"),
        kin("the daemon", "claude", Terminal::None, sessions),
        // It stands for those of a tool, in the numbers of the model.
        kin("a tool", "sh", Terminal::Inherited, vec![]),
    ];
    let own = kin("own", "claude", Terminal::Own, own);
    let dir = Directory::create();
    let family = Family::start(&dir.0, vec![own], &[]);
    let mut driver = Driver::new(&family);
    for line in io::stdin().lock().lines() {
        let outcome = match serde_json::from_str(&line?)? {
            Request::Quit => break,
            Request::Reset => {
                driver = Driver::new(&family);
                "took"
            }
            Request::Step { action } => driver.step(&action),
        };
        let state = driver.view();
        println!("{}", serde_json::to_string(&Reply { outcome, state })?);
    }
    Ok(())
}
