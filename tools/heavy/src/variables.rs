//! What the job is told of its reservation. A smaller value of the caller stays, a larger one is lowered.

use crate::queue::Need;
use crate::settings::GIB;

pub const JOBS: &str = "JOBS";
pub const CARGO: &str = "CARGO_BUILD_JOBS";
pub const LEAN: &str = "LEAN_NUM_THREADS";
pub const SPOCK: &str = "SPOCK_MAX_MEMORY";

/// The machine, as far as a value can be relative to it.
#[derive(Clone, Copy, Debug)]
pub struct Machine {
    pub memory: u64,
    pub cores: u32,
}

/// What to set, and the names of those that were lowered.
pub fn for_job(
    need: Need,
    machine: Machine,
    given: impl Fn(&str) -> Option<String>,
) -> (Vec<(&'static str, String)>, Vec<&'static str>) {
    let mut values = Vec::new();
    let mut lowered = Vec::new();
    // One of these can use 8 GB, and 2 GB are for the rest.
    let by_memory = (need.memory / GIB).saturating_sub(2) / 8;
    let cores = u64::from(need.cores);
    for (name, most) in [
        (JOBS, by_memory.min(cores).max(1)),
        (CARGO, cores),
        (LEAN, cores),
    ] {
        let value = given(name).filter(|value| !value.trim().is_empty());
        let is_smaller = value
            .as_deref()
            .is_some_and(|value| count(name, value, machine).is_some_and(|count| count <= most));
        if !is_smaller {
            if value.is_some() {
                lowered.push(name);
            }
            values.push((name, most.to_string()));
        }
    }
    let most = need.memory / 10 * 8;
    let value = given(SPOCK).filter(|value| !value.trim().is_empty());
    let is_smaller = value
        .as_deref()
        .is_some_and(|value| size(value, machine).is_some_and(|size| size <= most));
    if !is_smaller {
        if value.is_some() {
            lowered.push(SPOCK);
        }
        // Rounding must not raise it.
        let written = if most.is_multiple_of(GIB) {
            format!("{}G", most / GIB)
        } else {
            format!("{}M", (most >> 20).max(1))
        };
        values.push((SPOCK, written));
    }
    (values, lowered)
}

fn count(name: &str, value: &str, machine: Machine) -> Option<u64> {
    let count: i64 = value.trim().parse().ok()?;
    // Cargo counts a negative number down from all cores.
    let count = if count < 0 && name == CARGO {
        i64::from(machine.cores) + count
    } else {
        count
    };
    u64::try_from(count).ok().filter(|count| *count > 0)
}

/// As spock reads it: `16G`, `500MB`, `0.5gib` or `40%`. Nothing for one that it would not understand.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
fn size(value: &str, machine: Machine) -> Option<u64> {
    let value = value.trim().to_ascii_lowercase();
    let at = value
        .find(|letter: char| !letter.is_ascii_digit() && letter != '.')
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(at);
    let number: f64 = number.parse().ok()?;
    let factor = match unit.trim() {
        "%" => machine.memory as f64 / 100.0,
        "" | "b" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "g" | "gb" | "gib" => GIB as f64,
        "t" | "tb" | "tib" => 1024.0 * GIB as f64,
        _ => return None,
    };
    Some((number * factor) as u64).filter(|size| *size > 0)
}
