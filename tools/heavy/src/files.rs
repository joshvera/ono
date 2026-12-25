//! The state folder. Each file has one writer, which replaces it whole:
//!
//! - `7.job` is written by the front of job 7. The job counts for as long as this file is there and no guard has released it.
//! - `7.guard-2` is written by its second guard. What it says stays true, also if that guard was replaced and writes late.

use crate::family::Member;
use crate::lock::Lock;
use crate::queue::Need;
use crate::system::{self, Identity, Mark};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Waiting,
    Running,
}

/// Why a job is stopped although its command has not ended.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// It used so many bytes.
    OverBudget(u64),
    MemoryIsLow,
    NoGuardLives,
}

/// What the front says.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct JobFile {
    pub id: u64,
    pub boot: String,
    pub mark: Mark,
    pub need: Need,
    pub command: Vec<String>,
    pub folder: PathBuf,
    /// In seconds since 1970, to show it. Nothing is decided by it.
    pub asked_at: u64,
    pub started_at: Option<u64>,
    /// Of the looks of its front, while that waits or does the work of a guard.
    pub count: u64,
    pub stage: Stage,
    pub front: Identity,
    /// The number of the present guard. The first is 1.
    pub guard: u32,
    pub guard_is: Option<Identity>,
    /// The command.
    pub main: Option<Member>,
    pub main_has_ended: bool,
    /// While the front does the work of a guard.
    pub known: Vec<Member>,
    pub reason: Option<Reason>,
}

/// One process that was stopped.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Stopped {
    pub name: String,
    pub process: Identity,
    pub memory: u64,
}

/// What one guard says.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct GuardFile {
    pub number: u32,
    /// Of its looks.
    pub count: u64,
    pub used: u64,
    /// The most that it has seen in use.
    pub peak: u64,
    pub known: Vec<Member>,
    pub reason: Option<Reason>,
    pub stopped: Vec<Stopped>,
    pub released: bool,
}

/// All that is said about one job.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Job {
    pub file: JobFile,
    /// By their numbers.
    pub guards: Vec<GuardFile>,
}

impl Job {
    pub fn is_released(&self) -> bool {
        self.guards.iter().any(|guard| guard.released)
    }

    pub fn is_running(&self) -> bool {
        self.file.stage == Stage::Running && !self.is_released()
    }

    pub fn reason(&self) -> Option<Reason> {
        let guards = self.guards.iter().map(|guard| guard.reason);
        guards.chain([self.file.reason]).flatten().next()
    }

    /// The present guard, once it has looked.
    pub fn guard(&self) -> Option<&GuardFile> {
        let is_present = |guard: &&GuardFile| guard.number == self.file.guard;
        self.guards.iter().find(is_present)
    }

    /// When a guard last looked. While a guard is replaced, that is the one before.
    pub fn used(&self) -> u64 {
        self.guards.last().map_or(0, |guard| guard.used)
    }

    pub fn peak(&self) -> u64 {
        let peaks = self.guards.iter().map(|guard| guard.peak);
        peaks.max().unwrap_or(0)
    }

    pub fn known(&self) -> impl Iterator<Item = &Member> {
        let known = self.guards.iter().flat_map(|guard| &guard.known);
        known.chain(&self.file.known).chain(&self.file.main)
    }
}

#[derive(Debug)]
pub struct Folder {
    root: PathBuf,
    boot: String,
    /// Of who may start.
    pub queue: Lock,
    /// Of who is stopped when memory is low. Only guards take it, so a halted waiter does not hold them up.
    pub low: Lock,
}

impl Folder {
    /// Once in each process, because of its locks.
    pub fn open(root: PathBuf) -> io::Result<Folder> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700).create(&root)?;
        Ok(Folder {
            boot: system::boot()?,
            queue: Lock::open(&root.join("queue.lock"))?,
            low: Lock::open(&root.join("low.lock"))?,
            root,
        })
    }

    /// Makes nothing, for one that only shows what there is. Its locks cannot be taken.
    pub fn open_to_read(root: PathBuf) -> io::Result<Folder> {
        Ok(Folder {
            boot: system::boot()?,
            queue: Lock::open_to_ask(&root.join("queue.lock"))?,
            low: Lock::open_to_ask(&root.join("low.lock"))?,
            root,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn boot(&self) -> &str {
        &self.boot
    }

    fn job_path(&self, id: u64) -> PathBuf {
        self.root.join(format!("{id}.job"))
    }

    fn guard_path(&self, id: u64, number: u32) -> PathBuf {
        self.root.join(format!("{id}.guard-{number}"))
    }

    pub fn save_job(&self, job: &JobFile) -> io::Result<()> {
        replace(&self.job_path(job.id), job)
    }

    pub fn save_guard(&self, id: u64, guard: &GuardFile) -> io::Result<()> {
        replace(&self.guard_path(id, guard.number), guard)
    }

    /// Nothing if it is gone, or from before the machine started.
    pub fn job_file(&self, id: u64) -> io::Result<Option<JobFile>> {
        let job: Option<JobFile> = read(&self.job_path(id))?;
        Ok(job.filter(|job| job.boot == self.boot))
    }

    pub fn job(&self, id: u64) -> io::Result<Option<Job>> {
        let Some(file) = self.job_file(id)? else {
            return Ok(None);
        };
        let mut guards = Vec::new();
        for number in 1..=file.guard {
            guards.extend(read(&self.guard_path(id, number))?);
        }
        Ok(Some(Job { file, guards }))
    }

    /// The numbers of the jobs, and their files.
    fn listed(&self) -> io::Result<BTreeMap<u64, Vec<PathBuf>>> {
        let mut found = BTreeMap::<u64, Vec<PathBuf>>::new();
        let entries = match fs::read_dir(&self.root) {
            // Nobody has made it, or somebody has deleted it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(found),
            entries => entries?,
        };
        for entry in entries {
            let path = entry?.path();
            let name = path.file_name().and_then(|name| name.to_str());
            let id = name
                .and_then(|name| name.split_once('.'))
                .and_then(|(id, _)| id.parse().ok());
            if let Some(id) = id {
                found.entry(id).or_default().push(path);
            }
        }
        Ok(found)
    }

    /// All jobs, in the order in which they asked.
    pub fn jobs(&self) -> io::Result<Vec<Job>> {
        let ids = self.listed()?.into_keys();
        ids.filter_map(|id| self.job(id).transpose()).collect()
    }

    /// Removes files of jobs that are gone. For whoever holds the lock of the queue.
    pub fn tidy(&self) -> io::Result<()> {
        for (id, files) in self.listed()? {
            if self.job_file(id)?.is_none() {
                files.iter().try_for_each(|file| remove(file))?;
            }
        }
        Ok(())
    }

    /// The reservation first. It is no error if they are gone, or the whole folder.
    pub fn remove(&self, id: u64) -> io::Result<()> {
        remove(&self.job_path(id))?;
        let files = self.listed()?.remove(&id).unwrap_or_default();
        files.iter().try_for_each(|file| remove(file))
    }

    /// Above the counter and above every file, so a lost counter gives no number twice. For whoever holds the lock.
    pub fn next_id(&self) -> io::Result<u64> {
        let path = self.root.join("counter");
        let counter = match fs::read_to_string(&path) {
            Ok(source) => source.trim().parse().unwrap_or(0),
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        let last = self.listed()?.into_keys().next_back().unwrap_or(0);
        let id = last.max(counter) + 1;
        replace(&path, &id)?;
        Ok(id)
    }
}

pub fn random_word() -> io::Result<String> {
    let mut bytes = [0_u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn replace(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(".new");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true).mode(0o600);
    let mut file = options.open(&name)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    fs::rename(&name, path)
}

fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let named = |error: String| io::Error::other(format!("{}: {error}", path.display()));
    match fs::read(path) {
        Ok(source) => serde_json::from_slice(&source)
            .map(Some)
            .map_err(|error| named(error.to_string())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(named(error.to_string())),
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
