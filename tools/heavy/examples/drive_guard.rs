//! Spock's driver for specs/heavy-guard.spock. The front, the guards, the other program that takes over and their files are the
//! real ones. The kernel, the processes of the job and the clocks are played here.
//!
//! A real look does several steps of the model at once. So the kernel that is played here shows a process that is not known yet
//! only in the step that finds it, and one that was killed dies only in the step that stops it. Both can take that long.

use heavy::family::Member;
use heavy::files::{Folder, Job, Reason};
use heavy::front::{Child, Children, Front, NotStarted, Step, Told};
use heavy::guard::{Guard, Next};
use heavy::others::Others;
use heavy::queue::Need;
use heavy::settings::{GIB, Settings};
use heavy::system::{Identity, Mark, Memory, Process, System};
use heavy::waiter::{Asked, Turn, Waiter};
use processes::Pressure;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::c_int;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

const NAMES: [&str; 3] = ["Main", "Middle", "Last"];
const MAIN: usize = 0;
const MIDDLE: usize = 1;
const LAST: usize = 2;
const TICK: Duration = Duration::from_millis(400);
/// Longer than anybody waits for anything.
const ROUNDS: usize = 20;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Request {
    Reset,
    Step { action: String, args: Vec<Value> },
    Quit,
}

#[derive(Serialize)]
struct Answer {
    outcome: &'static str,
    state: View,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
enum Life {
    NotYet,
    Waits,
    Runs,
    Ended,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
enum FrontIs {
    Present,
    Halted,
    Killed,
    Left,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
enum GuardIs {
    Never,
    Watches,
    Stuck,
    Dead,
}

/// The state of the model.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct View {
    reserved: bool,
    front: FrontIs,
    guard: GuardIs,
    main: Life,
    middle: Life,
    last: Life,
    noted: BTreeSet<&'static str>,
    over: bool,
    reason: &'static str,
    guards_fail: bool,
    front_can_look: bool,
    late: bool,
    told: &'static str,
    kills: u32,
    halts: u32,
    reused: bool,
    main_was_stopped: bool,
    stranger_was_stopped: bool,
}

/// How the job behaves.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Plays {
    /// It keeps the mark, and the kernel tells of each fork.
    Openly,
    /// The kernel tells of nothing.
    Silently,
    /// It drops the mark, and starts nothing while there is no guard.
    WithoutMark,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Target {
    Front,
    Guard,
    Job(usize),
}

struct World {
    folder: Rc<Folder>,
    id: u64,
    plays: Plays,
    numbers: i32,
    front: Identity,
    front_is: FrontIs,
    guard: Identity,
    guard_is: GuardIs,
    late: bool,
    job: [Option<Process>; 3],
    life: [Life; 3],
    news: Vec<Process>,
    /// Whom a look may see: the known ones, and whoever is to be found.
    visible: [bool; 3],
    /// Who dies of SIGKILL now.
    mortal: Option<Target>,
    uses_too_much: bool,
    guards_fail: bool,
    front_can_look: bool,
    main_was_stopped: bool,
    stranger: Option<Process>,
    stranger_was_stopped: bool,
}

impl World {
    fn process(&mut self, parent: Identity, started_by: i32) -> Process {
        self.numbers += 10;
        Process {
            id: Identity {
                pid: self.numbers,
                unique: u64::try_from(self.numbers).unwrap() + 1_000,
            },
            parent: parent.unique,
            version: self.numbers + 5_000,
            started_by: Some(started_by),
        }
    }

    fn is_in_job(&self, id: Identity) -> Option<usize> {
        self.job
            .iter()
            .position(|one| one.is_some_and(|one| one.id == id))
    }

    fn runs(&self, id: Identity) -> bool {
        if id == self.front {
            return matches!(self.front_is, FrontIs::Present | FrontIs::Halted);
        }
        if id == self.guard {
            return matches!(self.guard_is, GuardIs::Watches | GuardIs::Stuck);
        }
        self.is_in_job(id).is_some_and(|at| self.is_alive(at))
    }

    fn is_alive(&self, at: usize) -> bool {
        matches!(self.life[at], Life::Waits | Life::Runs)
    }

    /// If the program that stops it were killed now, would the caller still hear why?
    fn is_explained(&self) -> bool {
        let job = self.folder.job(self.id).unwrap();
        !self.is_alive(MAIN)
            || !self.runs(self.front)
            || job.is_none_or(|job| job.reason().is_some())
    }

    fn dies(&mut self, at: usize) {
        self.life[at] = Life::Ended;
        self.main_was_stopped |= at == MAIN;
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Who {
    Front,
    Guard,
    Other,
}

struct Kernel {
    world: Rc<RefCell<World>>,
    asked_by: Who,
}

impl System for Kernel {
    fn processes(&mut self) -> io::Result<Vec<Process>> {
        let world = self.world.borrow();
        if self.asked_by == Who::Front && !world.front_can_look {
            return Err(io::Error::other("it does not say"));
        }
        let own = |id: Identity, parent: u64| Process {
            id,
            parent,
            version: id.pid,
            started_by: Some(1),
        };
        let mut list = Vec::new();
        for (id, parent) in [(world.front, 1), (world.guard, world.front.unique)] {
            if world.runs(id) {
                list.push(own(id, parent));
            }
        }
        list.extend(world.stranger);
        for (at, process) in world.job.iter().enumerate() {
            let Some(mut process) = *process else {
                continue;
            };
            if !world.is_alive(at) || !world.visible[at] {
                continue;
            }
            if at > 0 && world.life[at - 1] != Life::Runs {
                process.parent = 1;
            }
            list.push(process);
        }
        // A child can stand before its parent.
        list.reverse();
        Ok(list)
    }

    fn news(&mut self) -> Vec<Process> {
        if self.asked_by == Who::Guard {
            std::mem::take(&mut self.world.borrow_mut().news)
        } else {
            Vec::new()
        }
    }

    fn follow(&mut self, _process: Identity) {}

    fn shows(&mut self, process: &Process, mark: &Mark) -> bool {
        let world = self.world.borrow();
        assert!(!mark.word.is_empty());
        // The programs of the queue have the marked file open too.
        process.id == world.front
            || process.id == world.guard
            || (world.plays != Plays::WithoutMark && world.is_in_job(process.id).is_some())
    }

    fn is_there(&mut self, process: Identity) -> bool {
        self.world.borrow().runs(process)
    }

    fn signal(&mut self, process: Identity, signal: c_int) -> io::Result<bool> {
        let mut world = self.world.borrow_mut();
        if !world.runs(process) {
            return Ok(false);
        }
        let target = if process == world.front {
            Target::Front
        } else if process == world.guard {
            Target::Guard
        } else {
            match world.is_in_job(process) {
                Some(at) => Target::Job(at),
                None => {
                    world.stranger_was_stopped = true;
                    return Ok(true);
                }
            }
        };
        match target {
            Target::Job(at) => {
                let is_late = signal == libc::SIGKILL && world.mortal == Some(target);
                if is_late || !world.is_explained() {
                    world.dies(at);
                }
            }
            Target::Front if world.mortal == Some(target) => world.front_is = FrontIs::Killed,
            Target::Guard if world.mortal == Some(target) => {
                world.guard_is = GuardIs::Dead;
                world.late = true;
            }
            Target::Front | Target::Guard => {}
        }
        Ok(true)
    }

    fn footprint(&mut self, _process: Identity) -> u64 {
        if self.world.borrow().uses_too_much {
            100 * GIB
        } else {
            1 << 20
        }
    }

    fn name(&mut self, process: Identity) -> String {
        process.pid.to_string()
    }

    fn memory(&mut self) -> io::Result<Memory> {
        Ok(Memory {
            pressure: Pressure::Normal,
            available: 50,
        })
    }
}

/// The children of the front.
struct Family(Rc<RefCell<World>>);

impl Children for Family {
    fn start_guard(&mut self, _job: &heavy::files::JobFile) -> io::Result<Identity> {
        let mut world = self.0.borrow_mut();
        assert!(!world.runs(world.guard), "two guards at once");
        let front = world.front;
        world.guard = world.process(front, 1).id;
        if !world.guards_fail {
            world.guard_is = GuardIs::Watches;
        }
        Ok(world.guard)
    }

    fn guard(&mut self) -> Child<bool> {
        let world = self.0.borrow();
        if world.runs(world.guard) {
            Child::Runs
        } else {
            Child::Ended(false)
        }
    }

    fn end_guard(&mut self) {
        let mut world = self.0.borrow_mut();
        if world.runs(world.guard) {
            world.guard_is = GuardIs::Dead;
            world.late = true;
        }
    }

    fn start_command(&mut self) -> Result<Member, NotStarted> {
        let mut world = self.0.borrow_mut();
        let front = world.front;
        let main = world.process(front, 1);
        world.job[MAIN] = Some(main);
        world.life[MAIN] = Life::Waits;
        Ok(Member::from(main))
    }

    fn let_command_go(&mut self) {
        self.0.borrow_mut().life[MAIN] = Life::Runs;
    }

    fn command(&mut self) -> Child<()> {
        if self.0.borrow().is_alive(MAIN) {
            Child::Runs
        } else {
            Child::Ended(())
        }
    }
}

struct Driver {
    root: PathBuf,
    folder: Rc<Folder>,
    settings: Settings,
    world: Rc<RefCell<World>>,
    front: Option<Front>,
    guard: Option<Guard>,
    others: Others,
    /// Was ended while it wrote.
    old: Option<Guard>,
    /// Each program has its own clock.
    front_clock: Duration,
    guard_clock: Duration,
    other_clock: Duration,
    /// How the front has ended, once it wants to.
    ends: Option<Told>,
    /// As in the model.
    most_hits: u32,
    view: View,
}

fn settings(root: &Path) -> Settings {
    let file = root.join("settings.json");
    std::fs::write(&file, r#"{"memory_gb": 4, "cores": 4, "jobs": 4}"#).unwrap();
    Settings::read(&file).unwrap()
}

impl Driver {
    fn new(root: PathBuf, plays: Plays, most_hits: u32) -> Driver {
        let _ = std::fs::remove_dir_all(&root);
        let folder = Rc::new(Folder::open(root.clone()).unwrap());
        let settings = settings(&root);
        let front = Identity {
            pid: 100,
            unique: 1_100,
        };
        let asked = Asked {
            need: Need {
                memory: GIB,
                cores: 1,
            },
            command: vec!["work".to_owned()],
            folder: root.clone(),
        };
        let mut waiter = Waiter::ask(&folder, front, asked).unwrap();
        let world = Rc::new(RefCell::new(World {
            folder: Rc::clone(&folder),
            id: waiter.file.id,
            plays,
            numbers: 200,
            front,
            front_is: FrontIs::Present,
            guard: Identity { pid: 0, unique: 0 },
            guard_is: GuardIs::Never,
            late: false,
            job: [None; 3],
            life: [Life::NotYet; 3],
            news: Vec::new(),
            visible: [false; 3],
            mortal: None,
            uses_too_much: false,
            guards_fail: false,
            front_can_look: true,
            main_was_stopped: false,
            stranger: None,
            stranger_was_stopped: false,
        }));
        let start = Duration::from_secs(1_000);
        let mut kernel = Kernel {
            world: Rc::clone(&world),
            asked_by: Who::Front,
        };
        let turn = waiter.look(&folder, &mut kernel, &settings, start).unwrap();
        assert_eq!(turn, Turn::Start);
        let other = Identity {
            pid: 99,
            unique: 1_099,
        };
        let view = View {
            reserved: true,
            front: FrontIs::Present,
            guard: GuardIs::Never,
            main: Life::NotYet,
            middle: Life::NotYet,
            last: Life::NotYet,
            noted: BTreeSet::new(),
            over: false,
            reason: "NoReason",
            guards_fail: false,
            front_can_look: true,
            late: false,
            told: "Nothing",
            kills: 0,
            halts: 0,
            reused: false,
            main_was_stopped: false,
            stranger_was_stopped: false,
        };
        let mut driver = Driver {
            root,
            folder,
            settings,
            world,
            front: Some(Front::new(waiter.file)),
            guard: None,
            others: Others::new(other),
            old: None,
            front_clock: start,
            guard_clock: start,
            other_clock: start,
            ends: None,
            most_hits,
            view,
        };
        driver.see();
        driver
    }

    fn kernel(&self, asked_by: Who) -> Kernel {
        Kernel {
            world: Rc::clone(&self.world),
            asked_by,
        }
    }

    fn job(&self) -> Option<Job> {
        self.folder.job(self.world.borrow().id).unwrap()
    }

    /// Reads the files again.
    fn see(&mut self) {
        let job = self.job();
        let world = self.world.borrow();
        let view = &mut self.view;
        view.reserved = job.as_ref().is_some_and(Job::is_running);
        view.front = world.front_is;
        view.guard = world.guard_is;
        [view.main, view.middle, view.last] = world.life;
        if let Some(job) = &job {
            let taken = self.others.known(world.id);
            for (at, name) in NAMES.into_iter().enumerate() {
                let is_known = world.job[at].is_some_and(|one| {
                    let guards = job.guards.iter().flat_map(|guard| &guard.known);
                    let mut known = guards.chain(&job.file.known).chain(&taken);
                    known.any(|member| member.id == one.id)
                });
                // The files forget those that have ended.
                if is_known {
                    view.noted.insert(name);
                } else if world.is_alive(at) {
                    view.noted.remove(name);
                }
            }
            view.reason = match job.reason() {
                None => "NoReason",
                Some(Reason::OverBudget(_)) => "Over",
                Some(Reason::NoGuardLives) => "NoGuardLives",
                Some(Reason::MemoryIsLow) => "MemoryIsLow",
            };
        }
        view.guards_fail = world.guards_fail;
        view.front_can_look = world.front_can_look;
        view.late = world.late;
        view.main_was_stopped = world.main_was_stopped;
        view.reused = world.stranger.is_some();
        view.stranger_was_stopped = world.stranger_was_stopped;
    }

    // ─── The programs ──────────────────────────────────────────────────────

    /// The known processes, and perhaps one more.
    fn show(&mut self, more: Option<usize>) {
        let mut world = self.world.borrow_mut();
        for (at, name) in NAMES.into_iter().enumerate() {
            world.visible[at] = more == Some(at) || self.view.noted.contains(name);
        }
    }

    /// Something runs, but nothing that is known. A real look would find it, so none is made unless it may.
    fn would_be_misled(&self) -> bool {
        let world = self.world.borrow();
        let runs = |at: usize| world.is_alive(at);
        let is_known = |at: usize| self.view.noted.contains(NAMES[at]);
        (0..3).any(runs) && !(0..3).any(|at| runs(at) && is_known(at))
    }

    fn step_front(&mut self) {
        let mut kernel = self.kernel(Who::Front);
        let mut children = Family(Rc::clone(&self.world));
        let Some(front) = self.front.as_mut().filter(|_| self.ends.is_none()) else {
            return;
        };
        let step = front.step(&self.folder, &mut kernel, &mut children, self.front_clock);
        if let Step::Leave(told, _) = step.unwrap() {
            self.ends = Some(told);
        }
    }

    fn step_guard(&mut self) {
        self.guard_clock += TICK;
        let mut kernel = self.kernel(Who::Guard);
        let Some(guard) = &mut self.guard else { return };
        let next = guard.look(&self.folder, &mut kernel, &self.settings, self.guard_clock);
        if next.unwrap() == Next::Done {
            self.guard = None;
            self.world.borrow_mut().guard_is = GuardIs::Dead;
        }
    }

    fn step_other(&mut self) {
        self.other_clock += TICK;
        let mut kernel = self.kernel(Who::Other);
        let jobs = self.folder.jobs().unwrap();
        let clock = self.other_clock;
        self.others
            .look(&jobs, &self.folder, &mut kernel, clock)
            .unwrap();
    }

    /// What a guard does while others look at it, as far as they can see.
    fn guard_goes_on(&mut self) {
        let id = self.world.borrow().id;
        if let Some(mut file) = self.job().and_then(|job| job.guard().cloned()) {
            file.count += 1;
            self.folder.save_guard(id, &file).unwrap();
        }
    }

    fn is_present(&self) -> bool {
        self.view.front == FrontIs::Present
    }

    fn no_guard_lives(&self) -> bool {
        self.is_present() && self.view.guards_fail && self.view.guard == GuardIs::Dead
    }

    /// The front does the work of a guard, unless it can still refuse the job. It has tried to start some first.
    fn front_acts(&self) -> bool {
        self.no_guard_lives() && !matches!(self.view.main, Life::NotYet | Life::Waits)
    }

    fn give_up(&mut self) {
        for _ in 0..ROUNDS {
            if self.ends.is_some() || self.front.as_ref().is_some_and(Front::is_alone) {
                return;
            }
            self.step_front();
        }
    }

    /// Whoever looks after the job now looks once.
    fn somebody_looks(&mut self) {
        if self.view.guard == GuardIs::Watches {
            self.step_guard();
        } else if self.front_acts() {
            self.give_up();
            self.step_front();
        } else if matches!(self.view.front, FrontIs::Killed | FrontIs::Left)
            && self.view.guard != GuardIs::Stuck
        {
            self.step_other();
        }
    }

    fn somebody_acts(&self) -> bool {
        let is_gone = matches!(self.view.front, FrontIs::Killed | FrontIs::Left);
        match self.view.guard {
            GuardIs::Watches => true,
            GuardIs::Stuck => false,
            GuardIs::Dead => is_gone || self.front_acts(),
            GuardIs::Never => is_gone,
        }
    }

    // ─── The steps of the model ────────────────────────────────────────────

    fn start_guard(&mut self) {
        let has_none = matches!(self.view.guard, GuardIs::Never | GuardIs::Dead);
        if !self.is_present() || !has_none || !self.view.reserved || self.view.guards_fail {
            return;
        }
        self.step_front();
        if self.world.borrow().guard_is != GuardIs::Watches {
            return;
        }
        let Some(job) = self.job() else { return };
        let mut kernel = self.kernel(Who::Guard);
        let own = self.world.borrow().guard;
        let guard = Guard::new(&self.folder, job.file.id, job.file.guard, own, &mut kernel);
        self.guard = guard.unwrap();
        self.step_guard();
    }

    fn start_job(&mut self, main: Life) {
        let has_guard = matches!(self.view.guard, GuardIs::Watches | GuardIs::Stuck);
        if self.is_present() && has_guard && self.view.main == main {
            self.step_front();
        }
    }

    fn front_ends_a_stuck_guard(&mut self) {
        // By then, it has started the command if it can.
        let can_start = match self.view.main {
            Life::NotYet => true,
            Life::Waits => self.view.noted.contains(NAMES[MAIN]),
            Life::Runs | Life::Ended => false,
        };
        if !self.is_present() || self.no_guard_lives() || !self.view.reserved || can_start {
            return;
        }
        for _ in 0..ROUNDS {
            match self.world.borrow().guard_is {
                GuardIs::Stuck => {}
                GuardIs::Watches => {}
                GuardIs::Dead | GuardIs::Never => return,
            }
            if self.view.guard == GuardIs::Watches {
                self.guard_goes_on();
            }
            self.front_clock += TICK;
            self.step_front();
        }
    }

    fn guards_begin_to_fail(&mut self, front_can_look: bool) {
        // With one hit, they never fail by themselves.
        if self.most_hits == 1 || self.view.guards_fail || self.view.guard == GuardIs::Never {
            return;
        }
        self.guard = None;
        let mut world = self.world.borrow_mut();
        world.guards_fail = true;
        world.front_can_look = front_can_look;
        world.guard_is = GuardIs::Dead;
    }

    fn leaves(&mut self) {
        if let Some(told) = self.ends.take() {
            self.view.told = match told {
                Told::ItsOwnEnd => "ItsOwnEnd",
                Told::Stopped(Reason::OverBudget(_)) => "OverBudget",
                Told::Stopped(Reason::NoGuardLives) | Told::CannotGuard => "GuardsFailed",
                Told::Stopped(Reason::MemoryIsLow) => "MemoryIsLow",
                Told::NotStarted(_) => "NotStarted",
                Told::Lost => "Lost",
            };
            self.front = None;
            self.world.borrow_mut().front_is = FrontIs::Left;
        }
    }

    fn front_refuses(&mut self) {
        if self.no_guard_lives() && !self.front_acts() && self.view.reserved {
            self.show(Some(MAIN));
            self.world.borrow_mut().mortal = Some(Target::Job(MAIN));
            for _ in 0..ROUNDS {
                self.step_front();
            }
            self.leaves();
        }
    }

    fn front_reports(&mut self) {
        if !self.is_present() || self.view.main != Life::Ended {
            return;
        }
        if self.view.reserved && self.view.guard != GuardIs::Watches {
            return;
        }
        for _ in 0..3 {
            self.step_front();
        }
        self.leaves();
    }

    fn front_leaves_the_rest(&mut self) {
        if self.front_acts() && !self.view.front_can_look {
            self.give_up();
            for _ in 0..3 {
                self.step_front();
            }
            self.leaves();
        }
    }

    fn start(&mut self, at: usize) {
        let watches = self.view.guard == GuardIs::Watches;
        {
            let mut world = self.world.borrow_mut();
            let can_start = world.life[at - 1] == Life::Runs
                && world.life[at] == Life::NotYet
                && (watches || world.plays != Plays::WithoutMark);
            if !can_start {
                return;
            }
            // It becomes another program first. No list ever shows that version before.
            let mut parent = world.job[at - 1].unwrap();
            parent.version += 1;
            world.job[at - 1] = Some(parent);
            let process = world.process(parent.id, parent.version);
            world.job[at] = Some(process);
            world.life[at] = Life::Runs;
            if world.plays == Plays::Silently {
                return;
            }
            if watches {
                world.news = vec![parent, process];
            }
        }
        if watches {
            self.show(Some(at));
            self.step_guard();
        }
    }

    fn ends(&mut self, at: usize) {
        let mut world = self.world.borrow_mut();
        if world.life[at] == Life::Runs {
            world.life[at] = Life::Ended;
        }
    }

    fn process_id_is_reused(&mut self) {
        let mut world = self.world.borrow_mut();
        if world.life[LAST] == Life::Ended && world.stranger.is_none() {
            let mut stranger = world.process(Identity { pid: 1, unique: 1 }, 1);
            stranger.id.pid = world.job[LAST].unwrap().id.pid;
            world.stranger = Some(stranger);
        }
    }

    fn may_be_hit(&self) -> bool {
        self.view.kills + self.view.halts < self.most_hits
    }

    fn kill_front(&mut self) {
        if matches!(self.view.front, FrontIs::Present | FrontIs::Halted) && self.may_be_hit() {
            self.front = None;
            self.ends = None;
            self.world.borrow_mut().front_is = FrontIs::Killed;
            self.view.kills += 1;
        }
    }

    fn kill_guard(&mut self) {
        if matches!(self.view.guard, GuardIs::Watches | GuardIs::Stuck) && self.may_be_hit() {
            self.guard = None;
            self.world.borrow_mut().guard_is = GuardIs::Dead;
            self.view.kills += 1;
            // It has worked for a while.
            self.front_clock += Duration::from_secs(3);
        }
    }

    fn stop_guard(&mut self) {
        if self.view.guard == GuardIs::Watches && self.may_be_hit() {
            self.world.borrow_mut().guard_is = GuardIs::Stuck;
            self.view.kills += 1;
        }
    }

    fn late_write(&mut self) {
        if let Some(mut old) = self.old.take() {
            old.save(&self.folder);
            self.world.borrow_mut().late = false;
        }
    }

    fn halt_front(&mut self) {
        if self.is_present() && self.may_be_hit() {
            self.world.borrow_mut().front_is = FrontIs::Halted;
            self.view.halts += 1;
        }
    }

    fn continue_front(&mut self) {
        if self.view.front == FrontIs::Halted {
            self.world.borrow_mut().front_is = FrontIs::Present;
        }
    }

    /// A front that runs replaces its guard long before.
    fn another_ends(&mut self, target: Target) {
        if self.is_present() || !self.view.reserved {
            return;
        }
        let is_stuck = self.view.guard == GuardIs::Stuck;
        let is_gone = matches!(self.view.front, FrontIs::Killed | FrontIs::Left);
        let is_guarded = matches!(self.view.guard, GuardIs::Watches | GuardIs::Stuck);
        // Without either, it does something else. It ends both at once, which are two steps here.
        if (is_gone && !is_guarded) || (target == Target::Front && is_stuck) {
            return;
        }
        self.world.borrow_mut().mortal = Some(target);
        for _ in 0..ROUNDS {
            if self.view.guard == GuardIs::Watches {
                self.guard_goes_on();
            }
            let was = (self.world.borrow().front_is, self.world.borrow().guard_is);
            self.step_other();
            let is = (self.world.borrow().front_is, self.world.borrow().guard_is);
            if is != was {
                break;
            }
        }
        if self.world.borrow().front_is == FrontIs::Killed && self.view.front == FrontIs::Halted {
            self.front = None;
            self.ends = None;
            self.view.halts -= 1;
            self.view.kills += 1;
        }
    }

    fn decide_over_budget(&mut self) {
        if self.view.guard != GuardIs::Watches || self.nothing_known_runs() {
            return;
        }
        self.world.borrow_mut().uses_too_much = self.view.over;
        self.step_guard();
        self.world.borrow_mut().uses_too_much = false;
    }

    fn nothing_known_runs(&self) -> bool {
        let world = self.world.borrow();
        let runs = |at: usize| world.is_alive(at) && self.view.noted.contains(NAMES[at]);
        !(0..3).any(runs)
    }

    fn find(&mut self, at: usize) {
        let is_new = !self.view.noted.contains(NAMES[at]);
        let runs = self.world.borrow().is_alive(at);
        if runs && is_new && self.somebody_acts() {
            self.show(Some(at));
            self.somebody_looks();
        }
    }

    fn stop(&mut self, at: usize) {
        if self.would_be_misled() || self.nothing_known_runs() || !self.somebody_acts() {
            return;
        }
        self.world.borrow_mut().mortal = Some(Target::Job(at));
        for _ in 0..ROUNDS {
            if !self.world.borrow().is_alive(at) {
                return;
            }
            self.somebody_looks();
        }
    }

    fn release(&mut self) {
        // To find somebody is another step.
        let world = self.world.borrow();
        let runs = |at: usize| world.is_alive(at);
        let is_new = |at: usize| runs(at) && !self.view.noted.contains(NAMES[at]);
        let would_find = (0..3).any(is_new);
        drop(world);
        if would_find || !self.view.reserved || !self.somebody_acts() {
            return;
        }
        for _ in 0..ROUNDS {
            if !self.job().is_some_and(|job| job.is_running()) || self.ends.is_some() {
                return;
            }
            self.somebody_looks();
        }
    }

    fn step(&mut self, action: &str, args: &[Value]) -> &'static str {
        let at = || {
            let name = args.first().and_then(Value::as_str);
            NAMES.iter().position(|known| Some(*known) == name).unwrap()
        };
        let before = self.view.clone();
        self.show(None);
        self.world.borrow_mut().mortal = None;
        match action.rsplit("::").next().unwrap_or(action) {
            "start_guard" => self.start_guard(),
            "prepare_job" => self.start_job(Life::NotYet),
            "start_job" => self.start_job(Life::Waits),
            "front_ends_a_stuck_guard" => self.front_ends_a_stuck_guard(),
            "front_gives_up" => {
                if self.front_acts() && self.view.main == Life::Runs {
                    self.give_up();
                }
            }
            "front_refuses" => self.front_refuses(),
            "guards_begin_to_fail" => self.guards_begin_to_fail(args[0].as_bool().unwrap()),
            "front_reports" => self.front_reports(),
            "front_leaves_the_rest" => self.front_leaves_the_rest(),
            "start_middle" => self.start(MIDDLE),
            "start_last" => self.start(LAST),
            "ends" => self.ends(at()),
            "goes_over_budget" => {
                let views = [self.view.main, self.view.middle, self.view.last];
                self.view.over |= views.contains(&Life::Runs);
            }
            "kill_front" => self.kill_front(),
            "kill_guard" => self.kill_guard(),
            "stop_guard" => self.stop_guard(),
            "late_write" => self.late_write(),
            "halt_front" => self.halt_front(),
            "continue_front" => self.continue_front(),
            "another_ends_a_stuck_guard" => self.another_ends(Target::Guard),
            "another_ends_a_halted_front" => self.another_ends(Target::Front),
            "decide_over_budget" => self.decide_over_budget(),
            "find" => self.find(at()),
            "stop" => self.stop(at()),
            "release" => self.release(),
            "process_id_is_reused" => self.process_id_is_reused(),
            other => panic!("the driver does not know {other}"),
        }
        let is_late = self.world.borrow().late;
        if is_late && self.guard.is_some() && self.world.borrow().guard_is == GuardIs::Dead {
            self.old = self.guard.take();
        }
        self.see();
        if self.view == before {
            "refused"
        } else {
            "took"
        }
    }
}

fn main() {
    let plays = match std::env::args().nth(1).as_deref() {
        Some("openly") => Plays::Openly,
        Some("silently") => Plays::Silently,
        Some("without_mark") => Plays::WithoutMark,
        _ => panic!("drive_guard openly|silently|without_mark [hits]"),
    };
    let most_hits = std::env::args()
        .nth(2)
        .map_or(3, |hits| hits.parse().unwrap());
    let root = std::env::temp_dir().join(format!("heavy-drive-guard-{}", std::process::id()));
    let mut driver = Driver::new(root.clone(), plays, most_hits);
    for line in io::stdin().lock().lines() {
        let answer = match serde_json::from_str(&line.unwrap()).unwrap() {
            Request::Reset => {
                driver = Driver::new(root.clone(), plays, most_hits);
                serde_json::json!({ "state": driver.view })
            }
            Request::Step { action, args } => {
                let outcome = driver.step(&action, &args);
                let state = driver.view.clone();
                serde_json::to_value(Answer { outcome, state }).unwrap()
            }
            Request::Quit => break,
        };
        println!("{answer}");
    }
    let _ = std::fs::remove_dir_all(&driver.root);
}
