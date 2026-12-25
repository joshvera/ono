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

    /// Never by its process ID, which another one can have by now.
    fn is_member(&self, process: &Process) -> bool {
        self.members.contains_key(&process.id.unique)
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
            if self.is_member(process) {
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
                if !self.is_member(process)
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
        let live = list.iter().filter(|process| self.is_member(process));
        let live: Vec<Process> = live.copied().collect();
        self.forget(list, &live);
        (live, new)
    }

    /// The kernel tells of processes one by one, so whoever is not among them can still run. They come in any order, and a
    /// parent that is told of after its child can be the only one that explains it.
    pub fn hear(&mut self, news: &[Process]) -> Vec<Identity> {
        let mut new = Vec::new();
        let mut unexplained = news.to_vec();
        loop {
            let before = unexplained.len();
            unexplained.retain(|process| {
                let is_one = self.is_member(process) || self.was_started_by_one(process);
                if is_one && self.learn(&Member::from(*process)) {
                    new.push(process.id);
                }
                !is_one
            });
            if unexplained.len() == before {
                return new;
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn id(number: u64) -> Identity {
        Identity {
            pid: i32::try_from(number).unwrap(),
            unique: number,
        }
    }

    fn process(number: u64, parent: u64, version: i32, started_by: i32) -> Process {
        Process {
            id: id(number),
            parent,
            version,
            started_by: Some(started_by),
        }
    }

    fn family() -> Family {
        let mut family = Family::new(id(10), id(11));
        family.learn(&Member::from(process(20, 10, 200, 100)));
        family
    }

    fn found(family: &mut Family, list: &[Process]) -> Vec<u64> {
        let (live, _) = family.look(list, |_| false);
        live.iter().map(|process| process.id.unique).collect()
    }

    #[test]
    fn a_line_is_followed_in_any_order_and_no_further() {
        let list = [
            process(23, 22, 230, 220),
            process(22, 21, 220, 210),
            process(21, 20, 210, 200),
            process(20, 10, 200, 100),
            // The front, another child of its, the guard and strangers.
            process(10, 5, 100, 50),
            process(11, 10, 110, 100),
            process(30, 1, 300, 50),
            process(31, 30, 310, 300),
        ];
        assert_eq!(found(&mut family(), &list), [23, 22, 21, 20]);
    }

    #[test]
    fn a_process_that_lost_its_parent_is_known_by_the_version_that_started_it() {
        let mut family = family();
        // 20 became another program, which started 21 and ended. 21 became another program too.
        family.hear(&[process(20, 10, 201, 100)]);
        assert_eq!(found(&mut family, &[process(21, 1, 215, 201)]), [21]);
        // One that names a version that nobody has seen is a stranger.
        assert_eq!(found(&mut family, &[process(22, 1, 220, 202)]), [0_u64; 0]);
    }

    #[test]
    fn what_the_kernel_tells_is_understood_in_any_order() {
        // 20 became another program, started 21 and ended. So did 21 with 22, and 22 became two programs.
        let news = [
            process(20, 10, 201, 100),
            process(21, 1, 211, 201),
            process(22, 1, 221, 211),
            process(22, 1, 222, 211),
            process(30, 1, 300, 50),
        ];
        for first in 0..news.len() {
            for is_reversed in [false, true] {
                let mut news = news;
                news.rotate_left(first);
                if is_reversed {
                    news.reverse();
                }
                let mut family = family();
                let mut new: Vec<u64> = family.hear(&news).iter().map(|id| id.unique).collect();
                new.sort_unstable();
                assert_eq!(new, [21, 22], "{news:?}");
                // Whatever 22 started, as either program.
                let list = [process(23, 1, 230, 221), process(24, 1, 240, 222)];
                assert_eq!(found(&mut family, &list), [23, 24], "{news:?}");
            }
        }
    }

    #[test]
    fn a_stranger_with_the_process_id_of_one_that_has_ended_stays_a_stranger() {
        let mut family = family();
        let mut stranger = process(90, 1, 900, 50);
        stranger.id.pid = 20;
        assert!(family.hear(&[stranger]).is_empty());
        assert_eq!(found(&mut family, &[stranger]), [0_u64; 0]);
    }

    #[test]
    fn a_new_guard_needs_only_what_the_file_says() {
        let mut first = family();
        first.hear(&[process(20, 10, 201, 100), process(21, 20, 210, 201)]);
        let mut next = Family::new(id(10), id(12));
        for member in first.members() {
            next.learn(&member);
        }
        let list = [process(22, 1, 220, 210), process(23, 1, 230, 200)];
        assert_eq!(found(&mut next, &list), [22, 23]);
    }

    #[test]
    fn one_that_has_ended_is_forgotten_after_a_few_looks() {
        let mut family = family();
        for _ in 0..=LOOKS_TO_FORGET {
            assert_eq!(family.members().len(), 1);
            assert_eq!(found(&mut family, &[]), [0_u64; 0]);
        }
        assert!(family.members().is_empty());
        // Its versions go to others in time.
        assert_eq!(found(&mut family, &[process(40, 1, 400, 200)]), [0_u64; 0]);
    }

    #[test]
    fn the_mark_is_asked_for_once_in_each_program() {
        let mut family = family();
        let mut asked = Vec::new();
        for version in [300, 300, 301, 301] {
            family.look(&[process(30, 1, version, 50)], |process| {
                asked.push(process.version);
                process.version == 301
            });
        }
        assert_eq!(asked, [300, 301]);
        assert_eq!(family.members().len(), 2);
    }
}
