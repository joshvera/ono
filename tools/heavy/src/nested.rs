//! `heavy` inside a job of `heavy`. It would wait for itself, so it runs its command within the outer reservation.

use crate::files::{Folder, Job};
use crate::system::{Identity, Process, Real, System};
use std::io;
use std::time::Duration;

/// All that this process descends from, and itself.
fn line(system: &Real, own: Process) -> Vec<Process> {
    const DEEPEST: usize = 256;
    let mut line = vec![own];
    let mut pid = own.id.pid;
    while line.len() < DEEPEST {
        let parent = processes::about(pid).map_or(0, |about| about.parent);
        let Some(process) = (parent > 1).then(|| system.process(parent)).flatten() else {
            break;
        };
        pid = parent;
        line.push(process);
    }
    line
}

/// The job that this process belongs to. Also without its mark, by who started it.
pub fn outer(folder: &Folder, system: &mut Real, own: Process) -> io::Result<Option<Job>> {
    let line = line(system, own);
    let is_ours = |job: &Job, system: &mut Real| {
        let is_known = |process: &Process| {
            job.known().any(|member| {
                member.id == process.id
                    || process
                        .started_by
                        .is_some_and(|version| member.versions.contains(&version))
            })
        };
        line.iter().any(is_known) || system.shows(&own, &job.file.mark)
    };
    let mut jobs = folder.jobs()?;
    jobs.retain(Job::is_running);
    Ok(jobs.into_iter().find(|job| is_ours(job, system)))
}

/// Waits until its guard has looked once more. An error says why nothing more may be started in it.
pub fn is_looked_after(folder: &Folder, outer: &Job) -> Result<(), String> {
    const PAUSE: Duration = Duration::from_millis(50);
    const ROUNDS: usize = 100;
    let looks = |job: &Job| job.guard().map(|guard| (guard.number, guard.count));
    let id = outer.file.id;
    for _ in 0..ROUNDS {
        let job = folder.job(id).map_err(|error| error.to_string())?;
        let Some(job) = job.filter(Job::is_running) else {
            return Err(format!("job {id}, in which this was called, has ended"));
        };
        if job.reason().is_some() {
            return Err(format!(
                "job {id}, in which this was called, is being stopped"
            ));
        }
        if job.file.main_has_ended {
            return Err(format!(
                "the command of job {id}, in which this was called, has ended"
            ));
        }
        if looks(&job).is_some() && looks(&job) != looks(outer) {
            return Ok(());
        }
        std::thread::sleep(PAUSE);
    }
    Err(format!("job {id}, in which this was called, has no guard"))
}

/// For tests of who belongs to whom.
pub fn ancestors(system: &Real) -> io::Result<Vec<Identity>> {
    let own = system.own()?;
    Ok(line(system, own).iter().map(|process| process.id).collect())
}
