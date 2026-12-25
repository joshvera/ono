//! A job and a system for tests.

use crate::files::{GuardFile, Job, JobFile, Stage};
use crate::queue::Need;
use crate::settings::GIB;
use crate::system::{Identity, Mark, Memory, Process, System};
use processes::Pressure;
use std::ffi::c_int;
use std::io;

/// With its first guard, which has looked so many times. In GB.
pub fn job(id: u64, used: u64, reserved: u64, count: u64) -> Job {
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

pub fn process(pid: i32, unique: u64, parent: u64) -> Process {
    Process {
        id: Identity { pid, unique },
        parent,
        version: pid,
        started_by: None,
    }
}

/// Nobody in it ends by a signal.
#[derive(Default)]
pub struct MadeUp {
    pub list: Vec<Process>,
    pub signals: Vec<(i32, c_int)>,
}

impl System for MadeUp {
    fn processes(&mut self) -> io::Result<Vec<Process>> {
        Ok(self.list.clone())
    }

    fn news(&mut self) -> Vec<Process> {
        Vec::new()
    }

    fn follow(&mut self, _process: Identity) {}

    fn shows(&mut self, _process: &Process, _mark: &Mark) -> bool {
        false
    }

    fn is_there(&mut self, process: Identity) -> bool {
        self.list.iter().any(|one| one.id == process)
    }

    fn signal(&mut self, process: Identity, signal: c_int) -> io::Result<bool> {
        self.signals.push((process.pid, signal));
        Ok(self.is_there(process))
    }

    fn footprint(&mut self, _process: Identity) -> u64 {
        0
    }

    fn name(&mut self, process: Identity) -> String {
        process.pid.to_string()
    }

    fn memory(&mut self) -> io::Result<Memory> {
        Ok(Memory {
            pressure: Pressure::Normal,
            available: 100,
        })
    }
}
