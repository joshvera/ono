//! Which job is stopped when the memory of the machine is critically low. Each guard decides this for its own job, under a lock
//! that only guards take.

use crate::files::{Job, Reason};
use crate::watch::{Awake, Watch};
use std::cmp::Reverse;
use std::time::Duration;

/// A guard that has not looked for so long is not asked: its number is old, and its front replaces it.
const LATE: Duration = Duration::from_secs(2);
/// So long after a job is gone, the next one is stopped.
const PAUSE: Duration = Duration::from_secs(2);
/// One that does not die holds the next one up for so long.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct Low {
    guards: Watch<(u64, u32)>,
    awake: Awake,
    /// Of the last look, as are all times here.
    now: Duration,
    running: Vec<u64>,
    /// Who is being stopped, and since when.
    victims: Vec<(u64, Duration)>,
    /// When a job was last missed. It may have been stopped for its memory and gone between two looks, so any job counts.
    /// Nothing starts while memory is short, so this cannot go on for long. One that has just begun to look may have missed one.
    gone_at: Duration,
}

impl Low {
    /// For one that could not write into the folder. Then the others cannot either, and that they say nothing new means nothing.
    pub fn start_over(&mut self) {
        self.guards.start_over();
    }

    /// Keeps up with the others. Has to be called steadily, also while there is enough memory.
    pub fn look(&mut self, jobs: &[Job], now: Duration) {
        // One that has not looked yet has not looked since its front started it.
        let count = |job: &Job| job.guard().map_or(0, |guard| guard.count);
        let guards = jobs.iter().map(|job| (key(job), count(job)));
        self.guards.look(now, guards);
        self.now = self.awake.at(now);
        let is_victim =
            |job: &&Job| job.is_running() && matches!(job.reason(), Some(Reason::MemoryIsLow));
        let victims: Vec<u64> = jobs
            .iter()
            .filter(is_victim)
            .map(|job| job.file.id)
            .collect();
        let running = jobs.iter().filter(|job| job.is_running());
        let running: Vec<u64> = running.map(|job| job.file.id).collect();
        if self.running.iter().any(|id| !running.contains(id)) {
            self.gone_at = self.now;
        }
        self.running = running;
        self.victims.retain(|(id, _)| victims.contains(id));
        for id in victims {
            if !self.victims.iter().any(|(known, _)| *known == id) {
                self.victims.push((id, self.now));
            }
        }
    }

    /// Whether this job is the one to go now, as of the last look. It uses so many bytes.
    pub fn is_next(&self, id: u64, used: u64, jobs: &[Job], spare_below: u64) -> bool {
        let has_passed = |since: Duration, time: Duration| self.now.saturating_sub(since) >= time;
        let is_dying = |(_, since): &(u64, Duration)| !has_passed(*since, PATIENCE);
        let has_to_wait = self.victims.iter().any(is_dying) || !has_passed(self.gone_at, PAUSE);
        if has_to_wait || used < spare_below {
            return false;
        }
        // The one that uses most, then the one that uses the larger part of what it reserved, then the younger one.
        let rank = |used: u64, reserved: u64, id: u64| (used, Reverse(reserved), id);
        let own = jobs.iter().find(|job| job.file.id == id);
        let Some(own) = own.map(|job| rank(used, job.file.need.memory, id)) else {
            return false;
        };
        jobs.iter()
            .filter(|job| job.file.id != id && job.is_running() && job.reason().is_none())
            .filter(|job| !self.guards.is_late(&key(job), LATE))
            .all(|job| rank(job.used(), job.file.need.memory, job.file.id) < own)
    }
}

/// Its present guard.
fn key(job: &Job) -> (u64, u32) {
    (job.file.id, job.file.guard)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::made_up::job;
    use crate::settings::GIB;

    /// Who decides to go, if each guard has looked for so many seconds.
    fn next(seconds: u64, jobs: impl Fn(u64) -> Vec<Job>) -> Vec<u64> {
        let mut low = Low::default();
        for half in 0..=seconds * 2 {
            low.look(&jobs(half), Duration::from_millis(half * 500));
        }
        let jobs = jobs(seconds * 2);
        let is_next = |job: &&Job| {
            job.reason().is_none() && low.is_next(job.file.id, job.guards[0].used, &jobs, GIB)
        };
        jobs.iter().filter(is_next).map(|job| job.file.id).collect()
    }

    #[test]
    fn the_one_that_uses_most_goes_then_the_fuller_one_then_the_younger_one() {
        assert_eq!(
            next(3, |n| vec![
                job(1, 9, 10, n),
                job(2, 10, 60, n),
                job(3, 1, 1, n)
            ]),
            [2]
        );
        assert_eq!(next(3, |n| vec![job(1, 5, 10, n), job(2, 5, 20, n)]), [1]);
        assert_eq!(next(3, |n| vec![job(1, 5, 10, n), job(2, 5, 10, n)]), [2]);
        // Both use next to nothing of it, but not the same.
        assert_eq!(
            next(3, |n| vec![job(1, 5, 6_000, n), job(2, 5, 6_001, n)]),
            [1]
        );
    }

    #[test]
    fn one_that_uses_little_stays() {
        assert_eq!(
            next(3, |n| vec![job(1, 0, 10, n), job(2, 0, 10, n)]),
            [0_u64; 0]
        );
    }

    #[test]
    fn a_late_guard_does_not_hold_the_others_up() {
        // The second one is halted after two seconds.
        let jobs = |n: u64| vec![job(1, 5, 10, n), job(2, 9, 10, n.min(4))];
        assert_eq!(next(3, jobs), [2]);
        assert_eq!(next(4, jobs), [1, 2]);
    }

    #[test]
    fn a_job_between_two_guards_counts_with_what_it_used() {
        // After two seconds, its front has started another guard, which has not looked yet.
        let jobs = |n: u64| {
            let mut replaced = job(2, 9, 10, n);
            replaced.file.guard = if n < 4 { 1 } else { 2 };
            vec![job(1, 5, 10, n), replaced]
        };
        assert_eq!(next(3, jobs), [2]);
        assert_eq!(next(4, jobs), [1, 2], "that one is late too");
    }

    #[test]
    fn one_that_has_just_begun_to_look_waits_too() {
        let jobs = |n| vec![job(1, 5, 10, n)];
        assert_eq!(next(1, jobs), [0_u64; 0]);
        assert_eq!(next(2, jobs), [1]);
    }

    #[test]
    fn the_time_that_the_machine_sleeps_does_not_count() {
        const HOUR: Duration = Duration::from_secs(3_600);
        let stopped = |n| {
            let mut stopped = job(2, 9, 10, n);
            stopped.guards[0].reason = Some(Reason::MemoryIsLow);
            vec![job(1, 5, 10, n), stopped]
        };
        let alone = |n| vec![job(1, 5, 10, n)];
        for jobs in [stopped, alone] {
            let mut low = Low::default();
            for half in 0..8 {
                let now = Duration::from_millis(half * 500);
                low.look(&[job(1, 5, 10, half), job(2, 9, 10, half)], now);
            }
            // The second one is stopped or gone, and the lid is closed.
            low.look(&jobs(8), Duration::from_secs(4));
            low.look(&jobs(9), HOUR);
            assert!(!low.is_next(1, 5 * GIB, &jobs(9), GIB));
        }
    }

    #[test]
    fn the_next_one_waits_until_the_first_is_gone_or_overdue() {
        let stopped = |n| {
            let mut stopped = job(2, 9, 10, n);
            stopped.guards[0].reason = Some(Reason::MemoryIsLow);
            stopped
        };
        assert_eq!(next(4, |n| vec![job(1, 5, 10, n), stopped(n)]), [0_u64; 0]);
        assert_eq!(next(5, |n| vec![job(1, 5, 10, n), stopped(n)]), [1]);
        // Gone after one second, and then a pause of two.
        let one_second = |n| {
            let gone = (n < 2).then(|| stopped(n));
            [job(1, 5, 10, n)].into_iter().chain(gone).collect()
        };
        assert_eq!(next(2, one_second), [0_u64; 0]);
        assert_eq!(next(3, one_second), [1]);
        // Stopped and gone between two looks, so nobody has read why.
        let unseen = |n| {
            let gone = (n < 2).then(|| job(2, 9, 10, n));
            [job(1, 5, 10, n)].into_iter().chain(gone).collect()
        };
        assert_eq!(next(2, unseen), [0_u64; 0]);
        assert_eq!(next(3, unseen), [1]);
    }
}
