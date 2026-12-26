//! One serialized event loop per tab. Deadlines use awake milliseconds.
//! The worker owns prompt text. Only identity and the pasted assignment survive.
mod background;
mod cause;
mod held;
mod input;
mod marker;
mod note;
mod parts;
mod rest;
mod status;

pub use background::Moved;
pub use note::{Abandoned, Ignored, Note, Refused, Unread};
pub use parts::{FileId, Part, Sighting, Source};
pub use rest::Unrest;

use crate::{
    log::Log,
    names::{Label, Names},
    process::ProcessIdentity,
};
use ono_harnesses::{Doubt, Moment, Observation, event::*, has_stopped, rests};
use ono_harnesses::{Screen, Typed};
use ono_rex::{
    Change, RecordId, Records, Removal, Report, Reporter, Reporters, Status, TabId, TabRead,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io,
    path::{Path, PathBuf},
};

pub trait Clock {
    fn awake_ms(&self) -> u64;
    fn unix_ms(&self) -> u64;
}
/// The connection owner routes batches in order, including empty batches, and
/// advances processed_seq only after completing every change in each batch.
/// Return None on timeout or a broken stream. Never use a cached read.
pub trait Tab {
    fn read(&mut self, deadline_ms: u64) -> Option<TabRead>;
    fn pending(&mut self, _deadline_ms: u64) -> Option<Change> {
        None
    }
    fn processed_seq(&self) -> u64;
    /// The screen as it is now, with its styles and the cursor. None if there is no answer.
    fn screen(&mut self, deadline_ms: u64) -> Option<Screen>;
    /// The text and an Enter in one write.
    fn send(&mut self, text: &str);
    fn enter(&mut self);
    /// Keys that only delete, in one write.
    fn delete_text(&mut self);
    fn escape(&mut self) -> bool;
    fn ctrl_c(&mut self) -> bool;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Slot {
    Free,
    /// Provisional until `due` is set. After that the text and one Enter were sent.
    Typing {
        key: Unresolved,
        enters: u8,
        due: u64,
        /// Nothing more is pressed, because the composer was empty when it was looked at.
        #[serde(default)]
        emptied: bool,
        /// Since when no check before the second Enter was good.
        #[serde(default)]
        failing: Option<u64>,
    },
    Submitted {
        key: Unresolved,
        after: Option<u64>,
    },
    Unconfirmed(Unresolved),
    Dirty(Unresolved),
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Receipt {
    Typed,
    Taken,
    Abandoned,
    /// The worker has stored that the message was delivered. This is what is left of each
    /// of its attempts, so that no copy still on its way is typed.
    Confirmed {
        until: u64,
        #[serde(default = "yes")]
        taken: bool,
    },
}
impl Receipt {
    /// Nobody can tell what became of it, but its text can still be sent.
    fn is_given_up(self) -> bool {
        matches!(self, Self::Abandoned | Self::Confirmed { taken: false, .. })
    }
    fn is_taken(self) -> bool {
        matches!(self, Self::Taken | Self::Confirmed { taken: true, .. })
    }
}
fn yes() -> bool {
    true
}
#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    key: Unresolved,
    result: Receipt,
    revision: Option<u32>,
    ack: bool,
    /// False if a turn may have taken an earlier attempt at the message that the person
    /// had not seen when they decided. Then this one was only reported as unresolved.
    /// Also false once another account has the agent: this one's prompts are not its own.
    #[serde(default = "yes")]
    typed: bool,
    /// The sequence number of the last `working`, `turn_ended` or `gap` while the text
    /// could still be sent from the tab. Any of them can stand for the turn that took it.
    #[serde(default)]
    last_turn: Option<u32>,
    /// Its prompt came after it was given up on. The worker hears of it until it confirms.
    #[serde(default)]
    late: bool,
    /// How many there were once it was taken or abandoned. Only for onod's log.
    #[serde(skip)]
    enters: Option<u8>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Turn {
    #[serde(skip)]
    rest_due: Option<u64>,
    #[serde(default)]
    rest_told: bool,
    id: String,
    published: bool,
    possible: bool,
    unknown: bool,
    asked: bool,
    agents: BTreeSet<String>,
    /// The harness's own ID of its last prompt.
    #[serde(skip)]
    native: Option<String>,
    /// Why it is about to fail, if a hook has said so. Only a failure takes it along.
    #[serde(skip)]
    cause: Option<FailureCause>,
}

/// What may free a tab that is held, without a clear.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Freeing {
    /// A turn is running that onod saw in the held tab.
    worked: bool,
    /// Such a turn has ended with `done`.
    turned: bool,
    /// The person has said that the agent has the message.
    read: bool,
}
/// Two looks at a held tab, a second apart. The first can miss a prompt that the agent
/// has taken and not started on.
#[derive(Debug, Clone, Copy, Default)]
struct Looks {
    first_good: Option<u64>,
    next: u64,
    /// The worker waits for the answer to a `read`.
    settles: bool,
}
/// Emptying the composer of a dirty tab.
#[derive(Debug, Clone)]
struct Emptying {
    key: Clear,
    rounds: u8,
    /// Looks in a row that found it empty.
    empty: u8,
    look_at: u64,
    round_ends: u64,
}

/// `block_closed` was the last event about the tab. It is gone, or on its way to
/// another session.
#[derive(Debug, Clone, Copy, Default)]
struct Closed {
    quiet: Option<Quiet>,
}
/// Rex has answered a read every second, and none found the tab.
#[derive(Debug, Clone, Copy)]
struct Quiet {
    since_ms: u64,
    /// When the last of these reads began.
    asked_ms: u64,
}
/// A read that found no tab. It counts once the events up to `seq` are handled.
#[derive(Debug, Clone, Copy)]
struct Missing {
    asked_ms: u64,
    seq: u64,
}

/// Where a session runs. Only the tab's Rex session can change.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Place {
    /// Rex's `session:<id>/block:<id>`. The block names the tab.
    pub tab: String,
    pub cwd: PathBuf,
    /// Not known of an agent that a person started.
    pub config_dir: Option<PathBuf>,
    pub resumed_from: Option<String>,
    /// The agent, if a person started it. The session is over when it is, even if
    /// the shell around it goes on.
    #[serde(default)]
    pub by_hand: Option<ProcessIdentity>,
    /// It was opened with an effort and no model, so Codex resumes it only if its
    /// transcript names the model.
    #[serde(default)]
    pub effort_only: bool,
}
/// Who follows an agent that a person started (RFD 0003, section 1). It says nothing of
/// one that onod opened.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Adoption {
    /// The file is from an onod that did not know of adoptions, or lost the mark. The
    /// worker's next `hello` tells, so until then the events are kept.
    #[default]
    Unsaid,
    /// Nobody. The worker has it on its list at most.
    Found,
    Adopted,
    /// It was adopted, and this worker does not have it. Its log goes on, since the
    /// account that has it may be linked again.
    LetGo,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub transcript: Option<PathBuf>,
}

/// An answer to a hook that adds a revision of the assignment to the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Injection {
    session: String,
    revision: u32,
    /// The `losses` at the time of the answer.
    losses: u64,
}
impl Injection {
    pub fn session(&self) -> &str {
        &self.session
    }
}

/// How many prompts without the assignment can be confirmed before one has it again, in
/// Claude Code and Codex. They keep the conversation's ID when they compact it, so if that
/// hook is lost, nothing else tells that the assignment is gone.
const MOST_BARE: u8 = 50;

#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    id: String,
    harness: Harness,
    #[serde(default)]
    place: Option<Place>,
    #[serde(default)]
    conversation: Option<Conversation>,
    /// The process of Claude Code's daemon in which the conversation goes on, once a prompt
    /// from onod has proved it.
    #[serde(default)]
    background: Option<ProcessIdentity>,
    /// It went on in such a process, which is this session's no more. The tab's own agent
    /// has not gone on since.
    #[serde(default)]
    elsewhere: bool,
    #[serde(default)]
    moved: Option<Moved>,
    /// Whether an agent that a person started has taken a prompt from onod.
    #[serde(default)]
    marked: bool,
    #[serde(default)]
    adoption: Adoption,
    /// The ID with which the log began, as a number. An adoption starts it over.
    #[serde(default)]
    line: u64,
    /// Forget the session once it has ended and its events are acknowledged.
    #[serde(default)]
    erased: bool,
    boot: String,
    sequence: u32,
    next_id: u64,
    events: VecDeque<Event>,
    #[serde(with = "status::records")]
    records: Records,
    /// Which of the records Rex no longer has, though the agent did not take them back.
    /// Another program in the shell can have made them its own. They stay what is last
    /// known of the agent, until it reports again.
    #[serde(default, with = "status::record_ids")]
    displaced: BTreeSet<RecordId>,
    turn: Option<Turn>,
    /// The harness's own ID of a prompt whose turn has not begun.
    #[serde(skip)]
    native: Option<String>,
    #[serde(skip)]
    unexplained: Option<cause::Question>,
    owed: BTreeMap<String, BTreeSet<String>>,
    ended: bool,
    closing: bool,
    read_since_connect: bool,
    gate: bool,
    approval: bool,
    unavailable: bool,
    slot: Slot,
    #[serde(default)]
    freeing: Freeing,
    #[serde(skip)]
    looks: Looks,
    #[serde(skip)]
    emptying: Option<Emptying>,
    /// The composer was not clearly empty when a prompt was to be pasted.
    #[serde(default)]
    refused: bool,
    /// When to look again after that.
    #[serde(skip)]
    refused_look_at: u64,
    /// What `send` wrote last.
    #[serde(skip)]
    text: Option<Typed>,
    /// When onod last pressed Enter for the attempt in `Slot::Typing`, on the awake clock.
    /// Its `due` also moves without an Enter.
    #[serde(skip)]
    entered_at: Option<u64>,
    hold: Option<String>,
    receipts: Vec<Entry>,
    links: Vec<(Unresolved, String)>,
    /// Where the prompts of these turns are, by turn. An older file does not say.
    #[serde(default)]
    located: BTreeMap<String, parts::Located>,
    /// In the order in which it wrote them. Only the last one can still grow.
    #[serde(default)]
    parts: Vec<Part>,
    /// Of the hook that is being handled.
    #[serde(skip)]
    spot: Option<parts::Spot>,
    assignment: Option<Assignment>,
    pasted: Option<Assignment>,
    /// The assignment revision that the conversation is known to hold.
    #[serde(default)]
    injected: Option<u32>,
    /// How often the conversation may have lost it. An answer from before the last time
    /// proves nothing.
    #[serde(skip)]
    losses: u64,
    /// Whether the text that onod typed last has the assignment in it.
    #[serde(skip)]
    full: bool,
    /// Prompts confirmed without it since the last one that had it.
    #[serde(default)]
    bare: u8,
    stops: BTreeMap<String, StopResult>,
    lost: BTreeSet<String>,
    /// Whose name the tab shows. An older file has none.
    #[serde(default)]
    names: Names,
    /// `agy` said at its last `Stop` that it is not fully idle.
    #[serde(default)]
    left_running: bool,
    /// When the last hook with a prompt came, on the awake clock.
    #[serde(skip)]
    prompted_at: Option<u64>,
    /// A restart waits for the tab to be at rest, so nothing new is typed (RFD 0010).
    #[serde(skip)]
    held_for_restart: bool,
    #[serde(skip)]
    absence: Option<u64>,
    #[serde(skip)]
    closed: Option<Closed>,
    #[serde(skip)]
    missing: Option<Missing>,
    #[serde(skip)]
    retry_at: u64,
    /// Its turn has not begun. Where the prompt is was seen at the hook.
    #[serde(skip)]
    expecting: Option<(Unresolved, Option<parts::Spot>)>,
    #[serde(skip)]
    sent: Option<String>,
    /// What the status table keeps about an agent that rests beside its jobs. After a
    /// restart, Rex is read anew.
    #[serde(skip)]
    went_on: bool,
    /// It has worked since onod's last Enter for the attempt in `Slot::Typing`, and no hook
    /// has said why. If that is over when this prompt's hook comes, it was its turn: another
    /// hook of Claude Code's has refused the prompt, and it waits for no other one then.
    #[serde(skip)]
    ran_unexplained: bool,
    #[serde(skip)]
    doubt: Option<Doubt>,
    /// When a read may settle that doubt, on the awake clock.
    #[serde(skip)]
    doubt_due: Option<u64>,
    /// Claude Code's ID of the last prompt that a hook told of, its own ones included.
    #[serde(skip)]
    heard: Option<String>,
    /// That prompt has the ID of the one before, so it came during a turn. Claude Code
    /// keeps it until that is over, and then tells nobody.
    #[serde(skip)]
    queued: bool,
    #[serde(skip)]
    wipe: Option<u64>,
    /// From when on that is allowed. `tick` sets it, on the awake clock.
    #[serde(skip)]
    wipe_due: Option<u64>,
    /// For onod's log, once this image is on disk.
    #[serde(skip)]
    pub(crate) notes: Vec<Note>,
    /// Answers to the worker that had to wait, once this image is on disk.
    #[serde(skip)]
    pub(crate) answers: Vec<HostReport>,
}
impl Session {
    pub(crate) fn new(id: &str, harness: Harness, boot: &str) -> Self {
        Self {
            id: id.into(),
            harness,
            place: None,
            conversation: None,
            background: None,
            elsewhere: false,
            moved: None,
            marked: false,
            adoption: Adoption::Unsaid,
            line: 0,
            erased: false,
            boot: boot.into(),
            sequence: 0,
            next_id: 0,
            events: VecDeque::new(),
            records: Records::new(),
            displaced: BTreeSet::new(),
            turn: None,
            native: None,
            unexplained: None,
            owed: BTreeMap::new(),
            ended: false,
            closing: false,
            read_since_connect: true,
            gate: false,
            approval: false,
            unavailable: false,
            slot: Slot::Free,
            freeing: Freeing::default(),
            looks: Looks::default(),
            emptying: None,
            refused: false,
            refused_look_at: 0,
            text: None,
            entered_at: None,
            hold: None,
            receipts: vec![],
            links: vec![],
            located: BTreeMap::new(),
            parts: vec![],
            spot: None,
            assignment: None,
            pasted: None,
            injected: None,
            losses: 0,
            full: false,
            bare: 0,
            stops: BTreeMap::new(),
            lost: BTreeSet::new(),
            names: Names::default(),
            left_running: false,
            prompted_at: None,
            held_for_restart: false,
            absence: None,
            closed: None,
            missing: None,
            retry_at: 0,
            expecting: None,
            sent: None,
            went_on: false,
            ran_unexplained: false,
            doubt: None,
            doubt_due: None,
            heard: None,
            queued: false,
            wipe: None,
            wipe_due: None,
            notes: vec![],
            answers: vec![],
        }
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn harness(&self) -> Harness {
        self.harness
    }
    pub fn place(&self) -> Option<&Place> {
        self.place.as_ref()
    }
    /// The agent, if a person started it.
    pub fn by_hand(&self) -> Option<ProcessIdentity> {
        self.place.as_ref()?.by_hand
    }
    /// Whether onod may add context to its conversation and answer its approvals.
    /// With an agent that a person started, that takes a prompt with onod's marker.
    pub fn tied(&self) -> bool {
        self.marked || self.by_hand().is_none()
    }
    /// Whether a report is another program's, which can follow in the same shell.
    fn is_anothers(&self, reporter: Reporter) -> bool {
        self.by_hand()
            .is_some_and(|agent| reporter != Some(agent.pid))
    }
    /// Whether Rex can no longer tell how this agent is.
    pub fn out_of_sight(&self) -> bool {
        !self.displaced.is_empty()
    }
    pub(crate) fn placed(mut self, place: Place, names: Names) -> Self {
        if place.by_hand.is_some() {
            self.adoption = Adoption::Found;
        }
        self.place = Some(place);
        self.names = names;
        self
    }
    /// Whether the worker has it: onod opened it, or somebody adopted it. Nothing of any
    /// other is sent.
    pub fn is_managed(&self) -> bool {
        self.by_hand().is_none() || self.adoption == Adoption::Adopted
    }
    /// None if onod opened it.
    pub fn adoption(&self) -> Option<Adoption> {
        self.by_hand().map(|_| self.adoption)
    }
    /// Another one means that the sequence has started over.
    pub fn line(&self) -> u64 {
        self.line
    }
    /// None for an agent that the worker has no name for.
    pub fn names(&self) -> Option<&Names> {
        self.is_managed().then_some(&self.names)
    }
    pub(crate) fn names_mut(&mut self) -> &mut Names {
        &mut self.names
    }
    /// The last rename that the worker has not taken.
    pub(crate) fn renamed(&self) -> Option<HostReport> {
        let (count, label) = self.names()?.untaken()?;
        Some(self.rename(count, label.clone()))
    }
    /// Each rename since the last time.
    pub(crate) fn take_renames(&mut self) -> Vec<HostReport> {
        let news = self.names.take_news().into_iter();
        news.map(|(count, label)| self.rename(count, label))
            .collect()
    }
    fn rename(&self, count: u32, label: Label) -> HostReport {
        HostReport::Renamed {
            session: self.id.clone(),
            count,
            label,
        }
    }
    pub fn conversation(&self) -> Option<&Conversation> {
        self.conversation.as_ref()
    }
    /// What the worker says it is, and for which project.
    pub fn assignment(&self) -> Option<&Assignment> {
        self.assignment.as_ref()
    }
    pub(crate) fn erase(&mut self) {
        self.erased = true
    }
    pub(crate) fn erasable(&self) -> bool {
        self.erased && self.ended && self.events.is_empty()
    }
    /// An agent that a person started has ended, and nobody has to hear of it any more.
    /// One that was let go stays, for the account that may come back.
    pub(crate) fn is_over(&self) -> bool {
        let is_told = match self.adoption() {
            Some(Adoption::Found) => true,
            Some(Adoption::Adopted) => {
                let mut untold = self.unresolved().chain(self.taken_late());
                self.events.is_empty() && untold.next().is_none()
            }
            Some(Adoption::Unsaid | Adoption::LetGo) | None => false,
        };
        self.ended && is_told
    }
    /// Why nothing can be typed now, or None if the gate is open.
    pub fn waiting_for(&self) -> Option<BusyState> {
        self.busy()
    }
    /// Rex did not answer a read that this session still needs.
    pub fn wants_read(&self) -> bool {
        self.unavailable || matches!(self.slot, Slot::Submitted { after: None, .. })
    }
    /// Whether it only waits until Rex answers.
    pub fn is_out_of_reach(&self) -> bool {
        self.unavailable && self.slot == Slot::Free
    }
    /// Whether the next prompt that onod types has to bring the assignment.
    fn types_in_full(&self) -> bool {
        self.assignment
            .as_ref()
            .is_some_and(|a| self.injected != Some(a.revision) || self.is_refresh_due())
    }
    /// Pi asks again until onod has heard of a compaction, and `agy`'s transcript shows it
    /// at every hook.
    fn is_refresh_due(&self) -> bool {
        match self.harness {
            Harness::Claude | Harness::Codex => self.bare >= MOST_BARE,
            Harness::Agy | Harness::Pi => false,
        }
    }
    /// The conversation may not hold the assignment any more.
    fn forget_injected(&mut self) {
        self.injected = None;
        self.losses += 1;
    }
    /// What to pass to `Log::injected` once a hook has had this assignment as its answer.
    pub fn injection(&self, assignment: &Assignment) -> Injection {
        Injection {
            session: self.id.clone(),
            revision: assignment.revision,
            losses: self.losses,
        }
    }
    /// What an accepted hook has to tell the model. A prompt that onod typed
    /// (`typed`) can have its assignment in the text. Until its turn is over the
    /// hooks go by that one, whatever has changed since.
    pub fn context(&self, moment: &Moment, typed: bool) -> Option<&Assignment> {
        if !self.tied() {
            return None;
        }
        let assignment = self.pasted.as_ref().or(self.assignment.as_ref())?;
        let adds = match moment {
            Moment::Start | Moment::Prompt if typed && self.full => false,
            Moment::Start | Moment::Clear => true,
            Moment::Prompt => self.injected != Some(assignment.revision),
            _ => false,
        };
        adds.then_some(assignment)
    }
    pub fn ended(&self) -> bool {
        self.ended
    }
    pub fn absence_since(&self) -> Option<u64> {
        self.absence
    }
    /// Whether `block_closed` was the last event about the tab. It may be moving.
    pub fn block_closed(&self) -> bool {
        self.closed.is_some()
    }
    /// Since when nothing has followed `block_closed`, on the awake clock.
    pub fn quiet_since(&self) -> Option<u64> {
        Some(self.closed?.quiet?.since_ms)
    }
    fn is_at(&self, tab: &TabId) -> bool {
        self.place.as_ref().is_none_or(|place| place.tab == tab.0)
    }
    pub fn awaiting_link(&self) -> bool {
        self.expecting.is_some()
    }
    pub fn may_wipe(&self) -> bool {
        self.sent.is_some() || self.wipe.is_some()
    }
    pub fn closing(&self) -> bool {
        self.closing
    }
    pub fn gate_open(&self) -> bool {
        self.gate
    }
    pub fn records(&self) -> &Records {
        &self.records
    }
    pub fn slot(&self) -> &Slot {
        &self.slot
    }
    pub fn hold(&self) -> Option<&str> {
        self.hold.as_deref()
    }
    pub fn turn(&self) -> Option<&str> {
        self.turn
            .as_ref()
            .filter(|t| t.published)
            .map(|t| t.id.as_str())
    }
    pub fn events(&self) -> &VecDeque<Event> {
        &self.events
    }
    pub fn pasted_assignment(&self) -> Option<&Assignment> {
        self.pasted.as_ref()
    }
    pub fn revision(&self, key: &Unresolved) -> Option<u32> {
        self.receipts.iter().find(|r| r.key == *key)?.revision
    }
    fn entry(&self, key: &Unresolved) -> Option<&Entry> {
        self.receipts.iter().find(|r| r.key == *key)
    }
    fn entry_mut(&mut self, key: &Unresolved) -> Option<&mut Entry> {
        self.receipts.iter_mut().find(|r| r.key == *key)
    }
    pub fn receipt(&self, key: &Unresolved) -> Option<Receipt> {
        self.entry(key).map(|r| r.result)
    }
    /// The last turn or gap that could have taken this attempt.
    pub fn last_turn(&self, key: &Unresolved) -> Option<u32> {
        self.entry(key)?.last_turn
    }
    pub fn unresolved(&self) -> impl Iterator<Item = &Unresolved> {
        self.receipts
            .iter()
            .filter(|r| r.result.is_given_up() && !r.ack)
            .map(|r| &r.key)
    }
    /// Attempts whose prompt came late, and which the worker has not confirmed.
    pub fn taken_late(&self) -> impl Iterator<Item = &Unresolved> {
        self.receipts
            .iter()
            .filter(|r| r.late && r.result == Receipt::Taken)
            .map(|r| &r.key)
    }
    /// Whether onod looks at the composer until it can paste again.
    pub fn is_refused(&self) -> bool {
        self.refused
    }
    /// Whether a held tab is free as soon as its composer is empty.
    pub fn frees_itself(&self) -> bool {
        self.freeing.turned || self.freeing.read
    }
    /// Whether onod is about to look at a tab that a person or the worker waits for.
    pub fn is_urgent(&self) -> bool {
        matches!(self.slot, Slot::Typing { .. })
            || self.may_wipe()
            || self.emptying.is_some()
            || self.looks.settles
            || self.looks_for_cause()
            || self.looks.first_good.is_some()
    }
    pub fn links(&self) -> impl Iterator<Item = HostReport> + '_ {
        self.links.iter().map(|(key, turn)| HostReport::TurnLinked {
            key: key.clone(),
            turn: turn.clone(),
        })
    }
    pub(crate) fn ack(&mut self, id: &str) -> bool {
        self.events.pop_front_if(|e| e.id == id).is_some()
    }
    pub(crate) fn holds(&self) -> Vec<ActiveHold> {
        let mut out = vec![];
        let attempt = |k: &Unresolved| AttemptKey {
            session: self.id.clone(),
            attempt: k.attempt.clone(),
        };
        match &self.slot {
            Slot::Dirty(k) => out.push(ActiveHold::Dirty { key: attempt(k) }),
            Slot::Submitted { key, .. } => out.push(ActiveHold::Submitted { key: attempt(key) }),
            _ => {}
        }
        if let Some(hold) = &self.hold {
            out.push(ActiveHold::Held {
                key: HoldKey {
                    session: self.id.clone(),
                    hold: hold.clone(),
                },
            })
        }
        out
    }
    pub(crate) fn changes_since(&self, old: &Self) -> Vec<HostReport> {
        let before = old.holds();
        let after = self.holds();
        let mut out = vec![];
        for h in before.iter().filter(|h| !after.contains(h)) {
            let key = match h {
                ActiveHold::Held { key } => Clear::Hold(key.clone()),
                ActiveHold::Dirty { key } => clear_of(key, AttemptState::Dirty),
                ActiveHold::Submitted { key } => clear_of(key, AttemptState::Submitted),
            };
            out.push(HostReport::TabHold {
                change: ClearState::Freed { key },
            });
        }
        for h in after.into_iter().filter(|h| !before.contains(h)) {
            out.push(HostReport::TabHold {
                change: ClearState::Active(h),
            });
        }
        if self.refused != old.refused {
            out.push(HostReport::ComposerRefusal {
                session: self.id.clone(),
                refused: self.refused,
            });
        }
        out.extend(self.links().skip(old.links.len()));
        out
    }
    fn abandon(&mut self, why: Abandoned) {
        if let Slot::Typing { key, enters, .. } = &self.slot {
            let (key, enters) = (key.clone(), *enters);
            if let Some(r) = self.entry_mut(&key) {
                r.result = Receipt::Abandoned;
                r.enters = Some(enters);
            }
            self.notes.push(Note::Abandoned {
                key: key.clone(),
                enters,
                why,
            });
            self.slot = Slot::Unconfirmed(key);
            self.looks = Looks::default();
            self.freeing = Freeing {
                worked: self.turn.is_some() && !has_stopped(&self.records, self.doubt),
                ..Freeing::default()
            };
        }
    }
    /// The attempt whose text may still be sent from this tab.
    fn unsent(&self) -> Option<&Unresolved> {
        match &self.slot {
            Slot::Typing { key, .. } | Slot::Unconfirmed(key) | Slot::Dirty(key) => Some(key),
            Slot::Free | Slot::Submitted { .. } => None,
        }
    }
    fn is_held(&self) -> bool {
        matches!(self.slot, Slot::Unconfirmed(_) | Slot::Dirty(_))
    }
    fn busy(&self) -> Option<BusyState> {
        if self.closing {
            return Some(BusyState::Closing);
        }
        if self.unavailable {
            return Some(BusyState::RexUnavailable);
        }
        if self.hold.is_some() {
            return Some(BusyState::Held);
        }
        match self.slot {
            Slot::Typing { .. } => Some(BusyState::Typing),
            Slot::Submitted { .. } => Some(BusyState::Submitted),
            Slot::Dirty(_) | Slot::Unconfirmed(_) => Some(BusyState::Dirty),
            Slot::Free => self
                .program_busy()
                .or(self.refused.then_some(BusyState::Composer)),
        }
    }
    /// It waits for a person, whatever else is in the way of a prompt.
    pub(crate) fn is_blocked(&self) -> bool {
        self.approval || blocked(&self.records)
    }
    fn program_busy(&self) -> Option<BusyState> {
        if self.is_blocked() {
            return Some(BusyState::Blocked);
        }
        match main(&self.records).map(|r| &r.status) {
            None => Some(BusyState::Starting),
            Some(Status::Working) => Some(BusyState::Working),
            Some(Status::Resting | Status::RestingBeside { .. }) => {
                (!self.rests()).then_some(BusyState::Working)
            }
            Some(Status::Idle | Status::Done | Status::Error | Status::Blocked { .. }) => None,
        }
    }
    /// Its turn is over, and jobs of its own still run.
    fn rests(&self) -> bool {
        rests(&self.records, self.doubt)
    }
}
fn clear_of(key: &AttemptKey, state: AttemptState) -> Clear {
    Clear::Attempt(AttemptClear {
        session: key.session.clone(),
        attempt: key.attempt.clone(),
        state: Some(state),
    })
}
fn main(records: &Records) -> Option<&Report> {
    records.get(&RecordId::Main)
}
fn blocked(records: &Records) -> bool {
    records
        .values()
        .any(|r| matches!(r.status, Status::Blocked { .. }))
}

impl Log {
    pub fn assign(&mut self, id: &str, assignment: Assignment) -> io::Result<()> {
        self.update(id, |s| {
            s.assignment = Some(assignment);
            Ok(())
        })
    }
    /// Every hook carries the conversation's ID. Another one holds none of our text,
    /// and one that starts again may have lost it, except for what this very hook
    /// confirmed (`typed`). Call this before answering: the answer may never arrive.
    pub fn converse(
        &mut self,
        id: &str,
        conversation: Conversation,
        moment: &Moment,
        typed: bool,
    ) -> io::Result<()> {
        let starts = matches!(moment, Moment::Start | Moment::Clear);
        if !starts && self.session(id)?.conversation.as_ref() == Some(&conversation) {
            return Ok(());
        }
        self.update(id, |s| {
            let is_another = s.conversation.as_ref().map(|c| &c.id) != Some(&conversation.id);
            if (starts || is_another) && !(typed && s.full) {
                s.forget_injected();
            }
            if is_another {
                s.moved = None;
            }
            s.conversation = Some(conversation);
            Ok(())
        })
    }
    /// Its conversation may be another tab's by now.
    pub fn untie(&mut self, id: &str) -> io::Result<()> {
        self.update(id, |s| {
            s.marked = false;
            s.forget_injected();
            Ok(())
        })
    }
    /// The agent that a person started is gone, and every event up to then handled.
    /// Its exit code went to the shell.
    pub fn leave(&mut self, id: &str) -> io::Result<()> {
        self.update(id, Session::leave)
    }
    /// The sessions of agents started by a person that are being sent this prompt.
    /// More than one if the worker gave two of them the same message and attempt.
    pub fn sent_by_hand_to(&self, harness: Harness, prompt: &str) -> Vec<&str> {
        let sessions = self.sessions().filter(|s| !s.ended);
        sessions
            .filter(|s| s.harness == harness && s.by_hand().is_some() && s.is_being_sent(prompt))
            .map(Session::id)
            .collect()
    }
    /// Call once the hook has had this answer. Meanwhile another hook or the end of a
    /// turn can have told that the conversation lost it.
    pub fn injected(&mut self, injection: &Injection) -> io::Result<()> {
        if self.session(&injection.session)?.losses != injection.losses {
            return Ok(());
        }
        self.update(&injection.session, |s| {
            s.injected = Some(injection.revision);
            Ok(())
        })
    }
    pub fn approval(&mut self, id: &str, pending: bool) -> io::Result<()> {
        self.update(id, |s| {
            s.approval = pending;
            s.refresh()
        })
    }
    pub fn acknowledge_unresolved(&mut self, key: &Unresolved) -> io::Result<bool> {
        self.update(&key.session, |s| {
            let Some(r) = s
                .receipts
                .iter_mut()
                .find(|r| r.key == *key && r.result.is_given_up())
            else {
                return Ok(false);
            };
            r.ack = true;
            // The worker takes the tab for held now, although nothing was typed into it.
            if !r.typed && s.gate {
                s.emit(Lifecycle::Ready)?;
            }
            Ok(true)
        })
    }
    pub fn confirm(&mut self, key: Unresolved, clock: &impl Clock) -> io::Result<HostReport> {
        self.update(&key.session.clone(), |s| {
            // An attempt that is still in progress is given up on once this is known, so it
            // is left as it is.
            let same = |r: &&mut Entry| {
                r.key.message == key.message
                    && matches!(r.result, Receipt::Taken | Receipt::Abandoned)
            };
            if s.receipt(&key) == Some(Receipt::Taken) {
                let until = clock.unix_ms().saturating_add(604_800_000);
                for r in s.receipts.iter_mut().filter(same) {
                    r.result = Receipt::Confirmed {
                        until,
                        taken: r.result == Receipt::Taken,
                    };
                    r.revision = None;
                }
            }
            Ok(HostReport::Confirmed {
                key,
                gate_open: s.gate,
            })
        })
    }
}
