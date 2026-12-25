#![allow(dead_code)]
use ono_harnesses::{Screen, event::*};
use ono_rex::*;
use onod::{
    delivery::{Clock, Place, Session, Slot, Tab},
    log::Log,
    names::Names,
    process::ProcessIdentity,
};
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, fs, path::PathBuf};

pub struct Directory(pub PathBuf);
impl Directory {
    pub fn create() -> Self {
        let path = std::env::temp_dir().join(format!(
            "onod-{}-{:?}-{}",
            std::process::id(),
            std::thread::current().id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap()
    }
}
#[derive(Default)]
pub struct Time(pub u64);
impl Clock for Time {
    fn awake_ms(&self) -> u64 {
        self.0
    }
    fn unix_ms(&self) -> u64 {
        self.0
    }
}
/// The one tab, in one of two Rex sessions.
pub fn tab_in(home: u8) -> TabId {
    TabId(format!("session:{home}/block:b"))
}
/// What an agent draws around the text in its composer, as Rex tells of it.
fn drawn(harness: Harness, above: &str, text: &str, hint: bool) -> String {
    let rule = "─".repeat(40);
    let (sign, empty) = match harness {
        Harness::Claude if hint => (
            "❯ ",
            "❯ \x1b[0m\x1b[38;2;95;95;95mcheck CI on PR #139\x1b[0m",
        ),
        Harness::Claude => ("❯ ", "❯\u{a0}"),
        Harness::Codex => ("› ", "› \x1b[2mAsk Codex to do anything\x1b[0m"),
        Harness::Agy if hint => (
            "> ",
            "\x1b[38;5;12m>\x1b[0m \x1b[38;5;8mAuto mode: edits & safe commands auto-approved (shift+tab to cycle)\x1b[0m",
        ),
        Harness::Agy => ("> ", ">"),
        Harness::Pi => ("", ""),
    };
    let edge = if harness == Harness::Codex { "" } else { &rule };
    let start = sign.chars().count();
    let mut rows: Vec<_> = above.lines().map(str::to_owned).collect();
    rows.push(edge.to_owned());
    let mut column = start;
    if text.is_empty() {
        rows.push(empty.into());
    }
    for (at, line) in text.split('\n').enumerate().filter(|_| !text.is_empty()) {
        let before = if at == 0 { sign } else { &"  "[..start] };
        column = start + line.chars().count();
        rows.push(format!("{before}{line}"));
    }
    let row = rows.len();
    rows.push(edge.to_owned());
    format!("{}\x1b[{row};{}H", rows.join("\r\n"), column + 1)
}
#[derive(Default)]
pub struct Rex {
    /// Claude Code if none is given.
    pub harness: Option<Harness>,
    /// What waits in the composer.
    pub composer: String,
    /// What the agent shows above it.
    pub above: String,
    /// agy shows its mode in an empty composer, until someone types, and Claude Code a
    /// suggested next prompt, here in its light theme.
    pub hint: bool,
    /// A menu is open where the composer would be.
    pub menu: bool,
    /// The agent takes the Enter behind a paste for a part of it.
    pub swallows: bool,
    /// The agent does nothing on an Enter alone.
    pub deaf: bool,
    /// Rex does not say what is on the screen.
    pub blind: bool,
    /// How many of the next deletions do nothing.
    pub stubborn: u32,
    pub deletions: u32,
    pub home: u8,
    pub records: Records,
    /// Who makes the reports from now on.
    pub reporter: Reporter,
    pub reporters: Reporters,
    pub pending: VecDeque<Change>,
    /// What the agent reports as soon as onod has read the tab once more.
    pub upon_read: Option<Status>,
    pub seq: u64,
    pub processed: u64,
    pub timeout: bool,
    pub missing: bool,
    pub lost: bool,
    pub pastes: Vec<String>,
    pub enters: u32,
    pub escapes: u32,
    pub wipes: u32,
    pub stamp: u64,
    pub die: bool,
}
impl Rex {
    fn report(&mut self, record: RecordId, status: Status) {
        self.stamp += 1;
        let report = Report {
            status,
            updated_at: self.stamp,
        };
        self.records.insert(record.clone(), report.clone());
        self.reporters.insert(record.clone(), self.reporter);
        self.pending.push_back(Change::Reported {
            record,
            report,
            reporter: self.reporter,
        });
    }
}
impl Tab for Rex {
    fn read(&mut self, _: u64) -> Option<TabRead> {
        if self.timeout {
            None
        } else if self.missing {
            Some(TabRead::NotFound { seq: self.seq })
        } else {
            let read = TabRead::Found {
                tab: tab_in(self.home),
                seq: self.seq,
                records: self.records.clone(),
                reporters: self.reporters.clone(),
            };
            if let Some(status) = self.upon_read.take() {
                self.report(RecordId::Main, status)
            }
            Some(read)
        }
    }
    fn pending(&mut self, _: u64) -> Option<Change> {
        self.pending.pop_front()
    }
    fn processed_seq(&self) -> u64 {
        self.processed
    }
    fn screen(&mut self, _: u64) -> Option<Screen> {
        if self.timeout || self.missing || self.blind {
            return None;
        }
        if self.menu {
            return Some(Screen::parse("Select a model\r\n1. Default\x1b[2;1H"));
        }
        let harness = self.harness.unwrap_or(Harness::Claude);
        let shown = drawn(harness, &self.above, &self.composer, self.hint);
        Some(Screen::parse(&shown))
    }
    fn send(&mut self, text: &str) {
        self.pastes.push(text.into());
        self.hint = false;
        if self.swallows {
            self.composer.push_str(text)
        } else {
            self.composer.clear()
        }
    }
    fn enter(&mut self) {
        self.enters += 1;
        if !self.deaf {
            self.composer.clear()
        }
    }
    fn delete_text(&mut self) {
        self.deletions += 1;
        if self.stubborn > 0 {
            self.stubborn -= 1
        } else {
            self.composer.clear()
        }
    }
    fn escape(&mut self) -> bool {
        self.escapes += 1;
        if self.die {
            std::process::exit(17)
        }
        !self.lost
    }
    fn ctrl_c(&mut self) -> bool {
        self.wipes += 1;
        !self.lost
    }
}
/// An attempt of its own message each, and "m" for "a".
pub fn mail(attempt: &str) -> Delivery {
    let key = key_of(attempt);
    Delivery {
        message: key.message,
        session: key.session,
        attempt: key.attempt,
        text: "private prompt".into(),
        seen: None,
    }
}
/// What onod types for `mail`, with nothing assigned.
pub fn typed_text(attempt: &str) -> String {
    let hash = Sha256::digest(ids(attempt));
    let tag: String = hash[..6].iter().map(|byte| format!("{byte:02x}")).collect();
    format!("[ono {tag}]\nprivate prompt\n[/ono {tag}]")
}
/// What an onod from before the tags typed for it.
pub fn old_text(attempt: &str) -> String {
    let ids = ids(attempt);
    format!("[ono {ids}]\nprivate prompt\n[/ono {ids}]")
}
fn ids(attempt: &str) -> String {
    serde_json::to_string(&(key_of(attempt).message, attempt)).unwrap()
}
/// Another attempt at the message of "a".
pub fn again(attempt: &str, seen: Option<u32>) -> Delivery {
    Delivery {
        message: key().message,
        seen,
        ..mail(attempt)
    }
}
pub fn key() -> Unresolved {
    key_of("a")
}
pub fn key_of(attempt: &str) -> Unresolved {
    let message = match attempt {
        "a" => "m".into(),
        other => format!("m-{other}"),
    };
    Unresolved {
        message,
        session: "s".into(),
        attempt: attempt.into(),
    }
}
pub fn clear(attempt: &str) -> Clear {
    Clear::Attempt(AttemptClear {
        session: "s".into(),
        attempt: attempt.into(),
        state: None,
    })
}
pub fn settle() -> Settle {
    Settle {
        session: "s".into(),
        message: "m".into(),
        attempt: "a".into(),
        action: SettleAction::Read,
    }
}
pub fn stop(turn: &str) -> Stop {
    Stop {
        session: "s".into(),
        turn: turn.into(),
    }
}
pub struct Host {
    pub log: Log,
    pub dir: Directory,
    pub tab: Rex,
    pub time: Time,
}
impl Host {
    pub fn new(h: Harness) -> Self {
        Self::with_agent(h, None)
    }
    /// `by_hand` is the agent, if a person started it.
    pub fn with_agent(h: Harness, by_hand: Option<ProcessIdentity>) -> Self {
        let dir = Directory::create();
        let mut log = Log::open(&dir.0).unwrap();
        let place = Place {
            tab: tab_in(0).0,
            cwd: dir.0.clone(),
            config_dir: Some(dir.0.clone()),
            resumed_from: None,
            by_hand,
            effort_only: false,
        };
        log.place("s", h, "boot", place, Names::default()).unwrap();
        Self {
            dir,
            log,
            tab: Rex {
                harness: Some(h),
                ..Rex::default()
            },
            time: Time::default(),
        }
    }
    pub fn s(&self) -> &Session {
        self.log.session("s").unwrap()
    }
    pub fn reopen(self) -> Self {
        drop(self.log);
        Self {
            log: Log::open(&self.dir.0).unwrap(),
            ..self
        }
    }
    pub fn read(&mut self) {
        self.log
            .reconcile("s", "boot", &mut self.tab, &self.time)
            .unwrap()
    }
    pub fn queue(&mut self, record: RecordId, status: Status) {
        self.tab.report(record, status)
    }
    pub fn flush(&mut self) {
        while let Some(c) = self.tab.pending.pop_front() {
            self.log.change("s", c, &self.time).unwrap()
        }
    }
    pub fn report(&mut self, status: Status) {
        self.queue(RecordId::Main, status);
        self.flush()
    }
    pub fn send(&mut self, a: &str) -> DeliveryResult {
        self.deliver(&mail(a))
    }
    pub fn deliver(&mut self, mail: &Delivery) -> DeliveryResult {
        self.log.deliver(mail, &mut self.tab, &self.time).unwrap()
    }
    pub fn hook(&mut self, text: &str) -> bool {
        self.log
            .hook(
                "s",
                ono_harnesses::Moment::Prompt,
                Some(text),
                &mut self.tab,
                &self.time,
            )
            .unwrap()
    }
    pub fn take(&mut self) -> bool {
        let text = self.tab.pastes.last().unwrap().clone();
        self.hook(&text)
    }
    /// None if the answer comes later, with the log's reports.
    pub fn settle(&mut self, settle: Settle) -> Option<HostReport> {
        self.log.settle(settle, &mut self.tab, &self.time).unwrap()
    }
    pub fn clear(&mut self, clear: Clear) -> Option<HostReport> {
        self.log.clear(clear).unwrap()
    }
    pub fn tick(&mut self, ms: u64) {
        self.time.0 += ms;
        self.log
            .tick("s", "boot", &mut self.tab, &self.time)
            .unwrap()
    }
    /// Rex lets go of the tab, or moves it.
    pub fn block_closes(&mut self) {
        self.tab.missing = true;
        self.log.change("s", Change::Hidden, &self.time).unwrap();
        self.log
            .change("s", Change::BlockClosed, &self.time)
            .unwrap();
    }
    pub fn seconds(&mut self, n: u32) {
        for _ in 0..n {
            self.tick(1000)
        }
    }
    pub fn stop(&mut self, t: &str) -> StopResult {
        self.log.stop(&stop(t), &mut self.tab, &self.time).unwrap()
    }
}

pub fn busy(state: BusyState) -> DeliveryResult {
    DeliveryResult::Busy { state }
}
/// Waits in the composer after this many Enters, the first of them in the paste.
pub fn typed(enters: u32) -> Host {
    typed_in(Harness::Claude, enters)
}
pub fn typed_in(harness: Harness, enters: u32) -> Host {
    let mut h = Host::new(harness);
    h.report(Status::Idle);
    h.tab.swallows = true;
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    if enters == 2 {
        h.tick(5000);
    }
    assert_eq!(h.tab.enters, enters - 1);
    assert_eq!(h.log.drain_notes(), []);
    h
}
/// Unconfirmed, with the text still in the composer.
pub fn given_up() -> Host {
    given_up_in(Harness::Claude)
}
pub fn given_up_in(harness: Harness) -> Host {
    let mut h = typed_in(harness, 1);
    h.tab.blind = true;
    h.seconds(20);
    h.tab.blind = false;
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
    assert_eq!((h.tab.enters, h.tab.deletions), (0, 0));
    h.log.drain_notes();
    h.log.drain_reports();
    h
}
pub fn release() -> Settle {
    Settle {
        action: SettleAction::Release,
        ..settle()
    }
}
