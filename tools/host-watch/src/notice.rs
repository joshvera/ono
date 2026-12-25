//! The words of a notice. An orchestrator reads a prompt as its user's words, so there is nothing in it that a stranger
//! can write, except for names that [`Name::clean`] has cut down.

use crate::GIB;
use crate::book::{Change, Moment, News};
use crate::programs::{Name, Program, Snapshot};
use crate::rule::{DISK_LOW, DISK_URGENT, Rule, SWAP_HIGH};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const NOTE: &str = "Notice from host-watch. Look at the live state before acting.";
/// Less growth than this in a minute is not worth a sentence.
const NOTABLE: u64 = GIB;
const OLD: Duration = Duration::from_secs(10);

/// How things are.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub now: Moment,
    /// On the clock of the snapshot.
    pub awake: Duration,
    pub free_disk: Option<u64>,
    pub swap: Option<u64>,
    pub swap_grown: u64,
    pub snapshot: Option<Arc<Snapshot>>,
}

pub fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / GIB as f64)
}

fn known(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "unknown".to_owned(), gib)
}

fn lasting(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..7_200 => format!("{} min", seconds / 60),
        _ => format!("{} h", seconds / 3_600),
    }
}

impl Facts {
    fn what_began(&self, rule: Rule) -> String {
        let (free, swap) = (known(self.free_disk), known(self.swap));
        match rule {
            Rule::DiskLow => format!(
                "disk space is low, {free} free (told under {})",
                gib(DISK_LOW.0)
            ),
            Rule::DiskUrgent => format!(
                "URGENT, the disk is nearly full, {free} free (told under {})",
                gib(DISK_URGENT.0)
            ),
            Rule::SwapFast => {
                let grown = gib(self.swap_grown);
                format!("URGENT, swap is growing fast, {swap} in use, {grown} more than 30 s ago")
            }
            Rule::SwapHigh => format!(
                "swap is high, {swap} in use (told over {})",
                gib(SWAP_HIGH.0)
            ),
            Rule::Pressure => {
                format!("URGENT, macOS calls the memory pressure critical, {swap} of swap in use")
            }
            Rule::Rex => "Rex is not usable on this Mac, its checks fail".to_owned(),
            Rule::Ono => "ono is not usable from this Mac, its checks fail".to_owned(),
        }
    }

    fn what_ended(&self, rule: Rule) -> String {
        let (free, swap) = (known(self.free_disk), known(self.swap));
        match rule {
            Rule::DiskLow => format!("disk space is no longer low, {free} free"),
            Rule::DiskUrgent => format!("the disk is no longer nearly full, {free} free"),
            Rule::SwapFast => format!("swap has stopped growing, {swap} in use"),
            Rule::SwapHigh => format!("swap is no longer high, {swap} in use"),
            Rule::Pressure => format!("the memory pressure is normal again, {swap} of swap in use"),
            Rule::Rex => "Rex is usable again".to_owned(),
            Rule::Ono => "ono is usable again".to_owned(),
        }
    }

    pub fn text(&self, news: &News, roots: &[PathBuf]) -> String {
        let mut sentences = Vec::new();
        match news.change {
            Change::Began(since) => {
                sentences.push(format!("host-watch: {}.", self.what_began(news.rule)));
                let ago = self.now.saturating_sub(since);
                if ago >= 60 {
                    sentences.push(format!("It began {} ago.", lasting(ago)));
                }
                if news.rule.is_about_memory() {
                    sentences.extend(self.programs(roots));
                }
            }
            Change::Ended(past) => {
                sentences.push(format!("host-watch: {}.", self.what_ended(news.rule)));
                let ago = self.now.saturating_sub(past.until);
                let until = if ago >= 60 {
                    format!(", until {} ago", lasting(ago))
                } else {
                    String::new()
                };
                sentences.push(format!(
                    "It lasted {}{until}.",
                    lasting(past.until.saturating_sub(past.since))
                ));
            }
        }
        match news.untold {
            0 => {}
            1 => sentences
                .push("It also happened once before, which could not be told then.".to_owned()),
            times => sentences.push(format!(
                "It also happened {times} times before, which could not be told then."
            )),
        }
        sentences.push(NOTE.to_owned());
        sentences.join(" ")
    }

    /// The largest can be innocent, so the one that grew the most is named too.
    fn programs(&self, roots: &[PathBuf]) -> Vec<String> {
        let Some(snapshot) = &self.snapshot else {
            return vec!["The programs could not be read.".to_owned()];
        };
        let named = |program: &Program| {
            let project = program.project(roots);
            let project = project.as_ref().map_or("unknown", Name::as_str);
            format!(
                "`{}` (PID {}, project {project}, {})",
                program.name.as_str(),
                program.pid,
                gib(program.size)
            )
        };
        let grew = snapshot.grew.as_ref().filter(|(_, by)| *by >= NOTABLE);
        let mut sentences = Vec::new();
        if let Some((program, by)) = grew {
            sentences.push(format!(
                "Grew the most in the last minute, by {}: {}.",
                gib(*by),
                named(program)
            ));
        }
        let largest = snapshot.largest.first();
        if let Some(program) =
            largest.filter(|largest| grew.is_none_or(|(grew, _)| grew.pid != largest.pid))
        {
            sentences.push(format!("Largest: {}.", named(program)));
        }
        let age = self.awake.saturating_sub(snapshot.at);
        if age > OLD {
            sentences.push(format!(
                "That was {} ago, since then the programs could not be read.",
                lasting(age.as_secs())
            ));
        }
        sentences
    }
}
