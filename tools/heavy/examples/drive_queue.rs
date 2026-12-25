//! Spock's driver for specs/heavy-queue.spock. The waiters, the rule, the choice of whom to stop when memory is low, and all
//! files are the real ones. The jobs, the memory of the machine and the clocks are played here.

use heavy::files::{Folder, GuardFile, Reason};
use heavy::low::Low;
use heavy::queue::Need;
use heavy::settings::{GIB, Settings};
use heavy::system::{Identity, Mark, Memory, Process, System};
use heavy::waiter::{Asked, Turn, Waiter};
use processes::Pressure;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_int;
use std::io::{self, BufRead};
use std::path::PathBuf;
use std::time::Duration;

const JOBS: [&str; 3] = ["a", "b", "c"];
/// As in the model, in GB and cores.
const NEEDS: [(u64, u32); 5] = [(1, 1), (2, 1), (1, 3), (3, 2), (4, 1)];
const LOWERED_TO: u64 = 3;
const TICK: Duration = Duration::from_millis(500);

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Request {
    Reset { seed: usize },
    Step { action: String, args: Vec<String> },
    Quit,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct NeedView {
    memory: u64,
    cores: u32,
}

/// The state of the model.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct View {
    need: BTreeMap<&'static str, NeedView>,
    memory: u64,
    line: Vec<&'static str>,
    away: BTreeSet<&'static str>,
    cleared: BTreeSet<&'static str>,
    reserved: BTreeSet<&'static str>,
    alive: BTreeSet<&'static str>,
    grown: BTreeSet<&'static str>,
    low: bool,
    stopping: BTreeSet<&'static str>,
    hanging: BTreeSet<&'static str>,
    passed: BTreeSet<&'static str>,
}

impl View {
    fn first(&self) -> Option<&'static str> {
        let mut line = self.line.iter().copied();
        line.find(|job| !self.away.contains(job))
    }
}

/// Every program runs but the fronts that are gone.
struct Machine {
    gone: BTreeSet<u64>,
    is_low: bool,
}

impl System for Machine {
    fn processes(&mut self) -> io::Result<Vec<Process>> {
        Ok(Vec::new())
    }
    fn news(&mut self) -> Vec<Process> {
        Vec::new()
    }
    fn follow(&mut self, _process: Identity) {}
    fn shows(&mut self, _process: &Process, _mark: &Mark) -> bool {
        false
    }
    fn is_there(&mut self, process: Identity) -> bool {
        !self.gone.contains(&process.unique)
    }
    fn signal(&mut self, _process: Identity, _signal: c_int) -> io::Result<bool> {
        Ok(false)
    }
    fn footprint(&mut self, _process: Identity) -> u64 {
        0
    }
    fn name(&mut self, _process: Identity) -> String {
        String::new()
    }
    fn memory(&mut self) -> io::Result<Memory> {
        let (pressure, available) = if self.is_low {
            (Pressure::Critical, 5)
        } else {
            (Pressure::Normal, 50)
        };
        Ok(Memory {
            pressure,
            available,
        })
    }
}

/// One of the three.
#[derive(Default)]
struct Place {
    waiter: Option<Waiter>,
    /// What its guard writes and thinks, while it runs.
    guard: GuardFile,
    low: Low,
}

struct Driver {
    root: PathBuf,
    folder: Folder,
    machine: Machine,
    places: BTreeMap<&'static str, Place>,
    fronts: i32,
    /// Waiters and guards are programs of their own, and so are their clocks.
    waiters_clock: Duration,
    guards_clock: Duration,
    view: View,
}

impl Driver {
    fn new(root: PathBuf, seed: usize, all: Option<usize>) -> Driver {
        let _ = std::fs::remove_dir_all(&root);
        let folder = Folder::open(root.clone()).unwrap();
        let mut rest = seed;
        let need = JOBS.map(|job| {
            let (memory, cores) = NEEDS[all.unwrap_or(rest % NEEDS.len())];
            rest /= NEEDS.len();
            (job, NeedView { memory, cores })
        });
        let view = View {
            need: BTreeMap::from(need),
            memory: 4,
            line: Vec::new(),
            away: BTreeSet::new(),
            cleared: BTreeSet::new(),
            reserved: BTreeSet::new(),
            alive: BTreeSet::new(),
            grown: BTreeSet::new(),
            low: false,
            stopping: BTreeSet::new(),
            hanging: BTreeSet::new(),
            passed: BTreeSet::new(),
        };
        let mut driver = Driver {
            root,
            folder,
            machine: Machine {
                gone: BTreeSet::new(),
                is_low: false,
            },
            places: JOBS.map(|job| (job, Place::default())).into(),
            fronts: 0,
            waiters_clock: Duration::from_secs(1_000),
            guards_clock: Duration::from_secs(5_000),
            view,
        };
        driver.write_settings();
        driver.see();
        driver
    }

    fn write_settings(&self) {
        let memory = self.view.memory;
        let text =
            format!(r#"{{"memory_gb": {memory}, "cores": 4, "jobs": 2, "spare_below_gb": 1}}"#);
        std::fs::write(self.root.join("settings.json"), text).unwrap();
    }

    fn settings(&self) -> Settings {
        Settings::read(&self.root.join("settings.json")).unwrap()
    }

    /// Reads the files again.
    fn see(&mut self) {
        let jobs = self.folder.jobs().unwrap();
        let name = |command: &[String]| JOBS.into_iter().find(|job| command[0] == *job).unwrap();
        let view = &mut self.view;
        view.line.clear();
        view.reserved.clear();
        view.stopping.clear();
        for job in &jobs {
            let name = name(&job.file.command);
            if job.is_running() {
                view.reserved.insert(name);
                if job.reason() == Some(Reason::MemoryIsLow) {
                    view.stopping.insert(name);
                }
            } else if !job.is_released() {
                view.line.push(name);
            }
        }
    }

    fn place(&mut self, job: &str) -> &mut Place {
        self.places.get_mut(job).unwrap()
    }

    // ─── Those that wait ───────────────────────────────────────────────────

    fn ask(&mut self, job: &'static str) {
        let is_known = self.view.line.contains(&job)
            || self.view.reserved.contains(job)
            || self.view.alive.contains(job);
        if is_known {
            return;
        }
        // The program that asked for it the last time has ended.
        if let Some(waiter) = self.place(job).waiter.take() {
            self.machine.gone.insert(waiter.file.front.unique);
        }
        self.fronts += 1;
        let front = Identity {
            pid: 100 + self.fronts,
            unique: u64::from(self.fronts.unsigned_abs()),
        };
        let need = &self.view.need[job];
        let asked = Asked {
            need: Need {
                memory: need.memory * GIB,
                cores: need.cores,
            },
            command: vec![job.to_owned()],
            folder: self.root.clone(),
        };
        let waiter = Waiter::ask(&self.folder, front, asked).unwrap();
        self.view.away.remove(job);
        *self.place(job) = Place {
            waiter: Some(waiter),
            ..Place::default()
        };
    }

    /// All that look do so for long enough that they pass the others.
    fn look_for_a_while(&mut self) {
        let has_away = self
            .view
            .line
            .iter()
            .any(|job| self.view.away.contains(job));
        for _ in 0..if has_away { 25 } else { 1 } {
            self.waiters_clock += TICK;
            for job in self.view.line.clone() {
                if !self.view.away.contains(job) {
                    let waiter = self
                        .places
                        .get_mut(job)
                        .and_then(|place| place.waiter.as_mut());
                    waiter
                        .unwrap()
                        .see(&self.folder, self.waiters_clock)
                        .unwrap();
                }
            }
        }
        self.waiters_clock += TICK;
    }

    /// Its next look may do either step. The other one than asked for is taken back.
    fn look(&mut self, job: &'static str, is_start: bool) {
        if !self.view.line.contains(&job) || self.view.away.contains(job) {
            return;
        }
        self.look_for_a_while();
        let settings = self.settings();
        let now = self.waiters_clock;
        let place = self.places.get_mut(job).unwrap();
        let waiter = place.waiter.as_mut().unwrap();
        let before = waiter.file.clone();
        let turn = waiter
            .look(&self.folder, &mut self.machine, &settings, now)
            .unwrap();
        match (turn, is_start) {
            (Turn::Start, true) => {
                waiter.file.guard = 1;
                self.folder.save_job(&waiter.file).unwrap();
                place.guard.number = 1;
                self.folder
                    .save_guard(waiter.file.id, &place.guard)
                    .unwrap();
                self.view.alive.insert(job);
                if self.view.first() != Some(job) {
                    self.view.passed.insert(job);
                }
            }
            (Turn::Refused(_), false) => {
                self.machine.gone.insert(waiter.file.front.unique);
                place.waiter = None;
            }
            (Turn::Wait(_), _) => {}
            (Turn::Start | Turn::Refused(_), _) => {
                self.folder.save_job(&before).unwrap();
                waiter.file = before;
            }
        }
    }

    // ─── Those that run ────────────────────────────────────────────────────

    fn save_guard(&mut self, job: &str) {
        let place = self.places.get_mut(job).unwrap();
        let id = place.waiter.as_ref().unwrap().file.id;
        self.folder.save_guard(id, &place.guard).unwrap();
    }

    fn grow(&mut self, job: &'static str) {
        if self.view.alive.contains(job) && self.view.grown.insert(job) {
            self.place(job).guard.used = 1;
            self.save_guard(job);
        }
    }

    fn end(&mut self, job: &'static str) {
        if self.view.alive.remove(job) {
            self.view.grown.remove(job);
            self.place(job).guard.used = 0;
            self.save_guard(job);
        }
    }

    /// Its guard writes that, and its front removes the files, sooner or later.
    fn release(&mut self, job: &'static str) {
        if !self.view.reserved.contains(job) || self.view.alive.contains(job) {
            return;
        }
        let id = self.place(job).waiter.as_ref().unwrap().file.id;
        if id.is_multiple_of(2) {
            self.folder.remove(id).unwrap();
        } else {
            self.place(job).guard.released = true;
            self.save_guard(job);
        }
        self.view.hanging.remove(job);
        self.view.passed.remove(job);
    }

    /// All guards look at all jobs.
    fn guards_look(&mut self, time: Duration) {
        self.guards_clock += time;
        for job in self.view.reserved.clone() {
            self.place(job).guard.count += 1;
            self.save_guard(job);
        }
        let jobs = self.folder.jobs().unwrap();
        for job in self.view.reserved.clone() {
            let now = self.guards_clock;
            self.place(job).low.look(&jobs, now);
        }
    }

    /// The machine is such that this is the one that uses most.
    fn stop_for_memory(&mut self, job: &'static str) {
        let runs = self.view.reserved.contains(job) && self.view.alive.contains(job);
        if !self.view.low || !runs || self.view.stopping.contains(job) {
            return;
        }
        for one in self.view.alive.clone() {
            self.place(one).guard.used = if one == job { 3 * GIB } else { 2 * GIB };
        }
        // Time does not pass while one is being stopped: whether that one dies in time is another step.
        let is_waiting = self
            .view
            .stopping
            .difference(&self.view.hanging)
            .next()
            .is_some();
        for _ in 0..12 {
            self.guards_look(if is_waiting { Duration::ZERO } else { TICK });
        }
        // Then all of them decide, each after a look of its own, and this one is the first.
        let mut all: Vec<&str> = self.view.alive.iter().copied().collect();
        all.sort_unstable_by_key(|one| *one != job);
        let spare_below = self.settings().spare_below;
        for one in all {
            self.guards_look(Duration::ZERO);
            let now = self.guards_clock;
            let jobs = self.folder.jobs().unwrap();
            let place = self.place(one);
            let id = place.waiter.as_ref().unwrap().file.id;
            let is_next = place
                .low
                .is_next(id, place.guard.used, &jobs, spare_below, now);
            if is_next && place.guard.reason.is_none() {
                place.guard.reason = Some(Reason::MemoryIsLow);
                self.save_guard(one);
            }
        }
        for one in self.view.alive.clone() {
            self.place(one).guard.used = u64::from(self.view.grown.contains(one));
            self.save_guard(one);
        }
    }

    fn does_not_die(&mut self, job: &'static str) {
        let is_stopping = self.view.stopping.contains(job) && self.view.alive.contains(job);
        if is_stopping && self.view.hanging.insert(job) {
            for _ in 0..12 {
                self.guards_look(TICK);
            }
        }
    }

    fn step(&mut self, action: &str, args: &[String]) -> &'static str {
        let job = || {
            JOBS.into_iter()
                .find(|job| args.first().is_some_and(|arg| arg == job))
                .unwrap()
        };
        let before = self.view.clone();
        match action.rsplit("::").next().unwrap_or(action) {
            "ask" => self.ask(job()),
            "start" => self.look(job(), true),
            "refuse" => self.look(job(), false),
            "lower_the_limit" => {
                self.view.memory = LOWERED_TO;
                self.write_settings();
            }
            "goes_away" => {
                if self.view.line.contains(&job()) {
                    self.view.away.insert(job());
                }
            }
            "comes_back" => {
                self.view.away.remove(job());
            }
            "grow" => self.grow(job()),
            "end" => self.end(job()),
            "release" => self.release(job()),
            "memory_runs_low" => self.view.low = true,
            "memory_is_back" => self.view.low = false,
            "stop_for_memory" => self.stop_for_memory(job()),
            "does_not_die" => self.does_not_die(job()),
            other => panic!("the driver does not know {other}"),
        }
        self.machine.is_low = self.view.low;
        self.see();
        // Who passed counts for as long as the first stays the first.
        if self.view.first() != before.first() {
            self.view.passed.clear();
        }
        if self.view == before {
            "refused"
        } else {
            "took"
        }
    }
}

fn main() {
    let root = std::env::temp_dir().join(format!("heavy-drive-queue-{}", std::process::id()));
    // All jobs can be given the same one of the needs.
    let all = std::env::args().nth(1).map(|at| at.parse().unwrap());
    let mut driver = Driver::new(root.clone(), 0, all);
    for line in io::stdin().lock().lines() {
        let answer = match serde_json::from_str(&line.unwrap()).unwrap() {
            Request::Reset { seed } => {
                driver = Driver::new(root.clone(), seed, all);
                serde_json::json!({ "state": driver.view })
            }
            Request::Step { action, args } => {
                let outcome = driver.step(&action, &args);
                serde_json::json!({ "outcome": outcome, "state": driver.view })
            }
            Request::Quit => break,
        };
        println!("{answer}");
    }
    let _ = std::fs::remove_dir_all(&driver.root);
}
