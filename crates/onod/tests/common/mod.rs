#![allow(dead_code)]
use ono_harnesses::event::*;
use ono_rex::*;
use onod::{
    delivery::{Clock, Place, Session, Tab},
    log::Log,
    names::Names,
    process::ProcessIdentity,
};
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
#[derive(Default)]
pub struct Rex {
    pub home: u8,
    pub records: Records,
    /// Who makes the reports from now on.
    pub reporter: Reporter,
    pub reporters: Reporters,
    pub pending: VecDeque<Change>,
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
impl Tab for Rex {
    fn read(&mut self, _: u64) -> Option<TabRead> {
        if self.timeout {
            None
        } else if self.missing {
            Some(TabRead::NotFound { seq: self.seq })
        } else {
            Some(TabRead::Found {
                tab: tab_in(self.home),
                seq: self.seq,
                records: self.records.clone(),
                reporters: self.reporters.clone(),
            })
        }
    }
    fn pending(&mut self, _: u64) -> Option<Change> {
        self.pending.pop_front()
    }
    fn processed_seq(&self) -> u64 {
        self.processed
    }
    fn paste(&mut self, text: &str) {
        self.pastes.push(text.into())
    }
    fn enter(&mut self) {
        self.enters += 1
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
pub fn mail(attempt: &str) -> Delivery {
    Delivery {
        message: "m".into(),
        session: "s".into(),
        attempt: attempt.into(),
        text: "private prompt".into(),
    }
}
pub fn key() -> Unresolved {
    Unresolved {
        message: "m".into(),
        session: "s".into(),
        attempt: "a".into(),
    }
}
pub fn clear(attempt: &str) -> Clear {
    Clear::Attempt(AttemptKey {
        session: "s".into(),
        attempt: attempt.into(),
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
        };
        log.place("s", h, "boot", place, Names::default()).unwrap();
        Self {
            dir,
            log,
            tab: Rex::default(),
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
        self.tab.stamp += 1;
        let report = Report {
            status,
            updated_at: self.tab.stamp,
        };
        self.tab.records.insert(record.clone(), report.clone());
        let reporter = self.tab.reporter;
        self.tab.reporters.insert(record.clone(), reporter);
        self.tab.pending.push_back(Change::Reported {
            record,
            report,
            reporter,
        });
    }
    pub fn flush(&mut self) {
        while let Some(c) = self.tab.pending.pop_front() {
            self.log.change("s", c).unwrap()
        }
    }
    pub fn report(&mut self, status: Status) {
        self.queue(RecordId::Main, status);
        self.flush()
    }
    pub fn send(&mut self, a: &str) -> DeliveryResult {
        self.log
            .deliver(&mail(a), &mut self.tab, &self.time)
            .unwrap()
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
    pub fn tick(&mut self, ms: u64) {
        self.time.0 += ms;
        self.log
            .tick("s", "boot", &mut self.tab, &self.time)
            .unwrap()
    }
    /// Rex lets go of the tab, or moves it.
    pub fn block_closes(&mut self) {
        self.tab.missing = true;
        self.log.change("s", Change::Hidden).unwrap();
        self.log.change("s", Change::BlockClosed).unwrap();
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
