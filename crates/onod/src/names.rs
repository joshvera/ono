//! One name for an agent and its tab (RFD 0003, sections 2 and 3). Everything about
//! whose label it is gets decided here, from what Rex and the worker say.
//! `drive/names.spock` drives it.
use ono_rex::{LabelError, WindowLabel, is_label};
use serde::{Deserialize, Serialize};
use std::{io, mem};

/// None is no name. Rex shows a default of its own then.
pub type Label = Option<String>;

/// How long Rex may still carry out a request whose connection is gone, as for an
/// open (RFD 0001).
const LATE_MS: u64 = 4 * 60 * 1000;

/// What onod has learned of a session whose file has no names yet, because an older
/// onod wrote it. Before it is `Known` nothing is written or reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    #[default]
    Nothing,
    /// The first read of the tab. Its label is no rename.
    Read,
    /// The worker's name, with the count of renames that it has taken.
    Told,
    /// Both, but the tab may have been renamed since that read.
    ToldAfterRead,
    Known,
}

/// Whether the window shows this agent's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Holds {
    #[default]
    Yes,
    /// It had a name when the agent came. Both keep theirs until either is renamed.
    NotYet,
    /// It is another agent's, which was there first.
    Guest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub id: String,
    /// Revisions count within this Rex session only.
    pub session: String,
}

/// Which Rex server and which boot of the machine a request belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Era {
    pub instance: String,
    pub boot: String,
}

/// Written down before Rex is asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Writing {
    pub label: Label,
    pub era: Era,
}

/// A label that was asked for without an answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lost {
    pub label: Label,
    pub era: Era,
    /// On the clock that stands still while the machine sleeps.
    pub until_ms: u64,
}

/// What is in the session file.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Stored {
    pub stage: Stage,
    /// The last label that was written, read or reported.
    pub agreed: Label,
    /// What the worker wants.
    pub wanted: Label,
    /// How many renames have been reported, and whether the last has no answer yet.
    pub renames: u32,
    pub untaken: bool,
    pub lost_labels: Vec<Lost>,
    pub window: Option<Window>,
    pub holds: Holds,
    pub writing: Option<Writing>,
    /// Rex takes no such label. It is not asked again for this one.
    pub bad: Option<Label>,
}

/// Whether `Stored::window` is where the tab is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Sight {
    /// It has to be read.
    #[default]
    Unread,
    Read,
    /// The tab is in no window. Rex tells when it is back.
    Nowhere,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(from = "Stored", into = "Stored")]
pub struct Names {
    stored: Stored,
    sight: Sight,
    /// Everything up to this revision is known.
    seen: u64,
    /// Rex has refused a write. The next read says why.
    waits: bool,
    /// Labels that wait for an answer or a read.
    held: Vec<WindowLabel>,
}
impl From<Stored> for Names {
    fn from(stored: Stored) -> Self {
        Self {
            stored,
            ..Self::default()
        }
    }
}
impl From<Names> for Stored {
    fn from(names: Names) -> Self {
        names.stored
    }
}

/// A label to set, which is in the session file by now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub session: String,
    pub window: String,
    pub label: Label,
}

/// The moment at which something is decided, on the awake clock.
#[derive(Debug, Clone, Copy)]
pub struct Now<'a> {
    pub awake_ms: u64,
    pub era: &'a Era,
}

/// What a new tab is called.
pub fn for_rex(label: &Label) -> Option<&str> {
    label.as_deref().filter(|label| is_label(label))
}

impl Names {
    /// Of an agent whose tab opens with this label. A split has no window of its own.
    /// Nor has it a label that Rex does not take, see `for_rex`.
    pub fn opened(label: Label, split: bool) -> Self {
        let sent = for_rex(&label).map(str::to_owned);
        let bad = (sent != label).then(|| label.clone());
        Self::from(Stored {
            stage: Stage::Known,
            agreed: sent,
            wanted: label,
            bad,
            holds: if split { Holds::Guest } else { Holds::Yes },
            ..Stored::default()
        })
    }

    /// Of an agent that a person started, from its adoption on. `agreed` is the label that
    /// it was adopted with, and `early` what the worker has called it since. If the tab
    /// has another label by now, a person has renamed it.
    pub fn adopted(agreed: Label, early: Option<Label>) -> Self {
        Self::from(Stored {
            stage: Stage::Known,
            wanted: early.unwrap_or_else(|| agreed.clone()),
            agreed,
            ..Stored::default()
        })
    }

    /// What has to be on disk.
    pub fn stored(&self) -> &Stored {
        &self.stored
    }

    pub fn window(&self) -> Option<&str> {
        self.stored.window.as_ref().map(|w| w.id.as_str())
    }

    /// Whether the tab is in that window, as far as is known. It keeps the last one it
    /// was in while it is in none.
    pub fn is_here(&self) -> bool {
        self.sight != Sight::Nowhere
    }

    /// Whether another agent was in the window first.
    pub fn is_guest(&self) -> bool {
        self.stored.holds == Holds::Guest
    }

    /// The last rename that the worker has not taken, with its count. It has the
    /// label of then, since the tab may be in another window by now.
    pub fn untaken(&self) -> Option<(u32, &Label)> {
        let Stored {
            renames, wanted, ..
        } = &self.stored;
        self.stored.untaken.then_some((*renames, wanted))
    }

    // ─── Rex ─────────────────────────────────────────────────────────────────

    /// The connection to Rex is gone, or onod has started.
    pub fn gap(&mut self, awake_ms: u64) {
        self.sight = Sight::Unread;
        self.waits = false;
        self.held.clear();
        if let Some(Writing { label, era }) = self.stored.writing.take() {
            let until_ms = awake_ms + LATE_MS;
            self.stored.lost_labels.push(Lost {
                label,
                era,
                until_ms,
            });
        }
    }

    /// Drops the requests that Rex cannot get to any more.
    fn expire(&mut self, now: Now<'_>) {
        let late = |lost: &Lost| lost.era == *now.era && now.awake_ms < lost.until_ms;
        self.stored.lost_labels.retain(late);
    }

    /// The tab may be in another window.
    pub fn moved(&mut self) {
        self.sight = Sight::Unread;
    }

    /// The tab is in no window, and its last one is another agent's now.
    pub fn lose_window(&mut self) {
        self.stored.holds = Holds::Guest;
    }

    /// Not while a write has no answer: that read could be older or newer.
    pub fn wants_read(&self) -> bool {
        self.sight == Sight::Unread && self.stored.writing.is_none()
    }

    /// Where the tab is. `taken` says that another agent was in that window first.
    pub fn found(&mut self, at: Option<WindowLabel>, taken: bool, now: Now<'_>) {
        let Some(at) = at else {
            self.sight = Sight::Nowhere;
            return;
        };
        self.expire(now);
        self.sight = Sight::Read;
        self.waits = false;
        self.seen = at.revision;
        match self.stored.stage {
            // The first name makes up for whatever has changed since the first read.
            Stage::Read => return,
            Stage::Nothing | Stage::Told => {
                self.stored.agreed = at.label.clone();
                self.stored.holds = if taken { Holds::Guest } else { Holds::Yes };
                self.place(&at);
            }
            Stage::ToldAfterRead | Stage::Known => self.compare(at, taken),
        }
        match self.stored.stage {
            Stage::Nothing => self.stored.stage = Stage::Read,
            Stage::Told | Stage::ToldAfterRead => {
                self.stored.stage = Stage::Known;
                self.first_name();
            }
            Stage::Read | Stage::Known => {}
        }
        self.catch_up();
    }

    fn place(&mut self, at: &WindowLabel) {
        self.stored.window = Some(Window {
            id: at.window.clone(),
            session: at.session.clone(),
        });
    }

    fn compare(&mut self, at: WindowLabel, taken: bool) {
        let was_guest = self.is_guest();
        let is_same = match self.window() {
            Some(window) => window == at.window,
            // The first read of a tab that has just opened.
            None => !was_guest,
        };
        self.place(&at);
        if is_same && was_guest == taken {
            self.look(at.label);
            return;
        }
        // A window that nobody has named takes the agent's name. One with a name keeps
        // it until somebody gives a new one on either side.
        self.stored.holds = match &at.label {
            _ if taken => Holds::Guest,
            None => Holds::Yes,
            Some(_) => Holds::NotYet,
        };
        self.stored.agreed = at.label;
    }

    /// A label that is not from an answer of our own.
    fn look(&mut self, label: Label) {
        if label == self.stored.agreed {
            return;
        }
        let ours = self.stored.lost_labels.iter().any(|l| l.label == label);
        if ours || self.is_guest() {
            self.stored.agreed = label;
        } else {
            self.report(label);
        }
    }

    fn report(&mut self, label: Label) {
        self.stored.agreed = label.clone();
        self.stored.wanted = label;
        self.stored.renames += 1;
        self.stored.untaken = true;
        self.stored.holds = Holds::Yes;
    }

    /// The first name and the first read are both there. An agent without a name gets
    /// that of its tab.
    fn first_name(&mut self) {
        let Stored { wanted, agreed, .. } = &self.stored;
        let is_named_by_tab = wanted.is_none() && agreed.is_some();
        if is_named_by_tab && !self.stored.untaken && !self.is_guest() {
            self.report(self.stored.agreed.clone());
        }
    }

    /// Somebody has given a window a label.
    pub fn labeled(&mut self, at: &WindowLabel, now: Now<'_>) {
        // A tab that comes back is read.
        if self.sight == Sight::Nowhere {
            return;
        }
        self.expire(now);
        let Some(window) = &self.stored.window else {
            // The first read may have been before that.
            self.hold(at);
            return;
        };
        if window.id != at.window && self.sight == Sight::Read {
            return;
        }
        let is_settled = self.stored.stage == Stage::Known && self.stored.writing.is_none();
        if self.sight == Sight::Read && is_settled {
            self.hear(at.clone());
        } else {
            self.hold(at);
        }
    }

    fn hold(&mut self, at: &WindowLabel) {
        // Before that there is a read to come, which has all but the last at least.
        if self.stored.stage != Stage::Known {
            self.held.retain(|held| held.window != at.window);
        }
        self.held.push(at.clone());
    }

    fn hear(&mut self, at: WindowLabel) {
        let here = Window {
            id: at.window,
            session: at.session,
        };
        // In another session the count is another one, and the read after a move has it.
        if self.stored.window.as_ref() == Some(&here) && at.revision > self.seen {
            self.seen = at.revision;
            self.look(at.label);
        }
    }

    /// Takes in the labels that have waited, unless there is more to wait for.
    fn catch_up(&mut self) {
        if self.stored.stage == Stage::Known && self.sight == Sight::Read {
            for at in mem::take(&mut self.held) {
                self.hear(at);
            }
        }
    }

    pub fn wants_write(&self) -> bool {
        let Stored { wanted, agreed, .. } = &self.stored;
        let may_write = self.stored.stage == Stage::Known
            && self.sight == Sight::Read
            && self.stored.holds == Holds::Yes
            && self.stored.writing.is_none()
            && !self.stored.untaken
            && !self.waits;
        may_write && wanted != agreed && !self.is_bad()
    }

    /// The label to set now, if any. Store it, then ask Rex.
    pub fn write(&mut self, era: &Era) -> Option<Write> {
        if !self.wants_write() {
            return None;
        }
        let Window { id, session } = self.stored.window.clone()?;
        let label = self.stored.wanted.clone();
        if label.as_deref().is_some_and(|label| !is_label(label)) {
            self.stored.bad = Some(label);
            return None;
        }
        self.stored.writing = Some(Writing {
            label: label.clone(),
            era: era.clone(),
        });
        Some(Write {
            session,
            window: id,
            label,
        })
    }

    /// Whether Rex takes no such label as the one that is wanted.
    pub fn is_bad(&self) -> bool {
        self.stored.bad.as_ref() == Some(&self.stored.wanted)
    }

    /// Rex's answer to the write. The labels that came meanwhile are older than its
    /// revision, or somebody else's.
    pub fn answered(&mut self, answer: Result<u64, LabelError<io::Error>>, now: Now<'_>) {
        // The end of the connection follows, and with it `gap`.
        if matches!(answer, Err(LabelError::Unanswered(_))) {
            return;
        }
        let Some(Writing { label, .. }) = self.stored.writing.take() else {
            return;
        };
        match answer {
            Ok(revision) => {
                self.stored.agreed = label;
                self.seen = revision;
            }
            Err(LabelError::BadLabel(_)) => self.stored.bad = Some(label),
            Err(_) => self.waits = true,
        }
        self.expire(now);
        self.catch_up();
    }

    // ─── The worker ──────────────────────────────────────────────────────────

    /// What the worker calls the agent, and how many renames it has taken.
    pub fn told(&mut self, label: Label, taken: u32) {
        // One that a rename has overtaken. Its answer is still on the way.
        if taken < self.stored.renames {
            return;
        }
        let is_new = label != self.stored.wanted;
        self.stored.wanted = label;
        self.stored.renames = taken;
        self.stored.untaken = false;
        match self.stored.stage {
            Stage::Nothing => self.stored.stage = Stage::Told,
            Stage::Read => {
                self.stored.stage = Stage::ToldAfterRead;
                self.sight = Sight::Unread;
            }
            Stage::Told | Stage::ToldAfterRead => {}
            Stage::Known if is_new => {
                self.stored.bad = None;
                if self.stored.holds == Holds::NotYet {
                    self.stored.holds = Holds::Yes;
                }
            }
            Stage::Known => {}
        }
    }
}

/// What the tab of an agent is called that nobody has adopted. It is read and never
/// written, and not on file.
#[derive(Debug, Default)]
pub struct Seen {
    at: Option<WindowLabel>,
    /// Whether `at` is from a read, which can say that the tab is in no window.
    known: bool,
    fresh: bool,
    /// A label came during the read, perhaps this tab's.
    again: bool,
}
impl Seen {
    pub fn wants_read(&self) -> bool {
        !self.fresh
    }

    /// The tab may be in another window, or the connection to Rex is gone.
    pub fn moved(&mut self) {
        self.fresh = false;
    }

    pub fn found(&mut self, at: Option<WindowLabel>) {
        self.fresh = !mem::take(&mut self.again);
        self.known = true;
        self.at = at.or(self.at.take());
    }

    pub fn labeled(&mut self, label: &WindowLabel) {
        if !self.fresh {
            self.again = true;
            return;
        }
        if let Some(at) = &mut self.at
            && (&at.window, &at.session) == (&label.window, &label.session)
            && label.revision > at.revision
        {
            *at = label.clone();
        }
    }

    /// None before the first read.
    pub fn label(&self) -> Option<Label> {
        self.known.then(|| self.at.as_ref()?.label.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn era(instance: &str, boot: &str) -> Era {
        Era {
            instance: instance.into(),
            boot: boot.into(),
        }
    }

    fn at(label: Option<&str>, revision: u64) -> WindowLabel {
        WindowLabel {
            session: "session".into(),
            window: "window".into(),
            label: label.map(str::to_owned),
            revision,
        }
    }

    /// What onod knows after a restart.
    fn restarted(names: &Names, awake_ms: u64) -> Names {
        let mut names: Names = serde_json::from_slice(&serde_json::to_vec(names).unwrap()).unwrap();
        names.gap(awake_ms);
        names
    }

    /// An agent called `Old`, whose tab is asked to be `Asked` without an answer.
    fn asked(era: &Era) -> Names {
        let mut names = Names::opened(Some("Old".into()), false);
        let now = Now { awake_ms: 0, era };
        names.found(Some(at(Some("Old"), 1)), false, now);
        names.told(Some("Asked".into()), 0);
        assert!(names.write(era).is_some());
        names
    }

    /// Too quick for a real Rex: another agent's pane is moved to a tab that has just
    /// opened, and is read there before it.
    #[test]
    fn a_window_that_another_agent_has_by_the_first_read_gets_no_second_owner() {
        let mut names = Names::opened(Some("Old".into()), false);
        let era = era("rex", "boot");
        let now = Now {
            awake_ms: 0,
            era: &era,
        };
        names.found(Some(at(Some("Old"), 1)), true, now);
        assert!(names.is_guest());
        names.told(Some("New".into()), 0);
        assert!(!names.wants_write());
        names.labeled(&at(Some("Renamed"), 2), now);
        assert_eq!(names.untaken(), None);
    }

    /// Nobody can ask Rex to be late, so the clock and the machine are made up here.
    #[test]
    fn a_lost_write_can_come_late_for_four_minutes_from_the_same_rex_and_boot() {
        let first = era("rex", "boot");
        for (instance, boot, wait_ms, is_ours) in [
            ("rex", "boot", LATE_MS - 1, true),
            ("rex", "boot", LATE_MS, false),
            ("another", "boot", 1, false),
            ("rex", "another", 1, false),
        ] {
            let what = format!("{instance}, {boot}, {wait_ms}");
            let lost_at = 1000;
            let mut names = restarted(&asked(&first), lost_at);
            // Once more does not make it any longer.
            names = restarted(&names, lost_at + 1);
            let era = era(instance, boot);
            let now = Now {
                awake_ms: lost_at + wait_ms,
                era: &era,
            };
            names.found(Some(at(Some("Asked"), 9)), false, now);
            assert_eq!(names.untaken().is_none(), is_ours, "{what}");
            // The same as an event, after a read that found the old label.
            let mut names = restarted(&asked(&first), lost_at);
            names.found(
                Some(at(Some("Old"), 1)),
                false,
                Now {
                    awake_ms: lost_at,
                    era: &era,
                },
            );
            names.told(Some("Old".into()), 0);
            names.labeled(&at(Some("Asked"), 9), now);
            assert_eq!(names.untaken().is_none(), is_ours, "{what}");
        }
    }

    #[test]
    fn a_refused_write_waits_for_the_next_read_and_nothing_else() {
        let era = era("rex", "boot");
        let now = Now {
            awake_ms: 0,
            era: &era,
        };
        let mut names = asked(&era);
        let gone = io::ErrorKind::NotFound.into();
        names.answered(Err(LabelError::Refused(gone)), now);
        assert_eq!(names.write(&era), None);
        names.labeled(&at(Some("Old"), 5), now);
        assert_eq!(names.write(&era), None);
        names.moved();
        assert!(names.wants_read());
        names.found(Some(at(Some("Old"), 6)), false, now);
        let write = names.write(&era).unwrap();
        assert_eq!(write.label.as_deref(), Some("Asked"));
    }
}
