//! `heavy status`. It changes nothing.

use crate::files::{Folder, Job, Stage};
use crate::run::Places;
use crate::settings::{Settings, gb};
use crate::system::{Identity, Real, System};
use crate::{journal, project};
use processes::Pressure;
use serde::Serialize;
use std::io;

#[derive(Debug, Serialize)]
pub struct Status {
    pub limits: Amount,
    pub reserved: Amount,
    /// "normal", "warning" (no job starts) or "critical" (jobs are stopped).
    pub memory_of_machine: &'static str,
    /// The process ID of a halted program that holds up all that wait.
    pub held_up_by: Option<i32>,
    pub jobs: Vec<Line>,
}

#[derive(Debug, Serialize)]
pub struct Amount {
    pub memory: u64,
    pub cores: u32,
    pub jobs: usize,
}

/// Memory is in bytes, and time in seconds.
#[derive(Debug, Serialize)]
pub struct Line {
    pub id: u64,
    pub stage: Stage,
    /// Neither a guard nor a front that could start one looks after it.
    pub is_unguarded: bool,
    pub project: Option<String>,
    pub folder: String,
    pub command: String,
    pub memory: u64,
    pub cores: u32,
    pub used: u64,
    pub peak: u64,
    pub seconds: u64,
    pub pid: i32,
}

fn works(system: &mut Real, program: Identity) -> bool {
    system.is_there(program) && processes::about(program.pid).is_some_and(|about| !about.is_halted)
}

impl Line {
    fn new(job: &Job, system: &mut Real) -> Line {
        let file = &job.file;
        let since = file.started_at.unwrap_or(file.asked_at);
        let is_running = file.stage == Stage::Running;
        let has_guard = file.guard_is.is_some_and(|guard| works(system, guard));
        Line {
            id: file.id,
            stage: file.stage,
            is_unguarded: is_running && !has_guard && !works(system, file.front),
            project: project::name(&file.folder),
            folder: file.folder.to_string_lossy().into_owned(),
            command: file.command.join(" "),
            memory: file.need.memory,
            cores: file.need.cores,
            used: job.guard().map_or(0, |guard| guard.used),
            peak: job.peak(),
            seconds: journal::wall_clock().saturating_sub(since),
            pid: file
                .main
                .as_ref()
                .map_or(file.front.pid, |main| main.id.pid),
        }
    }
}

pub fn read(places: &Places) -> io::Result<Status> {
    let settings = Settings::read(&places.settings)?;
    let mut system = Real::new();
    let memory_of_machine = match settings.pressure(system.memory())? {
        Pressure::Normal => "normal",
        Pressure::Warning => "warning",
        Pressure::Critical => "critical",
    };
    let mut jobs = Vec::new();
    let mut held_up_by = None;
    if places.state.exists() {
        let folder = Folder::open(places.state.clone())?;
        jobs = folder.jobs()?;
        // A waiter that was killed no longer waits.
        jobs.retain(|job| job.is_running() || job.file.stage == Stage::Waiting);
        jobs.retain(|job| job.is_running() || system.is_there(job.file.front));
        let is_halted = |pid: &i32| processes::about(*pid).is_some_and(|about| about.is_halted);
        held_up_by = folder.queue.holder().filter(is_halted);
    }
    let running = || jobs.iter().filter(|job| job.is_running());
    Ok(Status {
        limits: Amount {
            memory: settings.limits.memory,
            cores: settings.limits.cores,
            jobs: settings.limits.jobs,
        },
        reserved: Amount {
            memory: running().map(|job| job.file.need.memory).sum(),
            cores: running().map(|job| job.file.need.cores).sum(),
            jobs: running().count(),
        },
        memory_of_machine,
        held_up_by,
        jobs: jobs.iter().map(|job| Line::new(job, &mut system)).collect(),
    })
}

fn age(seconds: u64) -> String {
    match seconds {
        0..100 => format!("{seconds} s"),
        100..6_000 => format!("{} min", seconds / 60),
        _ => format!("{} h", seconds / 3_600),
    }
}

impl Status {
    fn missing(&self, job: &Line) -> String {
        if self.memory_of_machine != "normal" {
            return "the machine is short of memory".to_owned();
        }
        let mut missing = Vec::new();
        if self.reserved.memory + job.memory > self.limits.memory {
            missing.push("memory");
        }
        if self.reserved.cores + job.cores > self.limits.cores {
            missing.push("cores");
        }
        if self.reserved.jobs >= self.limits.jobs {
            missing.push("a place");
        }
        if missing.is_empty() {
            "it starts now".to_owned()
        } else {
            format!("it waits for {}", missing.join(" and "))
        }
    }

    pub fn text(&self) -> String {
        let (reserved, limits) = (&self.reserved, &self.limits);
        let mut lines = vec![format!(
            "reserved: {} of {}, {} of {} cores, {} of {} jobs. Memory of the machine: {}",
            gb(reserved.memory),
            gb(limits.memory),
            reserved.cores,
            limits.cores,
            reserved.jobs,
            limits.jobs,
            self.memory_of_machine
        )];
        if let Some(holder) = self.held_up_by {
            lines.push(format!(
                "HELD UP by process {holder}, which is halted. Continue or end it"
            ));
        }
        let mut has_first = false;
        for job in &self.jobs {
            let place = job.project.as_deref().unwrap_or(&job.folder);
            let (id, memory, cores) = (job.id, gb(job.memory), job.cores);
            let command = journal::short(std::slice::from_ref(&job.command));
            let time = age(job.seconds);
            let how = match job.stage {
                Stage::Running => {
                    let mark = if job.is_unguarded { "UNGUARDED, " } else { "" };
                    let (used, peak) = (gb(job.used), gb(job.peak));
                    format!("{mark}runs for {time}, uses {used}, at most {peak}")
                }
                Stage::Waiting => {
                    let why = if has_first {
                        String::new()
                    } else {
                        format!(", {}", self.missing(job))
                    };
                    has_first = true;
                    format!("waits for {time}{why}")
                }
            };
            let pid = job.pid;
            lines.push(format!(
                "{id} {place}: {memory}, {cores} cores, {how}, process {pid}: {command}"
            ));
        }
        lines.join("\n")
    }
}
