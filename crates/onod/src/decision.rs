//! What a person decides about a prompt that nobody could confirm, and the proof of it.
//!
//! An agent can run `ono settle` too. So onod passes a decision on only if it is in a file
//! that only an administrator can write (RFD 0001, section 6). It names one attempt, and an
//! attempt is decided about once. So the file is good for nothing else, and nothing has to
//! remove it.
use crate::admin::AdminFile;
use ono_harnesses::event::{Settle, SettleAction, Unresolved};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub message: String,
    pub session: String,
    pub attempt: String,
    pub action: SettleAction,
    /// The last event of the session that the person was shown. onod does not type the prompt
    /// again if a turn has run since.
    pub seen: u32,
}
impl Decision {
    pub fn new(prompt: &Undecided, action: SettleAction) -> Self {
        let Unresolved {
            message,
            session,
            attempt,
        } = prompt.key.clone();
        Self {
            message,
            session,
            attempt,
            action,
            seen: prompt.seen,
        }
    }

    pub fn settle(&self) -> Settle {
        Settle {
            message: self.message.clone(),
            session: self.session.clone(),
            attempt: self.attempt.clone(),
            action: self.action,
        }
    }
}

/// Which sessions a person has approved a restart of (RFD 0010). It starts one restart: onod
/// writes its ID down and does not take it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartApproval {
    pub id: String,
    pub sessions: Vec<String>,
    /// Unix time in milliseconds, after which it starts nothing.
    pub until: u64,
    /// How long each may take to be at rest, in seconds.
    pub wait_s: u64,
}

/// Longer than that, deliveries are not held back.
pub const MAX_WAIT_S: u64 = 3600;

/// How long after `ono restart` asks an approval can start the restart.
pub const RESTART_WITHIN_MS: u64 = 120_000;

/// Where the approved restart is.
#[derive(Debug, Clone)]
pub struct Restarts(AdminFile);
impl Restarts {
    pub fn of_this_machine() -> Self {
        Self(AdminFile::of_this_machine(".restart"))
    }

    pub fn at(file: PathBuf, owner: u32) -> Self {
        Self(AdminFile::at(file, owner))
    }

    pub fn file(&self) -> &Path {
        self.0.path()
    }

    /// What an administrator has last approved, if it can still start a restart.
    pub fn current(&self, now: u64) -> Option<RestartApproval> {
        let found: RestartApproval = self.0.read().ok()?;
        let is_current = now < found.until && found.until <= now.saturating_add(RESTART_WITHIN_MS);
        is_current.then_some(found)
    }
}

/// Where the approved decision is. There is one at a time.
#[derive(Debug, Clone)]
pub struct Decisions(AdminFile);
impl Decisions {
    pub fn of_this_machine() -> Self {
        Self(AdminFile::of_this_machine(".settle"))
    }

    pub fn at(file: PathBuf, owner: u32) -> Self {
        Self(AdminFile::at(file, owner))
    }

    pub fn file(&self) -> &Path {
        self.0.path()
    }

    /// With what the person was shown then, which can be older than what `ono` shows now.
    pub fn approved(&self, settle: &Settle) -> Option<Decision> {
        let found: Decision = self.0.read().ok()?;
        (found.settle() == *settle).then_some(found)
    }
}

/// A prompt that waits for such a decision, as the worker describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Undecided {
    pub key: Unresolved,
    pub text: String,
    pub from: Source,
    /// Unix time in milliseconds.
    pub started_at: u64,
    pub seen: u32,
    /// So the agent may have got it.
    pub has_turn_since: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    Prompt,
    Timer {
        name: String,
    },
    Signal {
        worker: String,
    },
    Wake {
        workers: Vec<String>,
    },
    /// From a newer worker.
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, Permissions},
        os::unix::fs::{MetadataExt, PermissionsExt},
    };

    fn decision() -> Decision {
        Decision {
            message: "m".into(),
            session: "s".into(),
            attempt: "a".into(),
            action: SettleAction::Read,
            seen: 7,
        }
    }

    #[test]
    fn an_approval_is_for_one_attempt_and_one_answer_and_only_from_an_administrator() {
        let dir = std::env::temp_dir().join(format!("onod-decision-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let me = fs::metadata(&dir).unwrap().uid();
        let file = dir.join("settle.json");
        let mine = Decisions::at(file.clone(), me);
        let approved = decision();
        assert_eq!(mine.approved(&approved.settle()), None);
        fs::write(&file, serde_json::to_vec(&approved).unwrap()).unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o644)).unwrap();
        assert_eq!(mine.approved(&approved.settle()), Some(approved.clone()));

        let other = |change: fn(&mut Settle)| {
            let mut settle = decision().settle();
            change(&mut settle);
            settle
        };
        for settle in [
            other(|s| s.action = SettleAction::Resend),
            other(|s| s.action = SettleAction::Release),
            other(|s| s.attempt = "b".into()),
            other(|s| s.session = "t".into()),
            other(|s| s.message = "n".into()),
        ] {
            assert_eq!(mine.approved(&settle), None, "{settle:?}");
        }

        // What the user's own programs can write proves nothing.
        let theirs = Decisions::at(file.clone(), me + 1);
        assert_eq!(theirs.approved(&approved.settle()), None);
        fs::set_permissions(&file, Permissions::from_mode(0o666)).unwrap();
        assert_eq!(mine.approved(&approved.settle()), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_prompt_is_read_as_the_worker_sends_it_also_from_a_newer_one() {
        let read = |from: &str| {
            let text = format!(
                r#"{{"key":{{"message":"m","session":"s","attempt":"a"}},"agentId":"mac:s","startedAt":5,
                "seen":7,"hasTurnSince":true,"message":"m","text":"go","createdAt":4,"from":{from}}}"#
            );
            serde_json::from_str::<Undecided>(&text).unwrap()
        };
        let timer = read(r#"{"type":"timer","name":"check"}"#);
        assert_eq!((timer.started_at, timer.has_turn_since), (5, true));
        let name = "check".into();
        assert_eq!(timer.from, Source::Timer { name });
        assert_eq!(Decision::new(&timer, SettleAction::Read), decision());
        assert_eq!(read(r#"{"type":"prompt"}"#).from, Source::Prompt);
        assert_eq!(read(r#"{"type":"later","x":1}"#).from, Source::Unknown);
    }
}
