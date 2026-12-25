//! The log: what was stopped and why, and how much each job used. Also the words for it.

use crate::files::{Folder, Job, Reason, Stopped};
use crate::settings::gb;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::time::{SystemTime, UNIX_EPOCH};

const LARGEST: u64 = 1 << 20;

/// In seconds since 1970, to show it.
pub fn wall_clock() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

/// In UTC.
pub fn date(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Years begin in March here, so that the odd day is the last one.
    let days = days + 719_468;
    let era = days / 146_097;
    let day = days % 146_097;
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = year + era * 400 + next;
    let (hour, minute, second) = (rest / 3_600, rest / 60 % 60, rest % 60);
    format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// The job goes on if this fails.
pub fn note(folder: &Folder, text: &str) {
    let _ = append(folder, text);
}

fn append(folder: &Folder, text: &str) -> io::Result<()> {
    let path = folder.root().join("log");
    if fs::metadata(&path).is_ok_and(|about| about.len() > LARGEST) {
        fs::rename(&path, folder.root().join("log.old"))?;
    }
    let mut options = fs::OpenOptions::new();
    let mut file = options.append(true).create(true).mode(0o600).open(path)?;
    file.write_all(format!("{} {text}\n", date(wall_clock())).as_bytes())
}

pub fn short(command: &[String]) -> String {
    const MOST: usize = 70;
    let all = command.join(" ");
    let all: String = all
        .chars()
        .map(|letter| if letter.is_control() { ' ' } else { letter })
        .collect();
    if all.chars().count() <= MOST {
        return all;
    }
    let start: String = all.chars().take(MOST - 3).collect();
    start + "..."
}

pub fn title(job: &Job) -> String {
    format!("job {} [{}]", job.file.id, short(&job.file.command))
}

pub fn reason(job: &Job, reason: Reason) -> String {
    match reason {
        Reason::OverBudget(used) => format!(
            "it used {} and had reserved {}",
            gb(used),
            gb(job.file.need.memory)
        ),
        Reason::MemoryIsLow => "the memory of the machine is critically low".to_owned(),
        Reason::NoGuardLives => "no guard could be kept running for it".to_owned(),
    }
}

pub fn stopped(one: &Stopped) -> String {
    format!(
        "stopped {} (process {}, {})",
        one.name,
        one.process.pid,
        gb(one.memory)
    )
}
