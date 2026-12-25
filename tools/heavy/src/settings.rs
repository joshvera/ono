//! The limits. Defaults come from the machine, and a file can change any of them.

use crate::queue::{Limits, Need};
use crate::system::Memory;
use processes::Pressure;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::{fs, io};

pub const GIB: u64 = 1 << 30;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub limits: Limits,
    /// What a job reserves that says nothing.
    pub job: Need,
    /// The same for one that only compiles with cargo.
    pub cargo: Need,
    /// Below this share of available memory, in percent, no job starts.
    pub warning: u32,
    /// And below this one, jobs are stopped.
    pub critical: u32,
    /// A job that uses less is not stopped for the memory of the machine.
    pub spare_below: u64,
    /// For tests: read the memory of the machine from here.
    memory_file: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Written {
    memory_gb: Option<f64>,
    cores: Option<u32>,
    jobs: Option<usize>,
    job_memory_gb: Option<f64>,
    cargo_memory_gb: Option<f64>,
    job_cores: Option<u32>,
    warning_percent: Option<u32>,
    critical_percent: Option<u32>,
    spare_below_gb: Option<f64>,
    memory_file: Option<PathBuf>,
}

/// In bytes, or nothing for a number that is not above zero.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn bytes(gb: f64) -> Option<u64> {
    let bytes = gb * GIB as f64;
    (bytes >= 1.0 && bytes <= u64::MAX as f64).then_some(bytes as u64)
}

#[allow(clippy::cast_precision_loss)]
pub fn gb(bytes: u64) -> String {
    let gb = bytes as f64 / GIB as f64;
    if gb >= 100.0 || (gb - gb.round()).abs() < 0.005 {
        format!("{gb:.0} GB")
    } else {
        format!("{gb:.2} GB")
    }
}

impl Settings {
    /// Half of the memory, three quarters of the cores and six jobs. All are rounded down, and none is below one.
    pub fn of_machine(memory: u64, cores: u32) -> Settings {
        let memory = (memory / 2 / GIB).max(1);
        let cores = (cores * 3 / 4).max(1);
        let job = |most: u64| Need {
            memory: most.min(memory / 3).max(1) * GIB,
            cores: 4.min(cores / 3).max(1),
        };
        Settings {
            limits: Limits {
                memory: memory * GIB,
                cores,
                jobs: 6,
            },
            job: job(20),
            cargo: job(12),
            warning: 20,
            critical: 8,
            spare_below: GIB,
            memory_file: None,
        }
    }

    /// With what the file changes. No file changes nothing.
    pub fn read(file: &Path) -> io::Result<Settings> {
        let cores = std::thread::available_parallelism()?;
        let cores = u32::try_from(cores.get()).unwrap_or(u32::MAX);
        let defaults = Settings::of_machine(processes::total_memory()?, cores);
        let named = |error: &dyn std::fmt::Display| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {error}", file.display()),
            )
        };
        let written = match fs::read(file) {
            Ok(source) => serde_json::from_slice(&source).map_err(|error| named(&error))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(defaults),
            Err(error) => return Err(named(&error)),
        };
        defaults.with(written).map_err(|error| named(&error))
    }

    fn with(mut self, written: Written) -> Result<Settings, String> {
        let size = |name: &str, given: Option<f64>, default: u64| match given {
            Some(given) => bytes(given).ok_or(format!("{name} has to be above 0")),
            None => Ok(default),
        };
        self.limits.memory = size("memory_gb", written.memory_gb, self.limits.memory)?;
        self.limits.cores = written.cores.unwrap_or(self.limits.cores);
        self.limits.jobs = written.jobs.unwrap_or(self.limits.jobs);
        self.job.memory = size("job_memory_gb", written.job_memory_gb, self.job.memory)?;
        self.cargo.memory = size(
            "cargo_memory_gb",
            written.cargo_memory_gb,
            self.cargo.memory,
        )?;
        self.job.cores = written.job_cores.unwrap_or(self.job.cores);
        self.cargo.cores = self.job.cores;
        self.warning = written.warning_percent.unwrap_or(self.warning);
        self.critical = written.critical_percent.unwrap_or(self.critical);
        self.spare_below = size("spare_below_gb", written.spare_below_gb, self.spare_below)?;
        self.memory_file = written.memory_file;
        if self.limits.cores == 0 || self.limits.jobs == 0 || self.job.cores == 0 {
            return Err("cores, jobs and job_cores have to be above 0".to_owned());
        }
        if self.critical > self.warning || self.warning > 100 {
            return Err(
                "critical_percent has to be at most warning_percent, and that 100".to_owned(),
            );
        }
        Ok(self)
    }

    /// How short memory is, by the kernel's word or by the share that is available.
    pub fn pressure(&self, system: io::Result<Memory>) -> io::Result<Pressure> {
        let memory = match &self.memory_file {
            Some(file) => Memory {
                pressure: Pressure::Normal,
                available: fs::read_to_string(file)?
                    .trim()
                    .parse()
                    .map_err(io::Error::other)?,
            },
            None => system?,
        };
        let by_share = if memory.available < self.critical {
            Pressure::Critical
        } else if memory.available < self.warning {
            Pressure::Warning
        } else {
            Pressure::Normal
        };
        Ok(memory.pressure.max(by_share))
    }
}
