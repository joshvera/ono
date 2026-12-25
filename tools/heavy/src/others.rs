//! Looks after jobs that have lost their front and their guard. Each waiter and each guard does this for all other jobs.

use crate::family::Member;
use crate::files::{Folder, Job};
use crate::journal;
use crate::keeper::Keeper;
use crate::system::{Identity, System};
use crate::watch::Watch;
use std::collections::HashMap;
use std::io;
use std::time::Duration;

/// A front that has not replaced its guard for so long is halted, or cannot do it.
const LATE: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct Others {
    own: Identity,
    watch: Watch<(u64, u32, u64)>,
    /// Jobs that this program is stopping.
    taken: HashMap<u64, Keeper>,
}

impl Others {
    pub fn new(own: Identity) -> Others {
        Others {
            own,
            watch: Watch::default(),
            taken: HashMap::new(),
        }
    }

    /// Whom it knows of a job that it is stopping.
    pub fn known(&self, id: u64) -> Vec<Member> {
        self.taken.get(&id).map(Keeper::members).unwrap_or_default()
    }

    /// For one that could not write into the folder. Then the others cannot either, and that they say nothing new means nothing.
    pub fn start_over(&mut self) {
        self.watch.start_over();
    }

    /// One look at these jobs, without the caller's own. True if it is not done with one, and should look again soon.
    pub fn look(
        &mut self,
        jobs: &[Job],
        folder: &Folder,
        system: &mut impl System,
        now: Duration,
    ) -> io::Result<bool> {
        let running: Vec<&Job> = jobs.iter().filter(|job| job.is_running()).collect();
        // Anything that the front or the present guard does changes one of these.
        let key = |job: &Job| (job.file.id, job.file.guard, job.file.count);
        let count = |job: &Job| job.guard().map_or(0, |guard| guard.count);
        self.watch
            .look(now, running.iter().map(|job| (key(job), count(job))));
        self.taken
            .retain(|id, _| running.iter().any(|job| job.file.id == *id));
        let mut is_busy = false;
        for job in running {
            let guard = job.file.guard_is;
            let has_front = system.is_there(job.file.front);
            let has_guard = guard.is_some_and(|guard| system.is_there(guard));
            if (has_front || has_guard) && !self.watch.is_late(&key(job), LATE) {
                continue;
            }
            is_busy = true;
            if has_front || has_guard {
                // Neither may do anything any more while this program does its work.
                for program in guard.into_iter().chain([job.file.front]) {
                    system.signal(program, libc::SIGKILL)?;
                }
                journal::note(
                    folder,
                    &format!(
                        "{}: ended a front or a guard that no longer looked",
                        journal::title(job)
                    ),
                );
                continue;
            }
            if self.stop(job, folder, system)? {
                self.taken.remove(&job.file.id);
            }
        }
        Ok(is_busy)
    }

    /// True once nothing of it is left, and its reservation has ended.
    fn stop(&mut self, job: &Job, folder: &Folder, system: &mut impl System) -> io::Result<bool> {
        let own = self.own;
        let keeper = self
            .taken
            .entry(job.file.id)
            .or_insert_with(|| Keeper::new(job, own));
        let live = keeper.look(system)?;
        for one in keeper.stop_at_once(live, system)? {
            let (title, one) = (journal::title(job), journal::stopped(&one));
            journal::note(folder, &format!("{title}: {one}: it had no guard"));
        }
        if !keeper.has_nothing_left() {
            return Ok(false);
        }
        folder.remove(job.file.id)?;
        journal::note(
            folder,
            &format!("{}: released, it had no guard", journal::title(job)),
        );
        Ok(true)
    }
}
