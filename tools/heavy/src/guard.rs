//! Measures one job, stops it when it has to, and ends its reservation once nothing of it is left.
//! specs/heavy-guard.spock is the model of this, together with front.rs and others.rs.

use crate::files::{Folder, GuardFile, Job, JobFile, Reason, Stopped};
use crate::journal;
use crate::keeper::Keeper;
use crate::low::Low;
use crate::others::Others;
use crate::settings::Settings;
use crate::system::{Identity, Process, System};
use processes::Pressure;
use std::io;
use std::time::Duration;

/// How often it looks at the other jobs.
const OTHERS: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Next {
    /// After the usual pause.
    Look,
    /// Something is about to change.
    LookSoon,
    Done,
}

#[derive(Debug)]
pub struct Guard {
    own: Identity,
    job: Job,
    keeper: Keeper,
    file: GuardFile,
    /// Somebody deleted the file of the front. No job runs without a reservation.
    has_no_job: bool,
    low: Low,
    others: Others,
    looked_at_others: Option<Duration>,
}

impl Guard {
    /// Nothing if the job is gone.
    pub fn new(
        folder: &Folder,
        id: u64,
        number: u32,
        own: Identity,
        system: &mut impl System,
    ) -> io::Result<Option<Guard>> {
        let Some(job) = folder.job(id)? else {
            return Ok(None);
        };
        let keeper = Keeper::new(&job, own);
        for member in keeper.members() {
            system.follow(member.id);
        }
        Ok(Some(Guard {
            own,
            job,
            keeper,
            file: GuardFile {
                number,
                ..GuardFile::default()
            },
            has_no_job: false,
            low: Low::default(),
            others: Others::new(own),
            looked_at_others: None,
        }))
    }

    /// Writes down what it knows. A full disk does not keep it from stopping its job.
    pub fn save(&mut self, folder: &Folder) {
        if !self.has_no_job {
            self.file.known = self.keeper.members();
            let _ = folder.save_guard(self.job.file.id, &self.file);
        }
    }

    /// An error means that it cannot do its work, and has to be replaced.
    pub fn look(
        &mut self,
        folder: &Folder,
        system: &mut impl System,
        settings: &Settings,
        now: Duration,
    ) -> io::Result<Next> {
        self.file.count += 1;
        match folder.job_file(self.job.file.id) {
            Ok(Some(job)) if job.guard > self.file.number => return Ok(Next::Done),
            Ok(Some(job)) => self.hear(job, system),
            Ok(None) => self.has_no_job = true,
            // What it knew still holds.
            Err(_) => {}
        }
        let live = self.keeper.look(system)?;
        self.file.used = live
            .iter()
            .map(|process| system.footprint(process.id))
            .sum();
        self.file.peak = self.file.peak.max(self.file.used);
        let others = self.look_at_others(folder, system, now);
        if !live.is_empty() && self.reason().is_none() {
            self.decide(folder, system, settings, others, now);
        }
        let has_front = system.is_there(self.job.file.front);
        let has_ended = self.job.file.main_has_ended || !has_front || self.has_no_job;
        self.stop(live, has_front, folder, system, now)?;
        if has_ended && self.keeper.has_nothing_left() {
            self.file.released = true;
            self.save(folder);
            return Ok(Next::Done);
        }
        self.save(folder);
        let waits = self.job.file.main.is_none();
        Ok(if has_ended || waits || self.reason().is_some() {
            Next::LookSoon
        } else {
            Next::Look
        })
    }

    fn hear(&mut self, job: JobFile, system: &mut impl System) {
        if let Some(main) = job.main.as_ref().filter(|_| !job.main_has_ended) {
            self.keeper.learn(main, system);
        }
        self.job.file = job;
    }

    /// Its own, or that of the front or of a guard before it.
    fn reason(&self) -> Option<Reason> {
        self.file.reason.or_else(|| self.job.reason())
    }

    /// Returns all jobs if they were read. What goes wrong there does not keep it from its own job.
    fn look_at_others(
        &mut self,
        folder: &Folder,
        system: &mut impl System,
        now: Duration,
    ) -> Option<Vec<Job>> {
        let is_due = self
            .looked_at_others
            .is_none_or(|last| now.saturating_sub(last) >= OTHERS);
        if !is_due {
            return None;
        }
        self.looked_at_others = Some(now);
        let jobs = folder.jobs().ok()?;
        self.low.look(&jobs, now);
        let others: Vec<Job> = jobs
            .iter()
            .filter(|job| job.file.id != self.job.file.id)
            .cloned()
            .collect();
        let _ = self.others.look(&others, folder, system, now);
        Some(jobs)
    }

    /// Writes the reason down before anything is stopped for it.
    fn decide(
        &mut self,
        folder: &Folder,
        system: &mut impl System,
        settings: &Settings,
        others: Option<Vec<Job>>,
        now: Duration,
    ) {
        let used = self.file.used;
        if used > self.job.file.need.memory {
            self.file.reason = Some(Reason::OverBudget(used));
            self.save(folder);
            return;
        }
        // The others have to be read again under the lock, but only if it matters.
        let is_critical = settings
            .pressure(system.memory())
            .is_ok_and(|pressure| pressure == Pressure::Critical);
        if !is_critical || others.is_none() {
            return;
        }
        let Ok(Some(_held)) = folder.low.take_soon() else {
            return;
        };
        let Ok(jobs) = folder.jobs() else { return };
        self.low.look(&jobs, now);
        let id = self.job.file.id;
        if self.low.is_next(id, used, &jobs, settings.spare_below, now) {
            self.file.reason = Some(Reason::MemoryIsLow);
            self.save(folder);
        }
    }

    fn stop(
        &mut self,
        live: Vec<Process>,
        has_front: bool,
        folder: &Folder,
        system: &mut impl System,
        now: Duration,
    ) -> io::Result<()> {
        let (stopped, why) = if let Some(reason) = self.reason() {
            let why = journal::reason(&self.job, reason);
            (self.keeper.stop_at_once(live, system)?, why)
        } else if self.has_no_job {
            let why = "its file was deleted".to_owned();
            (self.keeper.stop_at_once(live, system)?, why)
        } else if !has_front {
            let why = "its front was killed".to_owned();
            (self.keeper.stop_at_once(live, system)?, why)
        } else if self.job.file.main_has_ended {
            let why = "its command had ended and left it behind".to_owned();
            (self.keeper.stop_gently(live, system, now)?, why)
        } else {
            return Ok(());
        };
        self.tell(stopped, &why, folder);
        Ok(())
    }

    fn tell(&mut self, stopped: Vec<Stopped>, why: &str, folder: &Folder) {
        let title = journal::title(&self.job);
        for one in &stopped {
            let one = journal::stopped(one);
            journal::note(folder, &format!("{title}: {one}: {why}"));
        }
        self.file.stopped.extend(stopped);
    }

    pub fn identity(&self) -> Identity {
        self.own
    }
}
