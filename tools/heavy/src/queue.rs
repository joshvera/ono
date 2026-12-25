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

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        memory: 64,
        cores: 12,
        jobs: 6,
    };

    fn need(memory: u64) -> Need {
        Need { memory, cores: 1 }
    }

    #[test]
    fn a_small_job_passes_only_where_it_cannot_delay_the_first() {
        let line = [need(10), need(8)];
        let three = [need(20), need(20), need(16)];
        assert_eq!(
            LIMITS.next(&line, &three),
            Some(1),
            "whichever ends, both fit"
        );
        let four = [need(20), need(20), need(8), need(8)];
        assert_eq!(
            LIMITS.next(&line, &four),
            None,
            "the first could start after one of 8"
        );
    }

    #[test]
    fn every_limit_counts_and_none_overflows() {
        let cores = Need {
            memory: 1,
            cores: 7,
        };
        assert_eq!(LIMITS.next(&[cores], &[cores]), None);
        assert_eq!(LIMITS.next(&[need(1)], &[need(1); 6]), None);
        assert_eq!(LIMITS.next(&[need(1)], &[need(1); 5]), Some(0));
        assert_eq!(LIMITS.next(&[need(u64::MAX)], &[need(1)]), None);
        assert_eq!(LIMITS.next(&[], &[]), None);
    }

    #[test]
    fn nobody_passes_beside_more_jobs_than_can_be_tried() {
        let limits = Limits {
            memory: 100,
            cores: 100,
            jobs: 100,
        };
        let line = [need(90), need(1)];
        assert_eq!(
            limits.next(&line, &[need(1); 12]),
            None,
            "the first fits once two have ended"
        );
        let first = Need {
            memory: 1,
            cores: 90,
        };
        let small = Need {
            memory: 1,
            cores: 0,
        };
        let of_cores = |count| {
            vec![
                Need {
                    memory: 1,
                    cores: 1
                };
                count
            ]
        };
        assert_eq!(limits.next(&[first, small], &of_cores(12)), Some(1));
        assert_eq!(limits.next(&[first, small], &of_cores(13)), None);
    }
}
