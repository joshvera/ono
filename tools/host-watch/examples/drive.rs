//! Spock's driver for specs/host-watch.spock. The rule, the book, its file and the order in which they are used are the
//! real ones. ono-worker, the orchestrator, the disk's free space and the clock are played here.

use host_watch::GIB;
use host_watch::book::{Book, Change, News, Next};
use host_watch::rule::{Rule, disk};
use host_watch::teller::{Store, conclude, take};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

const HOUR: u64 = 3_600;
// As in the model.
const INCIDENTS: u32 = 4;
const NUMBERS: usize = 5;
const TROUBLES: u32 = 4;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Request {
    Reset,
    Step { action: String, args: Vec<bool> },
    Quit,
}
#[derive(Serialize)]
struct Answer {
    outcome: &'static str,
    state: View,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
struct BookView {
    open: usize,
    told: usize,
    past: BTreeSet<usize>,
    sent: BTreeSet<usize>,
}
impl BookView {
    fn covered(&self) -> impl Iterator<Item = usize> + '_ {
        self.past
            .iter()
            .copied()
            .chain((self.open != 0).then_some(self.open))
    }
}

#[derive(Serialize)]
struct View {
    problem: u32,
    is_there: bool,
    numbered: Vec<u32>,
    up: bool,
    known: bool,
    steady: bool,
    book: BookView,
    disk: BookView,
    asked: usize,
    arrived: bool,
    troubles: u32,
    inbox: BTreeSet<usize>,
    knows: usize,
    heard: BTreeSet<usize>,
    prompts: usize,
    saved: BTreeSet<usize>,
    twice: bool,
    misled: bool,
}

/// The state file, as far as the model knows it.
#[derive(Default, Deserialize)]
struct Written {
    book: WrittenBook,
}
#[derive(Default, Deserialize)]
struct WrittenBook {
    signals: Signals,
    sent: Vec<Sent>,
}
#[derive(Default, Deserialize)]
struct Signals {
    #[serde(rename = "disk-low")]
    disk_low: Signal,
}
#[derive(Default, Deserialize)]
struct Signal {
    open: Option<u64>,
    told: Option<u64>,
    past: Vec<Incident>,
}
#[derive(Deserialize)]
struct Incident {
    since: u64,
}
#[derive(Deserialize)]
struct Sent {
    id: String,
    at: u64,
}

struct Driver {
    folder: PathBuf,
    per_hour: usize,
    now: u64,
    store: Store,
    book: Mutex<Book>,
    up: bool,
    /// Whether this run has looked.
    known: bool,
    steady: bool,
    problem: u32,
    is_there: bool,
    /// The beginning that each incident of the book stands for, and its name.
    incidents: Vec<(u64, u32)>,
    asked: Option<News>,
    arrived: bool,
    troubles: u32,
    inbox: Vec<String>,
    knows: usize,
    heard: BTreeSet<usize>,
    prompts: usize,
    saved: BTreeSet<usize>,
    twice: bool,
    misled: bool,
}

fn open(folder: &Path) -> (Store, Mutex<Book>) {
    let (store, mut book) = Store::open(folder.join("state.json"));
    book.set_told(&[Rule::DiskLow]);
    (store, Mutex::new(book))
}

impl Driver {
    fn new(folder: PathBuf, per_hour: usize) -> Driver {
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let (store, book) = open(&folder);
        Driver {
            folder,
            per_hour,
            now: 1_800_000_000,
            store,
            book,
            up: true,
            known: false,
            steady: true,
            problem: 0,
            is_there: false,
            incidents: Vec::new(),
            asked: None,
            arrived: false,
            troubles: 0,
            inbox: Vec::new(),
            knows: 0,
            heard: BTreeSet::new(),
            prompts: 0,
            saved: BTreeSet::new(),
            twice: false,
            misled: false,
        }
    }

    fn number(&self, since: u64) -> usize {
        self.incidents
            .iter()
            .position(|(name, _)| *name == since)
            .unwrap()
            + 1
    }

    /// 2n for "n began" and 2n + 1 for "n is over", from what ono-worker is given.
    fn change(&self, id: &str) -> usize {
        let parts: Vec<&str> = id.split(':').collect();
        let ["host-watch", "disk-low", since, what] = parts[..] else {
            panic!("{id}")
        };
        2 * self.number(since.parse().unwrap()) + usize::from(what == "ended")
    }

    fn book_view(&self, written: WrittenBook) -> BookView {
        let signal = written.signals.disk_low;
        BookView {
            open: signal.open.map_or(0, |since| self.number(since)),
            told: signal.told.map_or(0, |since| self.number(since)),
            past: signal
                .past
                .iter()
                .map(|past| self.number(past.since))
                .collect(),
            sent: written
                .sent
                .iter()
                .filter(|sent| self.now - sent.at < HOUR)
                .map(|sent| self.change(&sent.id))
                .collect(),
        }
    }

    fn in_memory(&self) -> BookView {
        let source = serde_json::to_string(&*self.lock()).unwrap();
        self.book_view(serde_json::from_str(&source).unwrap())
    }

    fn on_disk(&self) -> BookView {
        let source = std::fs::read(self.folder.join("state.json"));
        self.book_view(
            source
                .map(|source| serde_json::from_slice::<Written>(&source).unwrap())
                .unwrap_or_default()
                .book,
        )
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn view(&self) -> View {
        View {
            problem: self.problem,
            is_there: self.is_there,
            numbered: self.incidents.iter().map(|(_, problem)| *problem).collect(),
            up: self.up,
            known: self.known,
            steady: self.steady,
            book: self.in_memory(),
            disk: self.on_disk(),
            asked: self
                .asked
                .as_ref()
                .map_or(0, |news| self.change(&news.request_id())),
            arrived: self.arrived,
            troubles: self.troubles,
            inbox: self.inbox.iter().map(|id| self.change(id)).collect(),
            knows: self.knows,
            heard: self.heard.clone(),
            prompts: self.prompts,
            saved: self.saved.clone(),
            twice: self.twice,
            misled: self.misled,
        }
    }

    fn step(&mut self, action: &str, args: &[bool]) -> &'static str {
        self.now += 1;
        let may_fail = self.troubles < TROUBLES;
        match action.rsplit("::").next().unwrap() {
            "problem_begins" if !self.is_there && self.problem < INCIDENTS => {
                (self.is_there, self.steady) = (true, false);
                self.problem += 1;
            }
            "problem_ends" if self.is_there => (self.is_there, self.steady) = (false, false),
            "look"
                if self.up
                    && (!self.is_there
                        || self.incidents.len() < NUMBERS
                        || self.lock().is_open(Rule::DiskLow)) =>
            {
                let free = if self.is_there { 50 * GIB } else { 100 * GIB };
                let mut change = None;
                for (rule, sign) in disk(free) {
                    change = change.or(self.lock().look(rule, sign, self.now));
                }
                match change {
                    Some(Change::Began(since)) => self.incidents.push((since, self.problem)),
                    Some(Change::Ended(_)) => {}
                    None if self.known => return "refused",
                    None => {}
                }
                self.known = true;
            }
            "save" if self.up && self.in_memory() != self.on_disk() => {
                let book = self.lock().clone();
                self.store.save(&book).unwrap();
                self.note_saved();
            }
            "send" if self.up && self.asked.is_none() => {
                let [arrives, is_saved] = args[..] else {
                    panic!("{args:?}")
                };
                if !is_saved || !(arrives || may_fail) {
                    return "refused";
                }
                let Next::Tell(news) = take(&self.book, &mut self.store, self.now, self.per_hour)
                else {
                    return "refused";
                };
                self.note_saved();
                self.arrived = arrives;
                if arrives {
                    self.arrive(&news);
                } else {
                    self.troubles += 1;
                }
                self.asked = Some(news);
            }
            "answer" if self.asked.is_some() && self.arrived => self.answered(true),
            "lose_the_answer" if self.asked.is_some() && (!self.arrived || may_fail) => {
                self.troubles += u32::from(self.arrived);
                self.answered(false);
            }
            "crash" if self.up && may_fail => {
                (self.store, self.book) = open(&self.folder);
                (self.asked, self.arrived, self.up) = (None, false, false);
                (self.known, self.steady) = (false, false);
                self.troubles += 1;
            }
            "boot" if !self.up => (self.up, self.steady) = (true, true),
            "hour_passes"
                if self.asked.is_none()
                    && !(self.in_memory().sent.is_empty() && self.on_disk().sent.is_empty()) =>
            {
                self.now += HOUR;
                self.prompts = 0;
            }
            _ => return "refused",
        }
        "took"
    }

    fn note_saved(&mut self) {
        // What is on disk, whatever the code says that it saved.
        self.saved.extend(self.on_disk().covered());
    }

    fn answered(&mut self, is_taken: bool) {
        if let Some(news) = self.asked.take() {
            conclude(&self.book, &news, is_taken);
        }
        self.arrived = false;
    }

    /// ono-worker knows a request by its ID.
    fn arrive(&mut self, news: &News) {
        let id = news.request_id();
        if self.inbox.contains(&id) {
            return;
        }
        let change = self.change(&id);
        let problem = |change: usize| self.incidents[change / 2 - 1].1;
        let is_same = |other: usize| other % 2 == change % 2 && problem(other) == problem(change);
        self.twice |= self.inbox.iter().any(|other| is_same(self.change(other)));
        self.misled |= self.steady && change.is_multiple_of(2) != self.is_there;
        self.inbox.push(id);
        self.knows = if change.is_multiple_of(2) {
            change / 2
        } else {
            0
        };
        self.heard.extend(self.in_memory().covered());
        self.prompts += 1;
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::temp_dir().join(format!("host-watch-drive-{}", std::process::id()));
    // As in the model too, which has fewer than the program.
    let per_hour = std::env::args()
        .nth(1)
        .ok_or("the prompts per hour are missing")?
        .parse()?;
    let mut driver = Driver::new(folder.clone(), per_hour);
    for line in io::stdin().lock().lines() {
        let outcome = match serde_json::from_str(&line?)? {
            Request::Quit => break,
            Request::Reset => {
                driver = Driver::new(folder.clone(), per_hour);
                "took"
            }
            Request::Step { action, args } => driver.step(&action, &args),
        };
        println!(
            "{}",
            serde_json::to_string(&Answer {
                outcome,
                state: driver.view()
            })?
        );
    }
    std::fs::remove_dir_all(folder)?;
    Ok(())
}
