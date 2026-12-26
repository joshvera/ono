//! What onod's own log says about deliveries that went wrong. It never quotes a prompt:
//! only the attempt that a marker names. An unknown one is cut short, or has only its tag.
use crate::delivery::{
    Session, Unrest,
    marker::{is_closed, openings, starts_with_one},
};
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
    /// An interrupted prompt may be back in the composer.
    Held,
    /// No hook came after the last Enter.
    Unanswered,
    AnotherPrompt,
    /// The composer was empty before the second Enter, and still no prompt hook came.
    Gone,
    /// The composer shows something else before the second Enter.
    Changed,
    /// The agent turned out to have an earlier attempt at the same message.
    EarlierTaken,
    OutOfSight,
    LostRex,
    Restarted,
    /// Another account did, while the text was still in the composer.
    Adopted,
    Ended,
}
impl fmt::Display for Abandoned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unchecked { why, ms } => {
                return write!(f, "the check before Enter failed after {ms} ms: {why}");
            }
            Self::Held => "an interrupted prompt may be in the composer",
            Self::Unanswered => "no prompt hook came in time after the last Enter",
            Self::AnotherPrompt => "a prompt without it was submitted",
            Self::Gone => "it left the composer, but no prompt hook came in time",
            Self::Changed => "the composer no longer shows it as it was pasted",
            Self::EarlierTaken => "the agent has the message from an earlier attempt",
            Self::OutOfSight => "the tab went out of sight",
            Self::LostRex => "the connection to Rex was lost",
            Self::Restarted => "onod restarted",
            Self::Adopted => "another account has adopted the agent",
            Self::Ended => "the session ended",
        })
    }
}

/// Why nothing was typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    Ended,
    /// `ono restart` is about to close the tab.
    Restarting,
    Busy(BusyState),
    /// The look at the tab before the paste told nothing.
    Unread(Unread),
    /// The same of the composer, which counts as one that is not empty.
    Unseen,
    /// A turn may have taken an earlier attempt since the person decided to send it again.
    Outrun,
}
impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ended => f.write_str("the session has ended"),
            Self::Restarting => f.write_str("the tab is about to be restarted"),
            Self::Busy(state) => Unrest::Busy(*state).fmt(f),
            Self::Unread(why) => why.fmt(f),
            Self::Unseen => f.write_str("Rex did not show the composer"),
            Self::Outrun => f.write_str("a turn may have taken an earlier attempt"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ignored {
    Repeated,
    /// Without its closing marker it is only quoted.
    Quoted,
    /// The session had ended, or the agent wrote the prompt itself.
    NotSent,
    Unknown,
    Unreadable,
}
impl fmt::Display for Ignored {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Repeated => "the attempt was confirmed before",
            Self::Quoted => "the end of the text is missing",
            Self::NotSent => "nobody sent the prompt to this agent",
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
    /// The prompt of an attempt that had been abandoned. It counts all the same.
    Late { key: Unresolved },
    /// Nothing of this attempt was typed. The worker may send it again.
    Refused { key: Unresolved, why: Refused },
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
            Self::Late { key } => write!(
                f,
                "session {}: abandoned attempt {} was taken after all",
                key.session, key.attempt
            ),
            Self::Refused { key, why } => write!(
                f,
                "session {}: refused attempt {}: {why}",
                key.session, key.attempt
            ),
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

/// It comes from a prompt, so it could be anything.
fn printable(id: &str) -> String {
    id.chars().filter(|c| !c.is_control()).take(64).collect()
}

impl Session {
    /// The markers in a prompt that change nothing, next to the `credited` ones. One further
    /// in that this session does not know is only quoted.
    pub(super) fn ignored(&self, prompt: &str, credited: &[Unresolved]) -> Vec<Note> {
        let note = |attempt, enters, why| Note::Ignored {
            session: self.id.clone(),
            attempt,
            enters,
            why,
        };
        let mut notes = vec![];
        let mut readable = false;
        for marker in openings(prompt) {
            let first = marker.at == 0;
            readable |= first;
            if credited.iter().any(|key| marker.names(key)) {
                continue;
            }
            let known = self.receipts.iter().find(|r| marker.names(&r.key));
            let found = match known {
                Some(entry) if entry.typed => {
                    let why = if !is_closed(prompt, &marker) {
                        Ignored::Quoted
                    } else if entry.result.is_taken() {
                        Ignored::Repeated
                    } else {
                        Ignored::NotSent
                    };
                    note(Some(entry.key.attempt.clone()), entry.enters, why)
                }
                _ if first => {
                    let attempt = printable(&marker.unknown_attempt());
                    note(Some(attempt), None, Ignored::Unknown)
                }
                _ => continue,
            };
            if !notes.contains(&found) {
                notes.push(found);
            }
        }
        if starts_with_one(prompt) && !readable {
            notes.push(note(None, None, Ignored::Unreadable));
        }
        notes
    }
}
