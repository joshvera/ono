//! The threads, and the round that one of them makes each second.
//!
//! What can hang has a thread of its own: reading the programs, each check, the way to the orchestrator, notifications and
//! the record's files. They share only values behind short locks, so none of them can stop the round.

use crate::book::{Book, Change, Moment};
use crate::checks::Probe;
use crate::config::Config;
use crate::machine::{Machine, Programs, keep_stack_in_ram};
use crate::notice::Facts;
use crate::ono::Ono;
use crate::programs::{Name, Passes, Program, Snapshot};
use crate::record::{Backlog, Files, LONGEST_FILE, WAITING};
use crate::rule::{Pressure, Rule, Rules, Sign, disk};
use crate::teller::{Store, Teller};
use crate::{GIB, lock};
use serde::Serialize;
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SECOND: Duration = Duration::from_secs(1);
const PASS_EVERY: Duration = Duration::from_secs(2);
pub const CHECK_EVERY: Duration = Duration::from_secs(60);
/// In rounds.
const LINE_EVERY: u64 = 2;
const DISK_EVERY: u64 = 10;
const BEAT_EVERY: u64 = 10;
const KEEPS: Duration = Duration::from_secs(60);
/// After that a line every ten seconds has to do, or a slow leak would push its own beginning out of the record.
const DETAILED_FOR: Duration = Duration::from_secs(1_800);
/// A pass that is older is not of this line.
const FRESH: Duration = Duration::from_secs(5);
/// Two of these are locked, with the backlog about 2 MB in all.
const SMALL_STACK: usize = 512 * 1024;
const LOOK_EVERY: Duration = Duration::from_secs(5);
const STILL_LOOKS: u32 = 12;

/// It stands still while the Mac sleeps.
#[derive(Clone, Copy)]
pub struct Clock(Instant);

impl Clock {
    pub fn awake(&self) -> Duration {
        self.0.elapsed()
    }
}

pub fn moment() -> Moment {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Reading<'a> {
    at: Moment,
    #[serde(skip_serializing_if = "Option::is_none")]
    free_gib: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    swap_gib: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pressure: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    used_gib: Option<f64>,
    /// None if they could not be read in time.
    #[serde(skip_serializing_if = "Option::is_none")]
    programs: Option<Seen<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Seen<'a> {
    count: usize,
    unreadable: usize,
    /// What is used and belongs to no program that could be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    other_gib: Option<f64>,
    largest: Vec<Row<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    grew: Option<Grew<'a>>,
}

#[derive(Serialize)]
struct Row<'a> {
    pid: i32,
    name: &'a Name,
    gib: f64,
    parents: &'a [Name],
    #[serde(skip_serializing_if = "Option::is_none")]
    folder: Option<Cow<'a, str>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Grew<'a> {
    by_gib: f64,
    #[serde(flatten)]
    program: Row<'a>,
}

#[derive(Serialize)]
struct Event<'a> {
    at: Moment,
    event: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    rule: Option<Rule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
}

fn in_gib(bytes: u64) -> f64 {
    (bytes as f64 / GIB as f64 * 100.0).round() / 100.0
}

fn row(program: &Program) -> Row<'_> {
    let Program {
        pid,
        size,
        name,
        parents,
        folder,
        ..
    } = program;
    Row {
        pid: *pid,
        name,
        gib: in_gib(*size),
        parents,
        folder: folder.as_deref().map(Path::to_string_lossy),
    }
}

fn seen(snapshot: &Snapshot, used: Option<u64>) -> Seen<'_> {
    Seen {
        count: snapshot.count,
        unreadable: snapshot.unreadable,
        other_gib: used.map(|used| in_gib(used.saturating_sub(snapshot.total))),
        largest: snapshot.largest.iter().map(row).collect(),
        grew: snapshot.grew.as_ref().map(|(program, by)| Grew {
            by_gib: in_gib(*by),
            program: row(program),
        }),
    }
}

type Latest = Arc<Mutex<Option<Arc<Snapshot>>>>;

/// What could not be read or touched, so that each trouble is said once.
struct Troubles {
    said: HashMap<&'static str, String>,
    record: Arc<Backlog>,
}

impl Troubles {
    fn new(record: &Arc<Backlog>) -> Troubles {
        Troubles {
            said: HashMap::new(),
            record: Arc::clone(record),
        }
    }

    fn known<T>(&mut self, what: &'static str, found: io::Result<T>) -> Option<T> {
        match found {
            Ok(value) => {
                self.said.remove(what);
                Some(value)
            }
            Err(error) => {
                let why = format!("{what}: {error}");
                if self.said.get(what) != Some(&why) {
                    eprintln!("host-watch: {why}");
                    self.record.add(&Event {
                        at: moment(),
                        event: "trouble",
                        rule: None,
                        text: Some(&why),
                    });
                }
                self.said.insert(what, why);
                None
            }
        }
    }
}

/// Everything that the round has to do with.
pub struct Watch<M> {
    machine: M,
    rules: Rules,
    book: Arc<Mutex<Book>>,
    facts: Arc<Mutex<Facts>>,
    latest: Latest,
    record: Arc<Backlog>,
    rex: Arc<Probe>,
    ono: Arc<Probe>,
    check_every: Duration,
    rounds: u64,
    free_disk: Option<u64>,
    /// The lines of the last minute that were not written.
    kept: VecDeque<(Duration, Vec<u8>)>,
    detailed_until: Duration,
    troubles: Troubles,
}

impl<M: Machine> Watch<M> {
    pub fn round(&mut self, now: Moment, awake: Duration) {
        let is_tenth = self.rounds.is_multiple_of(DISK_EVERY);
        let is_line = self.rounds.is_multiple_of(LINE_EVERY);
        self.rounds += 1;
        let mut signs = Vec::new();
        let swap = self.machine.swap_used();
        let swap = self.troubles.known("swap", swap);
        signs.extend(
            swap.map(|used| self.rules.swap(awake, used))
                .into_iter()
                .flatten(),
        );
        let pressure = self.machine.pressure();
        let pressure = self.troubles.known("pressure", pressure);
        signs.extend(pressure.map(|pressure| self.rules.pressure(awake, pressure)));
        if is_tenth {
            let free = self.machine.free_disk();
            self.free_disk = self.troubles.known("disk", free);
            signs.extend(self.free_disk.map(disk).into_iter().flatten());
        }
        signs.extend(
            self.rex
                .results(awake, self.check_every)
                .into_iter()
                .map(|good| self.rules.rex(good)),
        );
        signs.extend(
            self.ono
                .results(awake, self.check_every)
                .into_iter()
                .map(|good| self.rules.ono(good)),
        );

        let snapshot = lock(&self.latest).clone();
        // Before the book, so that no notice is about older facts.
        *lock(&self.facts) = Facts {
            now,
            awake,
            free_disk: self.free_disk,
            swap,
            swap_grown: self.rules.swap_grown(awake),
            snapshot: snapshot.clone(),
        };
        if is_line {
            let snapshot = snapshot.filter(|snapshot| awake.saturating_sub(snapshot.at) < FRESH);
            self.keep_line(now, awake, swap, pressure, snapshot.as_deref());
        }
        for (rule, sign) in signs {
            self.look(rule, sign, now, awake);
        }
        let is_detailed = awake < self.detailed_until
            && Rule::ALL
                .iter()
                .any(|rule| rule.is_about_memory() && self.is_open(*rule));
        if is_detailed {
            self.write_kept();
        } else if is_tenth && let Some((_, line)) = self.kept.pop_back() {
            self.record.add_line(&line);
        }
    }

    fn is_open(&self, rule: Rule) -> bool {
        lock(&self.book).is_open(rule)
    }

    fn look(&mut self, rule: Rule, sign: Sign, now: Moment, awake: Duration) {
        let change = lock(&self.book).look(rule, sign, now);
        let event = match change {
            None => return,
            Some(Change::Began(_)) => "began",
            Some(Change::Ended(_)) => "ended",
        };
        if event == "began" && rule.is_about_memory() {
            self.detailed_until = awake + DETAILED_FOR;
        }
        self.record.add(&Event {
            at: now,
            event,
            rule: Some(rule),
            text: None,
        });
    }

    fn keep_line(
        &mut self,
        now: Moment,
        awake: Duration,
        swap: Option<u64>,
        pressure: Option<Pressure>,
        snapshot: Option<&Snapshot>,
    ) {
        let used = self.machine.memory_used();
        let used = self.troubles.known("memory", used);
        let reading = Reading {
            at: now,
            free_gib: self.free_disk.map(in_gib),
            swap_gib: swap.map(in_gib),
            pressure: pressure.map(|pressure| match pressure {
                Pressure::Normal => "normal",
                Pressure::Warning => "warning",
                Pressure::Critical => "critical",
            }),
            used_gib: used.map(in_gib),
            programs: snapshot.map(|snapshot| seen(snapshot, used)),
        };
        let Ok(mut line) = serde_json::to_vec(&reading) else {
            return;
        };
        line.push(b'\n');
        self.kept.push_back((awake, line));
        while self
            .kept
            .front()
            .is_some_and(|(at, _)| awake.saturating_sub(*at) > KEEPS)
        {
            self.kept.pop_front();
        }
    }

    fn write_kept(&mut self) {
        for (_, line) in self.kept.drain(..) {
            self.record.add_line(&line);
        }
    }
}

/// By its path, so that one that was removed is there again.
fn touch(path: &Path) -> io::Result<()> {
    let file: File = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    file.set_modified(SystemTime::now())
}

/// Shows other programs that the round goes on. On a thread of its own, because a disk in distress can make it hang.
fn keep_beating(path: &Path, rounds: &AtomicU64, mut troubles: Troubles) {
    let mut next = 1;
    loop {
        let now = rounds.load(Ordering::Relaxed);
        if now >= next {
            next = now + BEAT_EVERY;
            troubles.known("heartbeat", touch(path));
        }
        thread::sleep(SECOND);
    }
}

/// What is read and asked. The tests have some of their own.
pub struct Parts<M, P, O> {
    pub machine: M,
    pub programs: P,
    pub ono: O,
    pub is_rex_usable: Box<dyn FnMut() -> bool + Send>,
    pub is_ono_usable: Box<dyn FnMut() -> bool + Send>,
    /// Shows a notification.
    pub show: Box<dyn FnMut(&str) -> bool + Send>,
    pub check_every: Duration,
    /// How long the teller waits after a try that failed.
    pub try_every: Duration,
}

fn start(name: &str, stack: Option<usize>, run: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let thread = thread::Builder::new().name(name.to_owned());
    stack
        .into_iter()
        .fold(thread, thread::Builder::stack_size)
        .spawn(run)
        .map(drop)
}

fn keep_checking(probe: &Probe, clock: Clock, every: Duration, mut check: impl FnMut() -> bool) {
    loop {
        probe.begin(clock.awake());
        probe.end(check());
        thread::sleep(every);
    }
}

/// So that the first notice can name them. Not for long, because reading them can hang.
fn wait_for_programs(latest: &Latest, clock: Clock) {
    while lock(latest).is_none() && clock.awake() < FRESH {
        thread::sleep(Duration::from_millis(50));
    }
}

/// Runs until the process ends. Returns only if it cannot start.
pub fn run<M, P, O>(config: &Config, folder: &Path, parts: Parts<M, P, O>) -> io::Result<()>
where
    M: Machine + Send + 'static,
    P: Programs + Send + 'static,
    O: Ono + Send + 'static,
{
    let Parts {
        machine,
        mut programs,
        ono,
        is_rex_usable,
        is_ono_usable,
        mut show,
        check_every,
        try_every,
    } = parts;
    let clock = Clock(Instant::now());
    let (mut store, mut book) = Store::open(folder.join("state.json"));
    book.set_told(&config.tell);
    if let Err(error) = store.save(&book) {
        eprintln!("host-watch: the state cannot be saved: {error}");
    }
    let book = Arc::new(Mutex::new(book));
    let facts = Arc::new(Mutex::new(Facts {
        now: moment(),
        ..Facts::default()
    }));
    let record = Arc::new(Backlog::new(WAITING));
    record.add(&Event {
        at: moment(),
        event: "started",
        rule: None,
        text: None,
    });
    let latest = Latest::default();
    let (rex_probe, ono_probe) = (Arc::new(Probe::default()), Arc::new(Probe::default()));
    let is_cut_off = Arc::new(AtomicBool::new(false));
    let rounds = Arc::new(AtomicU64::new(0));

    let (lines, files) = (Arc::clone(&record), Files::new(folder, LONGEST_FILE));
    start("record", None, move || lines.keep_writing(&files))?;

    let newest = Arc::clone(&latest);
    start("programs", Some(SMALL_STACK), move || {
        keep_stack_in_ram();
        let mut passes = Passes::default();
        loop {
            if let Ok(pass) = programs.pass() {
                let snapshot = passes.add(clock.awake(), pass, |pid| programs.about(pid));
                *lock(&newest) = Some(Arc::new(snapshot));
            }
            thread::sleep(PASS_EVERY);
        }
    })?;

    for (name, probe, check) in [
        ("rex", &rex_probe, is_rex_usable),
        ("ono", &ono_probe, is_ono_usable),
    ] {
        let probe = Arc::clone(probe);
        start(name, None, move || {
            keep_checking(&probe, clock, check_every, check)
        })?;
    }

    let (seen_book, seen_facts, cut_off, roots) = (
        Arc::clone(&book),
        Arc::clone(&facts),
        Arc::clone(&is_cut_off),
        config.project_roots.clone(),
    );
    start("show", None, move || {
        loop {
            let news = lock(&seen_book).take_for_a_person(cut_off.load(Ordering::Relaxed));
            for news in news {
                let facts = lock(&seen_facts).clone();
                if !show(&facts.text(&news, &roots)) {
                    eprintln!("host-watch: a notification could not be shown");
                }
            }
            thread::sleep(SECOND);
        }
    })?;

    let mut teller = Teller {
        book: Arc::clone(&book),
        store,
        ono,
        facts: Arc::clone(&facts),
        record: Arc::clone(&record),
        roots: config.project_roots.clone(),
        is_cut_off,
        try_every,
        next_try: Duration::ZERO,
        failures: 0,
        trouble: None,
        is_unsaved: false,
    };
    start("teller", None, move || {
        loop {
            teller.step(moment(), clock.awake());
            thread::sleep(SECOND);
        }
    })?;

    let (beats, path, troubles) = (
        Arc::clone(&rounds),
        folder.join("heartbeat"),
        Troubles::new(&record),
    );
    start("heartbeat", None, move || {
        keep_beating(&path, &beats, troubles)
    })?;

    let programs = Arc::clone(&latest);
    let mut watch = Watch {
        machine,
        rules: Rules::default(),
        book,
        facts,
        latest,
        troubles: Troubles::new(&record),
        record,
        rex: rex_probe,
        ono: ono_probe,
        check_every,
        rounds: 0,
        free_disk: None,
        kept: VecDeque::new(),
        detailed_until: Duration::ZERO,
    };
    let done = Arc::clone(&rounds);
    start("watch", Some(SMALL_STACK), move || {
        keep_stack_in_ram();
        wait_for_programs(&programs, clock);
        loop {
            watch.round(moment(), clock.awake());
            done.fetch_add(1, Ordering::Relaxed);
            thread::sleep(SECOND);
        }
    })?;
    wait_until_it_stands_still(&rounds);
    Err(io::Error::other("the watch stood still for a minute"))
}

/// Counts its own looks, because the whole system can stand still too, and then nothing is wrong with the watch.
fn wait_until_it_stands_still(rounds: &AtomicU64) {
    let mut last = rounds.load(Ordering::Relaxed);
    let mut still = 0;
    while still < STILL_LOOKS {
        thread::sleep(LOOK_EVERY);
        let now = rounds.load(Ordering::Relaxed);
        still = if now == last { still + 1 } else { 0 };
        last = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MadeUp(Arc<Mutex<u64>>);

    impl Machine for MadeUp {
        fn swap_used(&mut self) -> io::Result<u64> {
            Ok(*lock(&self.0))
        }
        fn pressure(&mut self) -> io::Result<Pressure> {
            Ok(Pressure::Normal)
        }
        fn free_disk(&mut self) -> io::Result<u64> {
            Err(io::ErrorKind::PermissionDenied.into())
        }
        fn memory_used(&mut self) -> io::Result<u64> {
            Ok(50 * GIB)
        }
    }

    /// Runs one round a second, and returns the seconds of the readings that were written.
    fn written(seconds: u64, swap: impl Fn(u64) -> u64) -> (Vec<u64>, String) {
        let folder =
            std::env::temp_dir().join(format!("host-watch-round-{}-{seconds}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let used = Arc::new(Mutex::new(0));
        let record = Arc::new(Backlog::new(WAITING));
        let latest = Latest::default();
        let mut watch = Watch {
            machine: MadeUp(Arc::clone(&used)),
            rules: Rules::default(),
            book: Arc::default(),
            facts: Arc::default(),
            latest: Arc::clone(&latest),
            record: Arc::clone(&record),
            rex: Arc::default(),
            ono: Arc::default(),
            check_every: CHECK_EVERY,
            rounds: 0,
            free_disk: None,
            kept: VecDeque::new(),
            detailed_until: Duration::ZERO,
            troubles: Troubles::new(&record),
        };
        for second in 0..seconds {
            *lock(&used) = swap(second);
            let at = Duration::from_secs(second);
            let snapshot = Snapshot {
                at,
                largest: vec![],
                grew: None,
                total: 20 * GIB,
                count: 2,
                unreadable: 1,
            };
            // Reading them hangs for a while.
            if !(400..450).contains(&second) {
                *lock(&latest) = Some(Arc::new(snapshot));
            }
            watch.round(second, at);
        }
        record.write_to(&Files::new(&folder, u64::MAX)).unwrap();
        let text = std::fs::read_to_string(folder.join("record.jsonl")).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let reading = |line: &str| {
            let rest = line.strip_prefix("{\"at\":")?;
            let at = rest.split(',').next()?.parse().ok()?;
            line.contains("swapGib").then_some(at)
        };
        (text.lines().filter_map(reading).collect(), text)
    }

    #[test]
    fn a_folder_with_an_odd_name_does_not_lose_the_line() {
        use std::os::unix::ffi::OsStringExt;
        let program = Program {
            pid: 7,
            size: GIB,
            name: Name::clean(b"lean"),
            parents: vec![],
            folder: Some(std::ffi::OsString::from_vec(b"/code/\xff".to_vec()).into()),
            works_for: None,
        };
        let line = serde_json::to_string(&row(&program)).unwrap();
        assert!(line.contains("/code/\u{fffd}"), "{line}");
    }

    #[test]
    fn a_quiet_time_gives_a_line_every_ten_seconds() {
        let (at, text) = written(500, |_| 0);
        assert_eq!(at, (0..500).step_by(10).collect::<Vec<_>>());
        assert_eq!(
            text.matches("disk: permission denied").count(),
            1,
            "a trouble is said once"
        );
        let line = |second| {
            text.lines()
                .find(|line| line.starts_with(&format!("{{\"at\":{second},\"swap")))
                .unwrap()
        };
        assert!(line(390).contains(r#""otherGib":30.0"#), "{}", line(390));
        assert!(!line(430).contains("programs"), "{}", line(430));
    }

    #[test]
    fn a_memory_problem_brings_the_last_minute_and_then_every_two_seconds() {
        let (mut at, _) = written(300, |second| if second < 101 { 0 } else { 20 * GIB });
        // Those of the last minute come after newer ones that were written already.
        at.sort_unstable();
        let before: Vec<u64> = (0..40).step_by(10).collect();
        let around: Vec<u64> = (42..300).step_by(2).collect();
        assert_eq!(
            at.iter()
                .filter(|at| **at < 40)
                .copied()
                .collect::<Vec<_>>(),
            before
        );
        assert_eq!(
            at.iter()
                .filter(|at| **at > 40)
                .copied()
                .collect::<Vec<_>>(),
            around
        );
    }

    #[test]
    fn a_problem_that_stays_does_not_fill_the_record() {
        let (at, _) = written(4_000, |_| 40 * GIB);
        assert!(at.contains(&1_798) && !at.contains(&1_802) && at.contains(&3_990));
        assert!(at.len() < 900 + 230, "{}", at.len());
    }
}
