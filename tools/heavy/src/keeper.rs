//! Finds what runs of one job, and stops it. A guard does this, or whoever does its work when there is none.

use crate::family::{Family, Member};
use crate::files::{Job, Stopped};
use crate::system::{Identity, Mark, Process, System};
use crate::watch::Awake;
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
    /// The kernel tells of its processes. Each piece of news is told once, so only the guard of a job may ask for it.
    hears: bool,
    empty: u32,
    noted: HashSet<u64>,
    awake: Awake,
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
            hears: false,
            empty: 0,
            noted: HashSet::new(),
            awake: Awake::default(),
            left: None,
        }
    }

    /// For the guard of the job.
    pub fn that_hears(job: &Job, own: Identity, system: &mut impl System) -> Keeper {
        let mut keeper = Keeper::new(job, own);
        keeper.hears = true;
        for member in keeper.members() {
            system.follow(member.id);
        }
        keeper
    }

    pub fn learn(&mut self, member: &Member, system: &mut impl System) {
        if self.family.learn(member) && self.hears {
            system.follow(member.id);
        }
    }

    pub fn members(&self) -> Vec<Member> {
        self.family.members()
    }

    fn find(&mut self, system: &mut impl System) -> io::Result<Vec<Process>> {
        // What the kernel told of first, because the list can lack a parent that has ended.
        let news = if self.hears {
            system.news()
        } else {
            Vec::new()
        };
        let told = self.family.hear(&news);
        let list = system.processes()?;
        let mark = &self.mark;
        let (live, new) = self
            .family
            .look(&list, |process| system.shows(process, mark));
        if self.hears {
            for process in told.into_iter().chain(new) {
                system.follow(process);
            }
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
        let now = self.awake.at(now);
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

#[cfg(test)]
mod tests {
    use super::*;

    use crate::made_up::{MadeUp, job, process};

    #[test]
    fn what_is_left_behind_is_not_killed_sooner_because_the_machine_slept() {
        const HOUR: u64 = 3_600;
        let left = process(20, 200, 1);
        let mut job = job(1, 0, 1, 1);
        job.file.known = vec![Member::from(left)];
        let mut system = MadeUp {
            list: vec![left],
            ..MadeUp::default()
        };
        let own = process(10, 100, 1).id;
        let mut keeper = Keeper::new(&job, own);
        let mut signals_after = |seconds: u64| {
            let live = keeper.look(&mut system).unwrap();
            let now = Duration::from_secs(seconds);
            keeper.stop_gently(live, &mut system, now).unwrap();
            system.signals.clone()
        };
        assert_eq!(signals_after(HOUR), []);
        // It sleeps for an hour between these looks.
        assert_eq!(signals_after(2 * HOUR), []);
        assert_eq!(signals_after(3 * HOUR), [(20, libc::SIGTERM)]);
        assert_eq!(signals_after(4 * HOUR), [(20, libc::SIGTERM)]);
        signals_after(4 * HOUR + 1);
        let last = signals_after(4 * HOUR + 2);
        assert_eq!(last.last(), Some(&(20, libc::SIGKILL)));
    }
}
