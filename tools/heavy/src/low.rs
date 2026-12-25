//! Which job is stopped when the memory of the machine is critically low. Each guard decides this for its own job, under a lock
//! that only guards take.

use crate::files::{Job, Reason};
use crate::watch::Watch;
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
    running: Vec<u64>,
    /// Who is being stopped, and since when.
    victims: Vec<(u64, Duration)>,
    /// When a job was last missed. It may have been stopped for its memory and gone between two looks, so any job counts.
    /// Nothing starts while memory is short, so this cannot go on for long.
    gone_at: Option<Duration>,
}

impl Low {
    /// Keeps up with the others. Has to be called steadily, also while there is enough memory.
    pub fn look(&mut self, jobs: &[Job], now: Duration) {
        let guards = jobs.iter().filter_map(|job| {
            let guard = job.guard()?;
            Some(((job.file.id, guard.number), guard.count))
        });
        self.guards.look(now, guards);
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
            self.gone_at = Some(now);
        }
        self.running = running;
        self.victims.retain(|(id, _)| victims.contains(id));
        for id in victims {
            if !self.victims.iter().any(|(known, _)| *known == id) {
                self.victims.push((id, now));
            }
        }
    }

    /// Whether this job is the one to go now, as of the last look. It uses so many bytes.
    pub fn is_next(
        &self,
        id: u64,
        used: u64,
        jobs: &[Job],
        spare_below: u64,
        now: Duration,
    ) -> bool {
        let has_to_wait = self
            .victims
            .iter()
            .any(|(_, since)| now.saturating_sub(*since) < PATIENCE)
            || self
                .gone_at
                .is_some_and(|gone| now.saturating_sub(gone) < PAUSE);
        if has_to_wait || used < spare_below {
            return false;
        }
        // The one that uses most, then the one that uses the larger part of what it reserved, then the younger one.
        let rank = |used: u64, reserved: u64, id: u64| {
            (
                used,
                u128::from(used) * 1_000 / u128::from(reserved.max(1)),
                id,
            )
        };
        let own = jobs.iter().find(|job| job.file.id == id);
        let Some(own) = own.map(|job| rank(used, job.file.need.memory, id)) else {
            return false;
        };
        jobs.iter()
            .filter(|job| job.file.id != id && job.is_running() && job.reason().is_none())
            .filter_map(|job| Some((job, job.guard()?)))
            .filter(|(job, guard)| !self.guards.is_late(&(job.file.id, guard.number), LATE))
            .all(|(job, guard)| rank(guard.used, job.file.need.memory, job.file.id) < own)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::files::{GuardFile, JobFile, Stage};
    use crate::queue::Need;
    use crate::settings::GIB;
    use crate::system::{Identity, Mark};

    fn job(id: u64, used: u64, reserved: u64, count: u64) -> Job {
        let front = Identity { pid: 1, unique: 1 };
        Job {
            file: JobFile {
                id,
                boot: String::new(),
                mark: Mark {
                    word: String::new(),
                    file: None,
                },
                need: Need {
                    memory: reserved * GIB,
                    cores: 1,
                },
                command: Vec::new(),
                folder: std::path::PathBuf::new(),
                asked_at: 0,
                started_at: None,
                count: 0,
                stage: Stage::Running,
                front,
                guard: 1,
                guard_is: Some(front),
                main: None,
                main_has_ended: false,
                known: Vec::new(),
                reason: None,
            },
            guards: vec![GuardFile {
                number: 1,
                count,
                used: used * GIB,
                ..GuardFile::default()
            }],
        }
    }

    /// Who decides to go, if each guard has looked for so many seconds.
    fn next(seconds: u64, jobs: impl Fn(u64) -> Vec<Job>) -> Vec<u64> {
        let mut low = Low::default();
        for half in 0..=seconds * 2 {
            low.look(&jobs(half), Duration::from_millis(half * 500));
        }
        let (jobs, now) = (jobs(seconds * 2), Duration::from_secs(seconds));
        let is_next = |job: &&Job| {
            job.reason().is_none() && low.is_next(job.file.id, job.guards[0].used, &jobs, GIB, now)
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
        assert_eq!(next(1, |n| vec![job(1, 5, 10, n), job(2, 9, 10, 7)]), [2]);
        assert_eq!(
            next(3, |n| vec![job(1, 5, 10, n), job(2, 9, 10, 7)]),
            [1, 2]
        );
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
