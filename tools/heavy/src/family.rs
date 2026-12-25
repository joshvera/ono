//! Which processes belong to a job: whoever was started by one of them, and whoever shows its mark.

use crate::system::{Identity, Process};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// After so many full looks without it, whatever it had started has been found.
const LOOKS_TO_FORGET: u32 = 4;

/// One process of the job, and every version of it that was seen. What it started names one of them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Member {
    pub id: Identity,
    pub versions: Vec<i32>,
}

impl From<Process> for Member {
    fn from(process: Process) -> Member {
        Member {
            id: process.id,
            versions: vec![process.version],
        }
    }
}

#[derive(Debug)]
struct Kept {
    member: Member,
    looks_without: u32,
}

#[derive(Debug, Default)]
pub struct Family {
    members: HashMap<u64, Kept>,
    /// Who had which version.
    versions: HashSet<i32>,
    /// Programs of `heavy` itself. They have the marked file open too.
    never: HashSet<u64>,
    /// On Linux, the front is given what has lost its parent.
    adopter: Option<u64>,
    /// Those that showed no mark, in that version.
    unmarked: HashMap<u64, i32>,
}

impl Family {
    pub fn new(front: Identity, own: Identity) -> Family {
        Family {
            never: HashSet::from([front.unique, own.unique]),
            adopter: cfg!(target_os = "linux").then_some(front.unique),
            ..Family::default()
        }
    }

    /// True if it was not known.
    pub fn learn(&mut self, member: &Member) -> bool {
        if self.never.contains(&member.id.unique) {
            return false;
        }
        self.versions.extend(&member.versions);
        let mut is_new = false;
        let kept = self.members.entry(member.id.unique).or_insert_with(|| {
            is_new = true;
            Kept {
                member: Member {
                    id: member.id,
                    versions: Vec::new(),
                },
                looks_without: 0,
            }
        });
        for version in &member.versions {
            if !kept.member.versions.contains(version) {
                kept.member.versions.push(*version);
            }
        }
        is_new
    }

    fn was_started_by_one(&self, process: &Process) -> bool {
        self.members.contains_key(&process.parent)
            || self.adopter == Some(process.parent)
            || process
                .started_by
                .is_some_and(|version| self.versions.contains(&version))
    }

    /// All of the job that are in this list, and those of them that were not known.
    pub fn look(
        &mut self,
        list: &[Process],
        mut shows_mark: impl FnMut(&Process) -> bool,
    ) -> (Vec<Process>, Vec<Identity>) {
        let mut new = Vec::new();
        for process in list {
            let unique = process.id.unique;
            if self.members.contains_key(&unique) {
                self.learn(&Member::from(*process));
            } else if !self.never.contains(&unique)
                && self.unmarked.get(&unique) != Some(&process.version)
            {
                if shows_mark(process) {
                    self.learn(&Member::from(*process));
                    new.push(process.id);
                } else {
                    self.unmarked.insert(unique, process.version);
                }
            }
        }
        // A parent can stand behind its child.
        loop {
            let before = new.len();
            for process in list {
                let is_known = self.members.contains_key(&process.id.unique);
                if !is_known
                    && self.was_started_by_one(process)
                    && self.learn(&Member::from(*process))
                {
                    new.push(process.id);
                }
            }
            if new.len() == before {
                break;
            }
        }
        let is_one = |process: &&Process| self.members.contains_key(&process.id.unique);
        let live: Vec<Process> = list.iter().filter(is_one).copied().collect();
        self.forget(list, &live);
        (live, new)
    }

    /// The kernel tells of processes one by one, so whoever is not among them can still run.
    pub fn hear(&mut self, news: &[Process]) -> Vec<Identity> {
        let mut new = Vec::new();
        for process in news {
            let is_known = self.members.contains_key(&process.id.unique);
            if (is_known || self.was_started_by_one(process)) && self.learn(&Member::from(*process))
            {
                new.push(process.id);
            }
        }
        new
    }

    fn forget(&mut self, list: &[Process], live: &[Process]) {
        let live: HashSet<u64> = live.iter().map(|process| process.id.unique).collect();
        for (unique, kept) in &mut self.members {
            kept.looks_without = if live.contains(unique) {
                0
            } else {
                kept.looks_without + 1
            };
        }
        let before = self.members.len();
        self.members
            .retain(|_, kept| kept.looks_without <= LOOKS_TO_FORGET);
        if self.members.len() != before {
            let versions = self.members.values().flat_map(|kept| &kept.member.versions);
            self.versions = versions.copied().collect();
        }
        let listed: HashSet<u64> = list.iter().map(|process| process.id.unique).collect();
        self.unmarked.retain(|unique, _| listed.contains(unique));
    }

    pub fn members(&self) -> Vec<Member> {
        let mut members: Vec<Member> = self
            .members
            .values()
            .map(|kept| kept.member.clone())
            .collect();
        members.sort_unstable_by_key(|member| member.id.unique);
        members
    }
}
