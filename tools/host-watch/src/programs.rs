//! The programs that use the most memory, and what may be said of them.

use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How many are written down.
pub const LARGEST: usize = 5;
const MINUTE: Duration = Duration::from_secs(60);
const MOST_WORDS: usize = 4;
const KEPT_WORDS: usize = 3;
const ODD: &str = "odd-name";
const LONGEST_NAME: usize = 24;
/// The names of the agents that ono opens.
const AGENTS: [&str; 4] = ["claude", "codex", "agy", "pi"];

/// A name that someone else chose, cut down so that it cannot say anything in a prompt. One that is odd, with other
/// characters than names of programs have or with as many words as a sentence, is not shown at all.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Name(String);

impl Name {
    pub fn clean(given: &[u8]) -> Name {
        let is_usual = |byte: &u8| byte.is_ascii_alphanumeric() || b" ._+-()".contains(byte);
        let words = given.split(|byte| !byte.is_ascii_alphanumeric());
        let count = words.filter(|word| !word.is_empty()).count();
        if !given.iter().all(is_usual) || !(1..=MOST_WORDS).contains(&count) {
            return Name(ODD.to_owned());
        }
        let mut name = String::new();
        let mut kept = 1;
        let mut gap = None;
        for byte in given {
            if !byte.is_ascii_alphanumeric() {
                gap = Some(if b"._+-".contains(byte) {
                    char::from(*byte)
                } else {
                    '-'
                });
                continue;
            }
            if let Some(gap) = gap.take().filter(|_| !name.is_empty()) {
                kept += 1;
                if kept > KEPT_WORDS {
                    break;
                }
                name.push(gap);
            }
            name.push(char::from(*byte));
        }
        name.truncate(LONGEST_NAME);
        Name(name)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn is_an_agent(&self) -> bool {
        AGENTS.contains(&self.0.as_str())
    }
}

/// What the system says about one program.
#[derive(Clone, Debug)]
pub struct About {
    pub name: Name,
    pub parent: i32,
    pub folder: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Program {
    pub pid: i32,
    pub size: u64,
    pub name: Name,
    /// From the nearest.
    pub parents: Vec<Name>,
    pub folder: Option<PathBuf>,
    /// Where the agent that started it works, or else its own folder.
    pub works_for: Option<PathBuf>,
}

impl Program {
    /// With its parents, up to the first program of all.
    pub fn look_up(
        pid: i32,
        size: u64,
        about: &mut impl FnMut(i32) -> Option<About>,
    ) -> Option<Program> {
        const DEEPEST: usize = 24;
        let own = about(pid)?;
        let mut works_for = own.name.is_an_agent().then(|| own.folder.clone()).flatten();
        let mut parents = Vec::new();
        let mut next = own.parent;
        while next > 1 && parents.len() < DEEPEST {
            let Some(parent) = about(next) else { break };
            if works_for.is_none() && parent.name.is_an_agent() {
                works_for = parent.folder;
            }
            next = parent.parent;
            parents.push(parent.name);
        }
        let works_for = works_for.or_else(|| own.folder.clone());
        Some(Program {
            pid,
            size,
            name: own.name,
            parents,
            folder: own.folder,
            works_for,
        })
    }

    /// The folder directly below one of the roots, or None.
    pub fn project(&self, roots: &[PathBuf]) -> Option<Name> {
        let folder = self.works_for.as_deref()?;
        roots.iter().find_map(|root| first_below(root, folder))
    }
}

fn first_below(root: &Path, folder: &Path) -> Option<Name> {
    let first = folder.strip_prefix(root).ok()?.components().next()?;
    Some(Name::clean(first.as_os_str().as_encoded_bytes()))
}

/// One pass over all programs that may be read.
#[derive(Clone, Debug, Default)]
pub struct Pass {
    pub sizes: Vec<(i32, u64)>,
    /// Those of other users, mostly the system's.
    pub unreadable: usize,
}

/// What is known after a pass.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub at: Duration,
    pub largest: Vec<Program>,
    /// The one that grew the most in the last minute, and by how much.
    pub grew: Option<(Program, u64)>,
    pub total: u64,
    pub count: usize,
    pub unreadable: usize,
}

/// The sizes of the last minute, by process ID.
#[derive(Debug, Default)]
pub struct Passes(VecDeque<(Duration, HashMap<i32, u64>)>);

impl Passes {
    pub fn add(
        &mut self,
        at: Duration,
        mut pass: Pass,
        mut about: impl FnMut(i32) -> Option<About>,
    ) -> Snapshot {
        let mut spare = HashMap::new();
        while self
            .0
            .front()
            .is_some_and(|(then, _)| at.saturating_sub(*then) > MINUTE)
        {
            spare = self
                .0
                .pop_front()
                .map(|(_, sizes)| sizes)
                .unwrap_or_default();
        }
        pass.sizes
            .sort_unstable_by_key(|(_, size)| std::cmp::Reverse(*size));
        let largest = pass.sizes.iter().take(LARGEST);
        let largest = largest
            .filter_map(|(pid, size)| Program::look_up(*pid, *size, &mut about))
            .collect();
        let grew = self
            .grew(&pass)
            .and_then(|(pid, size, by)| Some((Program::look_up(pid, size, &mut about)?, by)));
        let snapshot = Snapshot {
            at,
            largest,
            grew,
            total: pass.sizes.iter().map(|(_, size)| size).sum(),
            count: pass.sizes.len(),
            unreadable: pass.unreadable,
        };
        spare.clear();
        spare.extend(pass.sizes);
        self.0.push_back((at, spare));
        snapshot
    }

    /// One that was not there a minute ago grew from nothing.
    fn grew(&self, pass: &Pass) -> Option<(i32, u64, u64)> {
        let (_, before) = self.0.front()?;
        let by = |(pid, size): &(i32, u64)| {
            (
                *pid,
                *size,
                size.saturating_sub(before.get(pid).copied().unwrap_or(0)),
            )
        };
        pass.sizes
            .iter()
            .map(by)
            .max_by_key(|(_, _, by)| *by)
            .filter(|(_, _, by)| *by > 0)
    }
}
