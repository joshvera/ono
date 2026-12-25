//! Which job is stopped when the memory of the machine is critically low. Each guard decides this for its own job, under a lock
//! that only guards take.

use crate::files::{Job, Reason};
use crate::watch::Watch;
use std::time::Duration;

/// A guard that has not looked for so long is not asked: its number is old, and its front replaces it.
const LATE: Duration = Duration::from_secs(2);
/// So long after one job is gone, the next one follows.
const PAUSE: Duration = Duration::from_secs(2);
/// One that does not die holds the next one up for so long.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct Low {
    guards: Watch<(u64, u32)>,
    /// Who is being stopped, and since when.
    victims: Vec<(u64, Duration)>,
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
        let before = self.victims.len();
        self.victims.retain(|(id, _)| victims.contains(id));
        if self.victims.len() != before {
            self.gone_at = Some(now);
        }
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
