//! Spock's driver for specs/heavy-queue.spock. The waiters, the rule, the guards, whom they stop when memory is low, and all files
//! are the real ones. The commands, the memory of the machine and the clocks are played here.

use heavy::family::Member;
use heavy::files::{Folder, Job, Reason};
use heavy::guard::Guard;
use heavy::queue::Need;
use heavy::settings::Settings;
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
const SECOND: Duration = Duration::from_secs(1);
/// The machine sleeps.
const HOUR: Duration = Duration::from_secs(3_600);
const GIB: u64 = 1 << 30;
/// What the commands use is far below what they reserve, but above what the settings spare.
const PART: u64 = GIB / 16;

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
    settling: bool,
    passed: BTreeSet<&'static str>,
}

impl View {
    fn first(&self) -> Option<&'static str> {
        let mut line = self.line.iter().copied();
        line.find(|job| !self.away.contains(job))
    }
}

/// Every program runs but those that are gone.
struct Machine {
    gone: BTreeSet<u64>,
    is_low: bool,
    /// Each with what it uses. One that has ended uses nothing, and is gone a moment later.
    commands: Vec<(Process, u64)>,
}

impl System for Machine {
    fn processes(&mut self) -> io::Result<Vec<Process>> {
        Ok(self.commands.iter().map(|(process, _)| *process).collect())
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
    /// Nobody dies of it at once. That is a step of its own.
    fn signal(&mut self, process: Identity, _signal: c_int) -> io::Result<bool> {
        Ok(self.is_there(process))
    }
    fn footprint(&mut self, process: Identity) -> u64 {
        let mut commands = self.commands.iter();
        let command = commands.find(|(one, _)| one.id == process);
        command.map_or(0, |(_, used)| *used)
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
    guard: Option<Guard>,
    command: Option<Identity>,
}

struct Driver {
    root: PathBuf,
    folder: Folder,
    machine: Machine,
    places: BTreeMap<&'static str, Place>,
    programs: i32,
    /// Waiters and guards are programs of their own, and so are their clocks.
    waiters_clock: Duration,
    guards_clock: Duration,
    /// Since the last one was chosen to be stopped, without the time of sleep.
    since_a_choice: Duration,
    /// The guards have waited since the last job has gone, but not for long enough.
    has_waited: bool,
    /// Every second time, the guard of the one that is to be stopped was replaced just before.
    is_replaced: bool,
    view: View,
}

impl Driver {
    fn new(root: PathBuf, seed: usize, kinds: &[usize]) -> Driver {
        let _ = std::fs::remove_dir_all(&root);
        let folder = Folder::open(root.clone()).unwrap();
        let mut rest = seed;
        let need = JOBS.map(|job| {
            let (memory, cores) = NEEDS[kinds[rest % kinds.len()]];
            rest /= kinds.len();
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
            settling: false,
            passed: BTreeSet::new(),
        };
        let mut driver = Driver {
            root,
            folder,
            machine: Machine {
                gone: BTreeSet::new(),
                is_low: false,
                commands: Vec::new(),
            },
            places: JOBS.map(|job| (job, Place::default())).into(),
            programs: 0,
            waiters_clock: Duration::from_secs(1_000),
            guards_clock: Duration::from_secs(5_000),
            since_a_choice: Duration::ZERO,
            has_waited: false,
            is_replaced: false,
            view,
        };
        driver.write_settings();
        driver.see();
        driver
    }

    fn write_settings(&self) {
        let memory = self.view.memory;
        let text =
            format!(r#"{{"memory_gb": {memory}, "cores": 4, "jobs": 2, "spare_below_gb": 0.05}}"#);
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

    fn program(&mut self) -> Identity {
        self.programs += 1;
        Identity {
            pid: 100 + self.programs,
            unique: u64::from(self.programs.unsigned_abs()),
        }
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
        let front = self.program();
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
                self.view.alive.insert(job);
                self.start_command(job);
                self.start_guard(job);
                self.guards_look(&[job], Duration::ZERO, false);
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

    fn start_command(&mut self, job: &'static str) {
        let id = self.program();
        let place = self.places.get_mut(job).unwrap();
        let file = &mut place.waiter.as_mut().unwrap().file;
        let command = Process {
            id,
            parent: file.front.unique,
            version: id.pid,
            started_by: Some(1),
        };
        file.main = Some(Member::from(command));
        place.command = Some(id);
        self.machine.commands.push((command, 0));
    }

    /// As its front does it. The guard before it is gone then.
    fn start_guard(&mut self, job: &'static str) {
        let own = self.program();
        let place = self.places.get_mut(job).unwrap();
        let file = &mut place.waiter.as_mut().unwrap().file;
        file.guard += 1;
        file.guard_is = Some(own);
        self.folder.save_job(file).unwrap();
        let guard = Guard::new(&self.folder, file.id, file.guard, own, &mut self.machine);
        place.guard = guard.unwrap();
    }

    /// The guards of these jobs look, one after the other. Whether they see that memory is low is up to the caller.
    fn guards_look(&mut self, jobs: &[&'static str], time: Duration, is_low: bool) {
        self.guards_clock += time;
        self.since_a_choice += time.min(SECOND);
        self.machine.is_low = is_low;
        let settings = self.settings();
        for job in jobs {
            let guard = self.places.get_mut(job).and_then(|one| one.guard.as_mut());
            let now = self.guards_clock;
            let next = guard
                .unwrap()
                .look(&self.folder, &mut self.machine, &settings, now);
            next.unwrap();
        }
    }

    /// Those that have grown use a little, or this one uses most and all others less.
    fn use_memory(&mut self, most: Option<&str>) {
        for (name, place) in &self.places {
            let used = match most {
                _ if !self.view.alive.contains(name) => 0,
                None => u64::from(self.view.grown.contains(name)),
                Some(job) if job == *name => 3 * PART,
                Some(_) => 2 * PART,
            };
            let mut commands = self.machine.commands.iter_mut();
            if let Some(one) = commands.find(|(one, _)| Some(one.id) == place.command) {
                one.1 = used;
            }
        }
    }

    fn grow(&mut self, job: &'static str) {
        if self.view.alive.contains(job) && self.view.grown.insert(job) {
            self.use_memory(None);
            self.guards_look(&[job], Duration::ZERO, false);
        }
    }

    fn end(&mut self, job: &'static str) {
        if self.view.alive.remove(job) {
            self.view.grown.remove(job);
            self.use_memory(None);
            self.guards_look(&[job], Duration::ZERO, false);
        }
    }

    /// Its guard writes that, and its front removes the files, sooner or later.
    fn release(&mut self, job: &'static str) {
        if !self.view.reserved.contains(job) || self.view.alive.contains(job) {
            return;
        }
        let place = self.place(job);
        let id = place.waiter.as_ref().unwrap().file.id;
        let command = place.command.take().unwrap();
        self.machine.gone.insert(command.unique);
        self.machine.commands.retain(|(one, _)| one.id != command);
        while !self.folder.job(id).unwrap().unwrap().is_released() {
            self.guards_look(&[job], Duration::ZERO, false);
        }
        self.place(job).guard = None;
        if id.is_multiple_of(2) {
            self.folder.remove(id).unwrap();
        }
        self.view.hanging.remove(job);
        self.view.passed.remove(job);
        self.view.settling = self.view.low;
        self.has_waited = false;
    }

    fn count_of_stopped(&self) -> usize {
        let jobs = self.folder.jobs().unwrap();
        let is_stopped = |job: &&Job| job.is_running() && job.reason().is_some();
        jobs.iter().filter(is_stopped).count()
    }

    /// The machine is such that this is the one that uses most.
    fn stop_for_memory(&mut self, job: &'static str) {
        let runs = self.view.reserved.contains(job) && self.view.alive.contains(job);
        if !runs || self.view.stopping.contains(job) {
            return;
        }
        // The others decide first, each time.
        let others = self.view.reserved.iter().copied();
        let others: Vec<&'static str> = others.filter(|one| *one != job).collect();
        let all: Vec<&'static str> = others.iter().copied().chain([job]).collect();
        let is_low = self.view.low;
        self.use_memory(Some(job));
        self.guards_look(&all, Duration::ZERO, false);
        let is_waiting = self
            .view
            .stopping
            .difference(&self.view.hanging)
            .next()
            .is_some();
        if is_waiting {
            // Whether that one dies in time is another step.
            for _ in 0..2 {
                if self.since_a_choice < 4 * SECOND {
                    self.guards_look(&all, TICK, is_low);
                }
            }
        } else if self.view.settling {
            // Whether enough time passes is another step too. The machine sleeps meanwhile.
            if !std::mem::replace(&mut self.has_waited, true) {
                for time in [TICK, HOUR, TICK] {
                    self.guards_look(&all, time, is_low);
                }
            }
        } else {
            self.is_replaced = !self.is_replaced;
            if self.is_replaced {
                self.start_guard(job);
                for _ in 0..2 {
                    self.guards_look(&others, TICK, is_low);
                }
            }
            let before = self.count_of_stopped();
            for _ in 0..if is_low { 16 } else { 1 } {
                if self.count_of_stopped() > before {
                    break;
                }
                self.guards_look(&all, TICK, is_low);
            }
            self.since_a_choice = Duration::ZERO;
        }
        self.use_memory(None);
        self.guards_look(&all, Duration::ZERO, false);
    }

    fn does_not_die(&mut self, job: &'static str) {
        let is_stopping = self.view.stopping.contains(job) && self.view.alive.contains(job);
        if is_stopping && self.view.hanging.insert(job) {
            let all: Vec<&'static str> = self.view.reserved.iter().copied().collect();
            for _ in 0..12 {
                self.guards_look(&all, TICK, false);
            }
            self.view.settling = false;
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
            "memory_is_back" => {
                self.view.low = false;
                self.view.settling = false;
            }
            "a_moment_passes" => self.view.settling = false,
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
    // The jobs can be given only some of the needs.
    let kinds: Vec<usize> = match std::env::args().nth(1) {
        Some(some) => some.split(',').map(|at| at.parse().unwrap()).collect(),
        None => (0..NEEDS.len()).collect(),
    };
    let mut driver = Driver::new(root.clone(), 0, &kinds);
    for line in io::stdin().lock().lines() {
        let answer = match serde_json::from_str(&line.unwrap()).unwrap() {
            Request::Reset { seed } => {
                driver = Driver::new(root.clone(), seed, &kinds);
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
