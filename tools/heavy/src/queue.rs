//! Who may start. A job is let in by what it reserves, in the order in which the jobs asked, and a later one passes only if
//! it cannot delay the first. specs/heavy-queue.spock is the model of this.

use serde::{Deserialize, Serialize};

/// Above this many running jobs, nobody passes: all their subsets are tried.
const MOST_TO_TRY: usize = 12;

/// What a job reserves.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Need {
    /// In bytes.
    pub memory: u64,
    pub cores: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub memory: u64,
    pub cores: u32,
    pub jobs: usize,
}

impl Limits {
    pub fn fits<'a>(&self, job: Need, others: impl IntoIterator<Item = &'a Need>) -> bool {
        let (mut memory, mut cores, mut jobs) = (job.memory, u64::from(job.cores), 1);
        for other in others {
            memory = memory.saturating_add(other.memory);
            cores += u64::from(other.cores);
            jobs += 1;
        }
        memory <= self.memory && cores <= u64::from(self.cores) && jobs <= self.jobs
    }

    /// Whichever of the running jobs end first, does the first fit without this one and not beside it?
    fn could_delay(&self, job: Need, first: Need, running: &[Need]) -> bool {
        if running.len() > MOST_TO_TRY {
            return true;
        }
        (0..1_u32 << running.len()).any(|subset| {
            let left = || {
                running
                    .iter()
                    .enumerate()
                    .filter(move |(at, _)| subset >> at & 1 == 1)
                    .map(|(_, need)| need)
            };
            self.fits(first, left()) && !self.fits(first, left().chain([&job]))
        })
    }

    /// Whose turn it is of those that wait, in the order in which they asked.
    pub fn next(&self, line: &[Need], running: &[Need]) -> Option<usize> {
        let first = *line.first()?;
        line.iter().enumerate().position(|(at, job)| {
            self.fits(*job, running) && (at == 0 || !self.could_delay(*job, first, running))
        })
    }
}
