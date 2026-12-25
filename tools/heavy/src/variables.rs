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

#[cfg(test)]
mod tests {
    use super::*;

    const MACHINE: Machine = Machine {
        memory: 100 * GIB,
        cores: 16,
    };

    fn told(gb: u64, cores: u32, given: &[(&str, &str)]) -> (Vec<String>, Vec<&'static str>) {
        let need = Need {
            memory: gb * GIB,
            cores,
        };
        let find = |name: &str| {
            let found = given.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| (*value).to_owned())
        };
        let (values, lowered) = for_job(need, MACHINE, find);
        let lines = values.iter().map(|(name, value)| format!("{name}={value}"));
        (lines.collect(), lowered)
    }

    #[test]
    fn values_follow_from_the_reservation() {
        let all = |jobs, cores, memory: &str| {
            vec![
                format!("JOBS={jobs}"),
                format!("CARGO_BUILD_JOBS={cores}"),
                format!("LEAN_NUM_THREADS={cores}"),
                format!("SPOCK_MAX_MEMORY={memory}"),
            ]
        };
        assert_eq!(told(20, 4, &[]).0, all(2, 4, "16G"));
        assert_eq!(told(4, 2, &[]).0, all(1, 2, "3276M"));
        assert_eq!(told(50, 5, &[]).0, all(5, 5, "40G"));
        assert_eq!(told(9, 4, &[]).0, all(1, 4, "7372M"));
    }

    #[test]
    fn a_smaller_value_stays_and_a_larger_one_is_lowered() {
        for value in ["16G", "500MB", "0.5 gib", "16%", "1024"] {
            let (values, lowered) = told(20, 4, &[(SPOCK, value)]);
            assert!(!values.concat().contains(SPOCK), "{value}");
            assert!(lowered.is_empty(), "{value}");
        }
        for value in ["17G", "17%", "1t", "much", "0", "-1G"] {
            let (values, lowered) = told(20, 4, &[(SPOCK, value)]);
            assert!(
                values.contains(&"SPOCK_MAX_MEMORY=16G".to_owned()),
                "{value}"
            );
            assert_eq!(lowered, [SPOCK], "{value}");
        }
        // Cargo counts these down from all 16 cores.
        assert!(told(20, 4, &[(CARGO, "-12")]).1.is_empty());
        assert_eq!(told(20, 4, &[(CARGO, "-2")]).1, [CARGO]);
        assert_eq!(told(20, 4, &[(JOBS, "-12")]).1, [JOBS]);
        assert!(told(20, 4, &[(JOBS, ""), (LEAN, "3")]).1.is_empty());
    }
}
