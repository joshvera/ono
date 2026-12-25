//! `onod::names` for `drive/rename.mjs`, which has Rex, the person and `ono-worker`. A line
//! of JSON asks for each call, and the answer is what is on file afterwards.
use ono_rex::{LabelError, WindowLabel};
use onod::names::{Era, Label, Names, Now, Stored, Write};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead};

const MINUTE: u64 = 60_000;

#[derive(Deserialize)]
struct At {
    session: String,
    window: String,
    label: Label,
    revision: u64,
}
impl From<At> for WindowLabel {
    fn from(at: At) -> Self {
        Self {
            session: at.session,
            window: at.window,
            label: at.label,
            revision: at.revision,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Opened { label: Label },
    Adopted { agreed: Label, early: Option<Named> },
    Found { at: At },
    Moved { at: At },
    Labeled { at: At },
    Write,
    Answered { revision: u64 },
    Refused,
    RestartedWithoutRex,
    FiveMinutesPass,
    Told { label: Label, taken: u32 },
}
/// A label can be null, which is not the same as none.
#[derive(Deserialize)]
struct Named {
    label: Label,
}

#[derive(Serialize)]
struct Answer<'a> {
    stored: &'a Stored,
    /// The labels that can still come late.
    lost: Vec<&'a Label>,
    untaken: Option<(u32, &'a Label)>,
    write: Option<Asked>,
    /// What `onod` tells the worker at once, with the counts.
    renames: Vec<(u32, Label)>,
}
#[derive(Serialize)]
struct Asked {
    session: String,
    window: String,
    label: Label,
}
impl From<Write> for Asked {
    fn from(write: Write) -> Self {
        Self {
            session: write.session,
            window: write.window,
            label: write.label,
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let era = Era {
        instance: "rex".into(),
        boot: "boot".into(),
    };
    let mut awake_ms = MINUTE;
    let mut names = Names::default();
    for line in io::stdin().lock().lines() {
        let now = Now {
            awake_ms,
            era: &era,
        };
        let mut write = None;
        match serde_json::from_str(&line?)? {
            Request::Opened { label } => names = Names::opened(label, false),
            Request::Adopted { agreed, early } => {
                names = Names::adopted(agreed, early.map(|named| named.label));
            }
            Request::Found { at } => names.found(Some(at.into()), false, now),
            Request::Moved { at } => {
                names.moved();
                names.found(Some(at.into()), false, now);
            }
            Request::Labeled { at } => names.labeled(&at.into(), now),
            Request::Write => write = names.write(&era).map(Into::into),
            Request::Answered { revision } => names.answered(Ok(revision), now),
            Request::Refused => {
                let gone = io::ErrorKind::NotFound.into();
                names.answered(Err(LabelError::Refused(gone)), now);
            }
            // All that is left of it is on file.
            Request::RestartedWithoutRex => {
                names = serde_json::from_slice(&serde_json::to_vec(&names)?)?;
                names.gap(awake_ms);
            }
            Request::FiveMinutesPass => awake_ms += 5 * MINUTE,
            Request::Told { label, taken } => names.told(label, taken),
        }
        let renames = names.take_news();
        let stored = names.stored();
        let can_come = stored.lost_labels.iter().filter(|l| awake_ms < l.until_ms);
        let answer = Answer {
            stored,
            lost: can_come.map(|lost| &lost.label).collect(),
            untaken: names.untaken(),
            write,
            renames,
        };
        println!("{}", serde_json::to_string(&answer)?);
    }
    Ok(())
}
