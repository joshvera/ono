//! What onod's own log says about deliveries that went wrong. It never quotes a prompt:
//! only the ids in a marker, and those of an unknown one cut short.
use crate::delivery::{Entry, Receipt, Session, Slot};
use ono_harnesses::event::*;
use std::fmt;

/// Why a read of the tab does not tell whether a key may be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    Closing,
    Ended,
    /// Rex no longer has the agent's own status.
    Displaced,
    /// The status is another program's.
    Another,
    Moved,
    NoAnswer,
    /// Rex answered, but the events up to its answer have not all arrived.
    Behind,
    NoStatus,
}
impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closing => "the tab is out of sight",
            Self::Ended => "the session has ended",
            Self::Displaced => "Rex no longer has the agent's status",
            Self::Another => "the status is another program's",
            Self::Moved => "the tab has closed or moved",
            Self::NoAnswer => "Rex did not answer",
            Self::Behind => "the events did not catch up with Rex's answer",
            Self::NoStatus => "the agent has no status",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Abandoned {
    /// The check before an Enter told nothing, after this many milliseconds.
    Unchecked {
        why: Unread,
        ms: u64,
    },
    /// The check before an Enter found the agent like this.
    Busy(BusyState),
    /// An interrupted prompt may be back in the composer.
    Held,
    /// No hook came after the last Enter.
    Unanswered,
    AnotherPrompt,
    /// The prompt has the attempt's marker, but something else comes first.
    MarkerNotFirst,
    OutOfSight,
    LostRex,
    Restarted,
    Ended,
}
impl fmt::Display for Abandoned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unchecked { why, ms } => {
                return write!(f, "the check before Enter failed after {ms} ms: {why}");
            }
            Self::Busy(state) => {
                return write!(f, "the check before Enter found the agent {state:?}");
            }
            Self::Held => "an interrupted prompt may be in the composer",
            Self::Unanswered => "no prompt hook came in time after the last Enter",
            Self::AnotherPrompt => "a prompt without its marker was submitted",
            Self::MarkerNotFirst => "a prompt was submitted with other text before its marker",
            Self::OutOfSight => "the tab went out of sight",
            Self::LostRex => "the connection to Rex was lost",
            Self::Restarted => "onod restarted",
            Self::Ended => "the session ended",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ignored {
    /// The attempt had been abandoned already.
    Late,
    Repeated,
    /// Of the attempt in progress, which only a marker at the very start confirms.
    NotFirst,
    Unknown,
    Unreadable,
}
impl fmt::Display for Ignored {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Late => "the attempt was abandoned before",
            Self::Repeated => "the attempt was confirmed before",
            Self::NotFirst => "the prompt does not start with it",
            Self::Unknown => "this session has no such attempt",
            Self::Unreadable => "it cannot be read",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    Abandoned {
        key: Unresolved,
        enters: u8,
        why: Abandoned,
    },
    /// A prompt had this marker, and it changed nothing.
    Ignored {
        session: String,
        attempt: Option<String>,
        /// Not known of an attempt from before a restart.
        enters: Option<u8>,
        why: Ignored,
    },
}
impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Abandoned { key, enters, why } => {
                let Unresolved {
                    session, attempt, ..
                } = key;
                write!(
                    f,
                    "session {session}: abandoned attempt {attempt} (Enters: {enters}): {why}"
                )
            }
            Self::Ignored {
                session,
                attempt,
                enters,
                why,
            } => {
                let attempt = attempt.as_deref().unwrap_or("unknown");
                let enters = enters.map_or("unknown".into(), |n| n.to_string());
                write!(
                    f,
                    "session {session}: ignored the marker of attempt {attempt} (Enters: {enters}): {why}"
                )
            }
        }
    }
}

/// The message and attempt of each marker in a prompt, and where it starts.
fn markers(prompt: &str) -> impl Iterator<Item = (usize, String, String)> {
    const START: &str = "[ono ";
    prompt.match_indices(START).filter_map(|(at, _)| {
        let rest = &prompt[at + START.len()..];
        let mut ids = serde_json::Deserializer::from_str(rest).into_iter::<(String, String)>();
        let (message, attempt) = ids.next()?.ok()?;
        rest[ids.byte_offset()..]
            .starts_with(']')
            .then_some((at, message, attempt))
    })
}

/// It comes from a prompt, so it could be anything.
fn printable(id: &str) -> String {
    id.chars().filter(|c| !c.is_control()).take(64).collect()
}

impl Session {
    pub(super) fn has_marker_in(&self, prompt: &str) -> bool {
        let Slot::Typing { key, .. } = &self.slot else {
            return false;
        };
        markers(prompt)
            .any(|(_, message, attempt)| message == key.message && attempt == key.attempt)
    }

    /// The markers in a prompt that change nothing. `told` leaves out the attempt in
    /// progress, because this prompt confirms or abandons it. A marker further in that this
    /// session does not know is only quoted.
    pub(super) fn ignored(&self, prompt: &str, told: bool) -> Vec<Note> {
        let note = |attempt, enters, why| Note::Ignored {
            session: self.id.clone(),
            attempt,
            enters,
            why,
        };
        let mut notes = vec![];
        let mut readable = false;
        for (at, message, attempt) in markers(prompt) {
            readable |= at == 0;
            let entry = self
                .receipts
                .iter()
                .find(|r| r.key.message == message && r.key.attempt == attempt);
            let found = match (entry, &self.slot) {
                (
                    Some(Entry { key, .. }),
                    Slot::Typing {
                        key: typing,
                        enters,
                        ..
                    },
                ) if key == typing => {
                    if told {
                        continue;
                    }
                    note(Some(attempt), Some(*enters), Ignored::NotFirst)
                }
                (Some(entry), _) => {
                    let why = match entry.result {
                        Receipt::Taken | Receipt::Confirmed { .. } => Ignored::Repeated,
                        Receipt::Abandoned | Receipt::Typed => Ignored::Late,
                    };
                    note(Some(attempt), entry.enters, why)
                }
                (None, _) if at == 0 => note(Some(printable(&attempt)), None, Ignored::Unknown),
                (None, _) => continue,
            };
            if !notes.contains(&found) {
                notes.push(found);
            }
        }
        if prompt.starts_with("[ono ") && !readable {
            notes.push(note(None, None, Ignored::Unreadable));
        }
        notes
    }
}
