//! A job that waits for its turn.

use crate::files::{Folder, Job, JobFile, Stage};
use crate::journal;
use crate::queue::Need;
use crate::settings::{Settings, gb};
use crate::system::{Identity, System};
use crate::watch::Watch;
use processes::Pressure;
use std::io;
use std::time::Duration;

/// One that has not looked for so long is passed. It keeps its place.
const AWAY: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub struct Waiter {
    pub file: JobFile,
    watch: Watch<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Turn {
    /// The reservation is written down.
    Start,
    /// And why.
    Wait(String),
    /// It can never start. And why.
    Refused(String),
}

/// What the caller asks for.
#[derive(Clone, Debug)]
pub struct Asked {
    pub need: Need,
    pub command: Vec<String>,
    pub folder: std::path::PathBuf,
}

pub fn too_much(need: Need, settings: &Settings) -> Option<String> {
    let limits = settings.limits;
    (!limits.fits(need, [])).then(|| {
        format!(
            "{} and {} cores is more than all jobs may reserve together ({}, {} cores)",
            gb(need.memory),
            need.cores,
            gb(limits.memory),
            limits.cores
        )
    })
}

impl Waiter {
    /// Takes its place in the line. For whoever holds the lock of the queue.
    pub fn ask(folder: &Folder, front: Identity, asked: Asked) -> io::Result<Waiter> {
        folder.tidy()?;
        let file = JobFile {
            id: folder.next_id()?,
            boot: folder.boot().to_owned(),
            mark: crate::system::Mark {
                word: crate::files::random_word()?,
                file: None,
            },
            need: asked.need,
            command: asked.command,
            folder: asked.folder,
            asked_at: journal::wall_clock(),
            started_at: None,
            count: 0,
            stage: Stage::Waiting,
            front,
            guard: 0,
            guard_is: None,
            main: None,
            main_has_ended: false,
            known: Vec::new(),
            reason: None,
        };
        folder.save_job(&file)?;
        Ok(Waiter {
            file,
            watch: Watch::default(),
        })
    }

    /// Shows the others that it still waits, and sees which of them do.
    pub fn see(&mut self, folder: &Folder, now: Duration) -> io::Result<Vec<Job>> {
        self.file.count += 1;
        folder.save_job(&self.file)?;
        let jobs = folder.jobs()?;
        let waiting = jobs
            .iter()
            .filter(|job| job.file.stage == Stage::Waiting)
            .map(|job| (job.file.id, job.file.count));
        self.watch.look(now, waiting);
        Ok(jobs)
    }

    /// Looks, and starts in the same step if it may. For whoever holds the lock of the queue.
    pub fn look(
        &mut self,
        folder: &Folder,
        system: &mut impl System,
        settings: &Settings,
        now: Duration,
    ) -> io::Result<Turn> {
        let jobs = self.see(folder, now)?;
        if let Some(why) = too_much(self.file.need, settings) {
            folder.remove(self.file.id)?;
            return Ok(Turn::Refused(why));
        }
        let mut line = Vec::new();
        for job in jobs.iter().filter(|job| job.file.stage == Stage::Waiting) {
            let id = job.file.id;
            if id != self.file.id {
                if !system.is_there(job.file.front) {
                    folder.remove(id)?;
                    continue;
                }
                if self.watch.is_late(&id, AWAY) {
                    continue;
                }
            }
            line.push(job);
        }
        // The front deletes its files, unless it was killed.
        for job in jobs.iter().filter(|job| job.is_released()) {
            if !system.is_there(job.file.front) {
                folder.remove(job.file.id)?;
            }
        }
        let running: Vec<&Job> = jobs.iter().filter(|job| job.is_running()).collect();
        let ahead = line.iter().filter(|job| job.file.id < self.file.id).count();
        let needs = |jobs: &[&Job]| jobs.iter().map(|job| job.file.need).collect::<Vec<Need>>();
        match settings.pressure(system.memory())? {
            Pressure::Normal => {}
            Pressure::Warning | Pressure::Critical => {
                return Ok(Turn::Wait("the machine is short of memory".to_owned()));
            }
        }
        let next = settings.limits.next(&needs(&line), &needs(&running));
        let is_own = next
            .and_then(|at| line.get(at))
            .is_some_and(|job| job.file.id == self.file.id);
        if !is_own {
            return Ok(Turn::Wait(waits_for(ahead, &running)));
        }
        let mut file = self.file.clone();
        file.stage = Stage::Running;
        file.started_at = Some(journal::wall_clock());
        folder.save_job(&file)?;
        self.file = file;
        Ok(Turn::Start)
    }
}

fn waits_for(ahead: usize, running: &[&Job]) -> String {
    let running: Vec<String> = running
        .iter()
        .map(|job| {
            let need = job.file.need;
            let title = journal::title(job);
            format!("{title} {} {} cores", gb(need.memory), need.cores)
        })
        .collect();
    let running = if running.is_empty() {
        "nothing".to_owned()
    } else {
        running.join("; ")
    };
    format!("{ahead} ahead of it, and there run: {running}")
}
