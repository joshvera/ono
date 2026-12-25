//! The program that the caller started, while its job runs. It keeps a guard alive, starts the command, and leaves last.

use crate::family::Member;
use crate::files::{Folder, Job, JobFile, Reason};
use crate::journal;
use crate::keeper::Keeper;
use crate::system::{Identity, System};
use crate::watch::Watch;
use std::io;
use std::time::Duration;

/// A guard that has not looked for so long is ended and replaced.
const LATE: Duration = Duration::from_secs(2);
/// One that ended sooner did not work at all.
const AT_ONCE: Duration = Duration::from_secs(2);
/// After so many of those in a row, no other is started.
const MOST_FAILURES: u32 = 3;

/// How a child of the front is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Child<End> {
    Runs,
    Ended(End),
}

/// Why the command did not start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotStarted(pub i32);

/// The children of the front.
pub trait Children {
    fn start_guard(&mut self, job: &JobFile) -> io::Result<Identity>;
    /// Has it refused the job, because it cannot work here?
    fn guard(&mut self) -> Child<bool>;
    /// Returns once it is gone.
    fn end_guard(&mut self);
    /// Halted, before its first step.
    fn start_command(&mut self) -> Result<Member, NotStarted>;
    fn let_command_go(&mut self);
    /// Whether it has ended. How is known to the caller of the front.
    fn command(&mut self) -> Child<()>;
}

/// What to tell the caller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Told {
    ItsOwnEnd,
    NotStarted(i32),
    Stopped(Reason),
    /// No guard could work, before the command was started.
    CannotGuard,
    /// Its files were deleted, or another program has ended it.
    Lost,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Step {
    GoOn,
    /// With the job as it was last read.
    Leave(Told, Option<Box<Job>>),
}

#[derive(Debug, Eq, PartialEq)]
enum Command {
    NotStarted,
    IsHalted,
    Runs,
    Ended,
    Failed(i32),
}

#[derive(Debug)]
pub struct Front {
    pub file: JobFile,
    /// When the present guard was started.
    guard: Option<Duration>,
    failures: u32,
    watch: Watch<u32>,
    command: Command,
    /// It was let go, so it can have started others.
    has_run: bool,
    /// It does the work of a guard itself.
    alone: Option<Keeper>,
    /// Somebody deleted its files.
    is_lost: bool,
    last: Option<Job>,
}

impl Front {
    pub fn new(file: JobFile) -> Front {
        Front {
            file,
            guard: None,
            failures: 0,
            watch: Watch::default(),
            command: Command::NotStarted,
            has_run: false,
            alone: None,
            is_lost: false,
            last: None,
        }
    }

    pub fn is_alone(&self) -> bool {
        self.alone.is_some()
    }

    pub fn command_runs(&self) -> bool {
        self.command == Command::Runs
    }

    pub fn step(
        &mut self,
        folder: &Folder,
        system: &mut impl System,
        children: &mut impl Children,
        now: Duration,
    ) -> io::Result<Step> {
        self.see_the_command(folder, children);
        if self.alone.is_some() {
            return self.act_alone(folder, system);
        }
        let Some(job) = folder.job(self.file.id)? else {
            return self.without_files(folder, system, children);
        };
        if job.is_released() {
            if self.command_is_there() {
                // The guard has seen its end first.
                return Ok(Step::GoOn);
            }
            children.end_guard();
            folder.remove(self.file.id)?;
            return Ok(self.leave(Some(job)));
        }
        self.keep_a_guard(folder, children, &job, now)?;
        if self.failures >= MOST_FAILURES {
            return self.give_up(folder, system, children, job);
        }
        if self.command == Command::NotStarted && children.guard() == Child::Ended(true) {
            folder.remove(self.file.id)?;
            return Ok(Step::Leave(Told::CannotGuard, Some(Box::new(job))));
        }
        // Not beside one that was started just now.
        if let Some(guard) = job.guard().filter(|guard| guard.number == self.file.guard) {
            self.start_the_command(folder, children, &guard.known)?;
        }
        self.last = Some(job);
        Ok(Step::GoOn)
    }

    fn see_the_command(&mut self, folder: &Folder, children: &mut impl Children) {
        if self.command_is_there() && children.command() == Child::Ended(()) {
            self.command = Command::Ended;
            self.file.main_has_ended = true;
        }
        // Again if it could not be written.
        if self.file.main_has_ended && self.alone.is_none() {
            let is_written = self
                .last
                .as_ref()
                .is_some_and(|job| job.file.main_has_ended);
            if !is_written {
                self.save_again(folder);
            }
        }
    }

    fn command_is_there(&self) -> bool {
        matches!(self.command, Command::IsHalted | Command::Runs)
    }

    /// Not if somebody has deleted the file. A full disk does not matter either.
    fn save_again(&self, folder: &Folder) {
        if let Ok(Some(_)) = folder.job_file(self.file.id) {
            let _ = folder.save_job(&self.file);
        }
    }

    fn keep_a_guard(
        &mut self,
        folder: &Folder,
        children: &mut impl Children,
        job: &Job,
        now: Duration,
    ) -> io::Result<()> {
        if let Some(since) = self.guard {
            let count = job.guard().map_or(0, |guard| guard.count);
            self.watch.look(now, [(self.file.guard, count)]);
            match children.guard() {
                Child::Runs if self.watch.is_late(&self.file.guard, LATE) => {
                    // The next step starts another.
                    children.end_guard();
                    self.failures = 0;
                    self.guard = None;
                    return Ok(());
                }
                Child::Runs => return Ok(()),
                Child::Ended(true) if self.command == Command::NotStarted => return Ok(()),
                Child::Ended(_) => {
                    let was_at_once = now.saturating_sub(since) < AT_ONCE;
                    self.failures = if was_at_once { self.failures + 1 } else { 0 };
                }
            }
            self.guard = None;
        }
        if self.failures >= MOST_FAILURES {
            return Ok(());
        }
        // The number first, so that an older guard knows that it was replaced.
        self.file.guard += 1;
        self.file.guard_is = None;
        self.guard = Some(now);
        folder.save_job(&self.file)?;
        self.file.guard_is = Some(children.start_guard(&self.file)?);
        folder.save_job(&self.file)
    }

    fn start_the_command(
        &mut self,
        folder: &Folder,
        children: &mut impl Children,
        known: &[Member],
    ) -> io::Result<()> {
        match self.command {
            Command::NotStarted => {
                match children.start_command() {
                    Ok(main) => {
                        self.file.main = Some(main);
                        self.command = Command::IsHalted;
                    }
                    Err(NotStarted(code)) => {
                        self.file.main_has_ended = true;
                        self.command = Command::Failed(code);
                    }
                }
                folder.save_job(&self.file)
            }
            Command::IsHalted => {
                let main = self.file.main.as_ref().map(|main| main.id);
                if known.iter().any(|member| Some(member.id) == main) {
                    children.let_command_go();
                    self.has_run = true;
                    self.command = Command::Runs;
                }
                Ok(())
            }
            Command::Runs | Command::Ended | Command::Failed(_) => Ok(()),
        }
    }

    fn give_up(
        &mut self,
        folder: &Folder,
        system: &mut impl System,
        children: &mut impl Children,
        job: Job,
    ) -> io::Result<Step> {
        if self.command == Command::NotStarted {
            folder.remove(self.file.id)?;
            return Ok(Step::Leave(Told::CannotGuard, Some(Box::new(job))));
        }
        children.end_guard();
        let keeper = Keeper::new(&job, self.file.front);
        self.last = Some(job);
        self.alone = Some(keeper);
        self.act_alone(folder, system)
    }

    /// Stops the job without a guard. Only a look that works and finds nothing ends the reservation. Otherwise the files stay,
    /// and another program that can look ends it.
    fn act_alone(&mut self, folder: &Folder, system: &mut impl System) -> io::Result<Step> {
        let Some(keeper) = &mut self.alone else {
            return Ok(Step::GoOn);
        };
        let reason = self.last.as_ref().and_then(Job::reason);
        if reason.is_none() && self.command != Command::Ended {
            self.file.reason = Some(Reason::NoGuardLives);
        }
        let found = keeper.look(system);
        // Shows the others that somebody does the work. The reason is written before anything is stopped.
        self.file.count += 1;
        self.file.known = keeper.members();
        self.save_again(folder);
        let has_ended = !self.command_is_there();
        let Some(keeper) = &mut self.alone else {
            return Ok(Step::GoOn);
        };
        match found.and_then(|live| keeper.stop_at_once(live, system)) {
            Ok(stopped) => {
                for one in stopped {
                    let id = self.file.id;
                    let one = journal::stopped(&one);
                    journal::note(folder, &format!("job {id}: {one}: it had no guard"));
                }
                if !has_ended || !keeper.has_nothing_left() {
                    return Ok(Step::GoOn);
                }
                folder.remove(self.file.id)?;
            }
            Err(error) => {
                if keeper.stop_the_known(system) || !has_ended {
                    return Ok(Step::GoOn);
                }
                let id = self.file.id;
                if self.has_run {
                    let text = format!("job {id}: left for another program to end: {error}");
                    journal::note(folder, &text);
                } else {
                    folder.remove(id)?;
                }
            }
        }
        let last = self.last.take();
        Ok(self.leave(last))
    }

    /// The guard stops a job whose files are gone, and then ends. The front looks again, because that guard may have been killed.
    fn without_files(
        &mut self,
        folder: &Folder,
        system: &mut impl System,
        children: &mut impl Children,
    ) -> io::Result<Step> {
        self.is_lost = true;
        if self.guard.is_some() && children.guard() == Child::Runs {
            return Ok(Step::GoOn);
        }
        let Some(job) = &self.last else {
            return Ok(Step::Leave(Told::Lost, None));
        };
        let mut keeper = Keeper::new(job, self.file.front);
        if let Some(main) = &self.file.main {
            keeper.learn(main, system);
        }
        self.alone = Some(keeper);
        self.act_alone(folder, system)
    }

    fn leave(&self, job: Option<Job>) -> Step {
        let reason = job.as_ref().and_then(Job::reason).or(self.file.reason);
        let told = match (reason, &self.command) {
            (_, Command::Failed(code)) => Told::NotStarted(*code),
            _ if self.is_lost => Told::Lost,
            (Some(reason), _) => Told::Stopped(reason),
            (None, _) => Told::ItsOwnEnd,
        };
        Step::Leave(told, job.map(Box::new))
    }
}
