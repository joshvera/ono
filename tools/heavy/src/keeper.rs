//! Finds what runs of one job, and stops it. A guard does this, or whoever does its work when there is none.

use crate::family::{Family, Member};
use crate::files::{Job, Stopped};
use crate::system::{Identity, Mark, Process, System};
use std::collections::HashSet;
use std::io;
use std::time::Duration;

/// One look that finds nothing proves nothing, because a process can start while the list is read.
const EMPTY_LOOKS: u32 = 4;
/// What the command leaves behind may end by itself, then it is asked to, and then it is killed.
const ASK_AFTER: Duration = Duration::from_secs(2);
const KILL_AFTER: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct Keeper {
    family: Family,
    mark: Mark,
    empty: u32,
    noted: HashSet<u64>,
    /// Since when only what the command left behind runs, and whether that was asked to end.
    left: Option<(Duration, bool)>,
}

impl Keeper {
    pub fn new(job: &Job, own: Identity) -> Keeper {
        let mut family = Family::new(job.file.front, own);
        for member in job.known() {
            family.learn(member);
        }
        Keeper {
            family,
            mark: job.file.mark.clone(),
            empty: 0,
            noted: HashSet::new(),
            left: None,
        }
    }

    pub fn learn(&mut self, member: &Member, system: &mut impl System) {
        if self.family.learn(member) {
            system.follow(member.id);
        }
    }

    pub fn members(&self) -> Vec<Member> {
        self.family.members()
    }

    fn find(&mut self, system: &mut impl System) -> io::Result<Vec<Process>> {
        // What the kernel told of first, because the list can lack a parent that has ended.
        let news = system.news();
        let told = self.family.hear(&news);
        let list = system.processes()?;
        let mark = &self.mark;
        let (live, new) = self
            .family
            .look(&list, |process| system.shows(process, mark));
        for process in told.into_iter().chain(new) {
            system.follow(process);
        }
        Ok(live)
    }

    /// All that runs of the job now.
    pub fn look(&mut self, system: &mut impl System) -> io::Result<Vec<Process>> {
        let live = self.find(system)?;
        self.empty = if live.is_empty() { self.empty + 1 } else { 0 };
        Ok(live)
    }

    pub fn has_nothing_left(&self) -> bool {
        self.empty >= EMPTY_LOOKS
    }

    fn note(&mut self, processes: &[Process], system: &mut impl System) -> Vec<Stopped> {
        let is_new = |process: &&Process| self.noted.insert(process.id.unique);
        let new: Vec<Process> = processes.iter().filter(is_new).copied().collect();
        let about = |process: Process| Stopped {
            name: system.name(process.id),
            process: process.id,
            memory: system.footprint(process.id),
        };
        new.into_iter().map(about).collect()
    }

    /// Halts all of them first, so that none starts another between the look and the kill. Returns those not named before.
    pub fn stop_at_once(
        &mut self,
        live: Vec<Process>,
        system: &mut impl System,
    ) -> io::Result<Vec<Stopped>> {
        const ROUNDS: usize = 20;
        let mut stopped = Vec::new();
        let mut halted = HashSet::new();
        let mut live = live;
        for _ in 0..ROUNDS {
            let is_new = |process: &Process| !halted.contains(&process.id.unique);
            let new: Vec<Process> = live.iter().copied().filter(is_new).collect();
            if new.is_empty() {
                break;
            }
            stopped.extend(self.note(&new, system));
            for process in new {
                halted.insert(process.id.unique);
                // One that may not be signalled does not save the others.
                let _ = system.signal(process.id, libc::SIGSTOP);
            }
            live = self.find(system)?;
        }
        for process in &live {
            let _ = system.signal(process.id, libc::SIGKILL);
        }
        Ok(stopped)
    }

    /// For what the command has left behind. Returns those not named before.
    pub fn stop_gently(
        &mut self,
        live: Vec<Process>,
        system: &mut impl System,
        now: Duration,
    ) -> io::Result<Vec<Stopped>> {
        if live.is_empty() {
            return Ok(Vec::new());
        }
        let (since, was_asked) = *self.left.get_or_insert((now, false));
        let time = now.saturating_sub(since);
        if time >= KILL_AFTER {
            return self.stop_at_once(live, system);
        }
        if time < ASK_AFTER || was_asked {
            return Ok(Vec::new());
        }
        self.left = Some((since, true));
        let stopped = self.note(&live, system);
        for process in live {
            let _ = system.signal(process.id, libc::SIGTERM);
        }
        Ok(stopped)
    }

    /// Without a look, because that fails: whoever is known. True if one of them still ran.
    pub fn stop_the_known(&mut self, system: &mut impl System) -> bool {
        let known = self.members();
        let signal = |member: &Member| system.signal(member.id, libc::SIGKILL);
        known
            .iter()
            .map(signal)
            .filter(|found| !matches!(found, Ok(false)))
            .count()
            > 0
    }
}
