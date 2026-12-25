//! Spock stdio adapter for `onod::opens`. Rex, the person and the clocks live here.
#[path = "../tests/common/mod.rs"]
mod common;
use common::Directory;
use ono_harnesses::event::{Harness, HostResult};
use ono_rex::{OpenError, OpenedAs, TabId};
use onod::{
    log::Log,
    opens::{Moment, Mux, Now, Opens, Reply, Verdict},
    placeholder,
    requests::Plan,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    io::{self, BufRead},
    path::{Path, PathBuf},
};

const MINUTE: u64 = 60_000;
const SESSION: &str = "s";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Request {
    Reset,
    Step { action: String },
    Quit,
}
#[derive(Serialize)]
struct Answer {
    outcome: &'static str,
    state: View,
}
#[derive(Serialize)]
struct View {
    sent: bool,
    over: bool,
    line: bool,
    tab: u8,
    up: bool,
    moved: bool,
    key: u8,
    opened: u8,
    first: bool,
    second: bool,
    first_signed: bool,
    second_signed: bool,
    age: u64,
    same_rex: bool,
    answer: u8,
    trusted: bool,
    waiting: bool,
    waited: u64,
    news: bool,
    report: u8,
    asked: u8,
    asked_waited: u64,
    asked_news: bool,
    later: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Unborn,
    Shown,
    Hidden,
    HiddenForAMinute,
    Gone,
}
#[derive(Clone, Copy, Default)]
struct Placeholder {
    there: bool,
    signed: bool,
}

/// What Rex has. Blocks: 1 is the tab, the others are placeholders.
struct Rex {
    over: bool,
    tab: Place,
    up: bool,
    moved: bool,
    key: u8,
    placeholders: Vec<Placeholder>,
    /// Where they sign.
    file: Option<PathBuf>,
    same: bool,
    /// The last event, and the last one about the tab.
    seq: u64,
    news: Option<u64>,
}
impl Rex {
    fn new() -> Self {
        Self {
            over: false,
            tab: Place::Unborn,
            up: false,
            moved: false,
            key: 0,
            placeholders: vec![],
            file: None,
            same: true,
            seq: 1,
            news: None,
        }
    }
    fn instance(&self) -> &'static str {
        if self.same { "first" } else { "second" }
    }
    fn change(&mut self, tab: Place) {
        self.tab = tab;
        self.seq += 1;
        self.news = Some(self.seq);
    }
    fn placeholder(&mut self) -> u8 {
        self.placeholders.push(Placeholder {
            there: true,
            signed: false,
        });
        self.placeholders.len() as u8 + 1
    }
    fn at(&self, n: usize) -> Placeholder {
        self.placeholders.get(n).copied().unwrap_or_default()
    }
}

/// How onod reaches it.
struct Wire<'a>(&'a RefCell<Rex>);
impl Mux for Wire<'_> {
    fn reopen(&self, key: &str, opened_as: OpenedAs, file: &Path) -> io::Result<String> {
        assert!(key.starts_with("key"));
        let mut rex = self.0.borrow_mut();
        rex.file = Some(file.to_owned());
        // Each method has keys of its own.
        let same_method = opened_as == OpenedAs::Split;
        let block = match rex.key {
            0 => rex.placeholder(),
            _ if !same_method => rex.placeholder(),
            block => block,
        };
        if same_method {
            rex.key = block;
        }
        Ok(format!("block:{block}"))
    }
    fn tabs(&self) -> io::Result<(u64, Vec<TabId>)> {
        let rex = self.0.borrow();
        let mut tabs = vec![TabId("session:other/block:other".into())];
        if rex.tab == Place::Shown {
            let session = if rex.moved { "elsewhere" } else { "home" };
            tabs.push(TabId(format!("session:{session}/block:1")));
        }
        for (n, _) in rex.placeholders.iter().enumerate().filter(|(_, p)| p.there) {
            tabs.push(TabId(format!("session:placeholders/block:{}", n + 2)));
        }
        Ok((rex.seq, tabs))
    }
    fn program(&self, tab: &TabId) -> io::Result<Option<String>> {
        let rex = self.0.borrow();
        let name = match tab.block() {
            "block:1" if rex.up => "claude",
            "block:2" if rex.at(0).signed => "ono",
            "block:3" if rex.at(1).signed => "ono",
            "block:other" => "vim",
            _ => "rex",
        };
        Ok(Some(name.into()))
    }
}

struct Onod {
    // In this order: its lock goes last.
    opens: Opens,
    _log: Log,
}
impl Onod {
    fn start(directory: &Directory) -> Self {
        let sessions = directory.0.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let log = Log::open(&sessions).unwrap();
        let opens = Opens::open(&directory.0, "ono", &log).unwrap();
        Self { opens, _log: log }
    }
}

/// A reply on its way, and how things stood when onod asked.
struct Late {
    reply: Reply,
    waited: u64,
    news_of_wait: bool,
    seq: u64,
    news: Option<u64>,
}

struct Driver {
    late: Option<Late>,
    onod: Option<Onod>,
    rex: RefCell<Rex>,
    directory: Directory,
    round: u32,
    sent: bool,
    line: bool,
    /// Awake and since the start of the machine.
    awake: u64,
    always: u64,
    sent_ms: u64,
    /// The tab's news when onod last looked for it.
    seen: Option<u64>,
    followed: Option<TabId>,
}

impl Driver {
    fn new() -> Self {
        let directory = Directory::create();
        Self {
            late: None,
            onod: Some(Onod::start(&directory)),
            rex: RefCell::new(Rex::new()),
            directory,
            round: 0,
            sent: false,
            line: true,
            awake: 0,
            always: 0,
            sent_ms: 0,
            seen: None,
            followed: None,
        }
    }
    fn request(&self) -> String {
        format!("r{}", self.round)
    }
    fn opens(&mut self) -> &mut Opens {
        &mut self.onod.as_mut().unwrap().opens
    }
    fn known(&self) -> &Opens {
        &self.onod.as_ref().unwrap().opens
    }

    fn report(&self) -> u8 {
        let request = self.request();
        match (&self.followed, self.known().outcome(&request)) {
            (Some(tab), Some((_, HostResult::Ok))) if tab.block() == "block:1" => 2,
            (Some(_), _) => 3,
            (None, Some((_, HostResult::Failed { .. }))) => 1,
            (None, Some((_, HostResult::Ok))) => 3,
            (None, None) if !self.sent => 0,
            // Nothing is known of it, so a repeated command opens another tab.
            (None, None) => u8::from(self.known().opening().all(|(r, _)| r != request)),
        }
    }
    fn finish(&mut self, result: HostResult) {
        let request = self.request();
        self.opens().finish(&request, SESSION, &result).unwrap();
        self.line = false;
        self.late = None;
    }
    fn failed(&mut self, error: OpenError<io::Error>) {
        let request = self.request();
        self.opens().failed(&request, SESSION, error).unwrap();
        self.line = false;
    }
    fn follow(&mut self, tab: TabId) {
        self.followed = Some(tab);
        self.finish(HostResult::Ok);
    }

    /// Asks what onod asks now. Whether it hears the answer is up to the caller.
    fn ask(&mut self) -> Option<Reply> {
        let questions = self.opens().questions().unwrap();
        let question = questions.iter().find(|q| q.request == self.request())?;
        let now = || Moment {
            awake_ms: self.awake,
            since_boot_ms: self.always,
        };
        question.ask(&Wire(&self.rex), now).ok()
    }
    fn hear(&mut self, reply: Reply, behind: bool) {
        let rex = self.rex.borrow();
        let (seq, tab_news) = (rex.seq - u64::from(behind), rex.news);
        drop(rex);
        self.take(reply, seq, tab_news);
        if !behind {
            self.seen = tab_news;
        }
    }
    /// With every event up to `handled` taken in.
    fn take(&mut self, reply: Reply, handled: u64, tab_news: Option<u64>) {
        let instance = self.rex.borrow().instance();
        let request = self.request();
        let about_the_tab = |(block, _)| block == "block:1";
        let watched = self.known().answer(&request).is_some_and(about_the_tab);
        let now = Now {
            instance,
            awake_ms: self.awake,
            handled,
            news: tab_news.filter(|_| watched),
        };
        match self.opens().take(&request, reply, now) {
            Verdict::Opened(tab) => self.follow(tab),
            Verdict::NoTab => self.finish(HostResult::Failed {
                reason: "no tab".into(),
            }),
            Verdict::Unknown => {}
        }
    }

    fn view(&self) -> View {
        let rex = self.rex.borrow();
        let request = self.request();
        let block = |block: &str| block.strip_prefix("block:").unwrap().parse().unwrap();
        let answer = self.known().answer(&request);
        let since = self.known().absent_since(&request);
        View {
            sent: self.sent,
            over: rex.over,
            line: self.line,
            tab: match rex.tab {
                Place::Unborn => 0,
                Place::Shown => 1,
                Place::Hidden => 2,
                Place::HiddenForAMinute => 3,
                Place::Gone => 4,
            },
            up: rex.up,
            moved: rex.moved,
            key: rex.key,
            opened: rex.placeholders.len() as u8,
            first: rex.at(0).there,
            second: rex.at(1).there,
            first_signed: rex.at(0).signed,
            second_signed: rex.at(1).signed,
            age: ((self.always - self.sent_ms) / MINUTE).min(4),
            same_rex: rex.same,
            answer: answer.map_or(0, |(id, _)| block(id)),
            trusted: answer.is_some_and(|(_, trusted)| trusted),
            waiting: since.is_some(),
            waited: since.map_or(0, |since| ((self.awake - since) / MINUTE).min(2)),
            news: since.is_some() && rex.news != self.seen,
            report: self.report(),
            asked: self.late.as_ref().map_or(0, |late| match late.reply {
                Reply::Seen { tab: None, .. } => 1,
                Reply::Seen {
                    tab: Some((_, agent)),
                    ..
                } => 2 + u8::from(agent),
                Reply::Heard { .. } => 0,
            }),
            asked_waited: self.late.as_ref().map_or(0, |late| late.waited),
            asked_news: self.late.as_ref().is_some_and(|late| late.news_of_wait),
            later: self.late.as_ref().is_some_and(|l| {
                answer.is_some_and(|(id, _)| block(id) == 1) && l.news != rex.news
            }),
        }
    }

    fn sign(&mut self, n: usize) {
        let mut rex = self.rex.borrow_mut();
        let file = rex.file.clone().unwrap();
        placeholder::sign(&file, &format!("block:{}", n + 2)).unwrap();
        rex.placeholders[n].signed = true;
    }

    fn another_rex(&mut self) {
        let mut rex = self.rex.borrow_mut();
        rex.over = true;
        rex.same = false;
        rex.key = 0;
        rex.seq = 1;
        rex.news = None;
        drop(rex);
        self.gap();
        if self.line {
            self.failed(OpenError::Unanswered(io::ErrorKind::NotConnected.into()));
        }
    }
    /// Another connection counts its events from the start.
    fn gap(&mut self) {
        let mut rex = self.rex.borrow_mut();
        rex.seq = 1;
        rex.news = None;
        drop(rex);
        self.seen = None;
        self.late = None;
        self.opens().gap();
    }

    fn step(&mut self, action: &str) -> &'static str {
        let action = action.split_once("::").unwrap().1;
        let v = self.view();
        let goes_on = v.sent && v.report == 0;
        let settles = goes_on && !v.line;
        let hidden = v.tab == 2 || v.tab == 3;
        let can_ask = settles && v.answer == 0 && (v.key != 0 || v.opened < 2);
        let request = self.request();
        match action {
            "send" if !v.sent => {
                let plan = Plan {
                    harness: Harness::Claude,
                    cwd: "/".into(),
                    config_dir: "/".into(),
                    resumed_from: None,
                    label: None,
                    key: format!("key-{}", self.round),
                    opened_as: OpenedAs::Split,
                    sent_ms: self.always,
                    instance: self.rex.borrow().instance().into(),
                    effort_only: false,
                };
                self.sent_ms = self.always;
                self.opens().start(&request, SESSION, plan).unwrap();
                self.sent = true;
            }
            "another_open" if v.report != 0 => {
                self.round += 1;
                *self.rex.get_mut() = Rex::new();
                (self.sent, self.line) = (false, true);
                (self.seen, self.followed) = (None, None);
                self.sent_ms = self.always;
            }
            "rex_carries_it_out" if goes_on && !v.over && v.age < 4 => {
                let rex = self.rex.get_mut();
                rex.over = true;
                if rex.key == 0 {
                    rex.key = 1;
                    rex.tab = Place::Shown;
                }
                if self.line {
                    self.follow(TabId("session:home/block:1".into()));
                }
            }
            "rex_refuses" if goes_on && !v.over && v.key == 0 => {
                self.rex.get_mut().over = true;
                if self.line {
                    self.failed(OpenError::Refused(io::Error::other("no")));
                }
            }
            "connection_breaks" if goes_on && v.line => {
                self.failed(OpenError::Unanswered(io::ErrorKind::TimedOut.into()));
            }
            "agent_starts" if goes_on && v.tab == 1 && !v.up => self.rex.get_mut().up = true,
            "ask_for_the_key" if can_ask => {
                if let Some(reply) = self.ask() {
                    self.hear(reply, false);
                }
            }
            "its_answer_is_lost" if can_ask => drop(self.ask()),
            "placeholder_fails_late" if can_ask && v.key == 0 && v.opened == 0 => {
                // Rex has started it, and says that it has not.
                drop(self.ask());
                self.rex.get_mut().key = 0;
            }
            "first_signs" if settles && v.first && !v.first_signed => self.sign(0),
            "second_signs" if settles && v.second && !v.second_signed => self.sign(1),
            "first_ends" if settles && v.first => {
                self.rex.get_mut().placeholders[0].there = false;
            }
            "second_ends" if settles && v.second => {
                self.rex.get_mut().placeholders[1].there = false;
            }
            "ask_where_it_is" if settles && v.answer != 0 && v.asked == 0 => {
                if let Some(reply) = self.ask() {
                    let rex = self.rex.borrow();
                    self.late = Some(Late {
                        reply,
                        waited: v.waited,
                        news_of_wait: v.news,
                        seq: rex.seq,
                        news: rex.news,
                    });
                }
            }
            "hear_it_late" if settles && v.asked != 0 => {
                if let Some(late) = self.late.take() {
                    self.take(late.reply, late.seq, late.news);
                    self.seen = late.news;
                }
            }
            "look" | "look_behind_the_stream" if settles && v.answer != 0 && v.asked == 0 => {
                if let Some(reply) = self.ask() {
                    self.hear(reply, action != "look");
                }
            }
            "person_settles" if v.sent && !hidden && v.tab != 1 => {
                let (now, instance) = (self.always, self.rex.borrow().instance());
                let refusal = self.known().refuses_a_person(&request, now, instance);
                let enabled = settles && (v.age == 4 || !v.same_rex);
                match refusal {
                    // Nothing changes, which the model does not expect.
                    Some(_) if enabled => return "took",
                    Some(_) => return "refused",
                    None => {}
                }
                self.finish(HostResult::Failed {
                    reason: "a person found none".into(),
                });
            }
            "person_moves" if goes_on && v.tab == 1 && !v.moved => {
                let rex = self.rex.get_mut();
                rex.moved = true;
                rex.change(Place::Shown);
            }
            "person_closes" if goes_on && v.tab == 1 => self.rex.get_mut().change(Place::Hidden),
            "person_undoes" if goes_on && hidden => self.rex.get_mut().change(Place::Shown),
            "undo_runs_out" if goes_on && v.tab == 3 => self.rex.get_mut().change(Place::Gone),
            "tab_ends" if goes_on && v.tab == 1 => self.rex.get_mut().change(Place::Gone),
            "a_minute_passes" if goes_on && v.tab != 3 => {
                self.awake += MINUTE;
                self.always += MINUTE;
                let rex = self.rex.get_mut();
                if rex.tab == Place::Hidden {
                    rex.tab = Place::HiddenForAMinute;
                }
            }
            "machine_sleeps" if goes_on && v.age < 4 => self.always += 4 * MINUTE,
            "stream_breaks" if settles => self.gap(),
            "onod_restarts" if v.sent => {
                self.onod = None;
                self.late = None;
                self.onod = Some(Onod::start(&self.directory));
                self.line = false;
            }
            "rex_restores_the_tabs" if goes_on && v.same_rex && !hidden => self.another_rex(),
            "rex_restarts_empty" if goes_on && v.same_rex && !hidden => {
                self.another_rex();
                let rex = self.rex.get_mut();
                if rex.tab != Place::Unborn {
                    rex.tab = Place::Gone;
                }
                rex.placeholders.iter_mut().for_each(|p| p.there = false);
            }
            "rex_forgets_the_key" if goes_on && v.key != 0 && v.age == 4 => {
                self.rex.get_mut().key = 0;
            }
            _ => return "refused",
        }
        "took"
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut driver = Driver::new();
    for line in io::stdin().lock().lines() {
        let outcome = match serde_json::from_str(&line?)? {
            Request::Quit => break,
            Request::Reset => {
                driver = Driver::new();
                "took"
            }
            Request::Step { action } => driver.step(&action),
        };
        let state = driver.view();
        println!("{}", serde_json::to_string(&Answer { outcome, state })?);
    }
    Ok(())
}
