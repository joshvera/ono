//! Reads an agent's transcript when somebody asks: whose text it is, and one page of it.
//! See docs/research/2026-12-23-agents-history.md and specs/history.spock.
mod lines;
mod record;
mod redact;
mod wire;

pub use wire::*;

use crate::event::Harness;
use lines::{Backward, Forward, Line};
use record::{Block, Record, Status};
use std::{collections::HashMap, fmt, fs::File, io, os::unix::fs::MetadataExt, path::Path};

/// The JSON text of a whole result.
pub const PAGE: usize = 8 * 1024;
/// Kept free in it for the cursor and what is around the items.
const AROUND: usize = 640;
/// Kept free for each item: its ID, its kind and the names of the fields.
const FIELDS: usize = 160;
/// The worker gives a message the name that MCP knows, with the host before it.
const SUBMISSION: usize = 200;
/// How much of the file one request parses for its items.
const PARSED: u64 = 4 * 1024 * 1024;
/// How much it looks through for the next prompt.
const LOOKED_THROUGH: u64 = 64 * 1024 * 1024;
/// How much behind a page it looks through for the results of the page's tool calls.
const RESULTS: u64 = 1024 * 1024;
/// How much of the file before the end of a page's snapshot its hash covers.
const HASHED: u64 = 4096;

/// The lines that onod typed around a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Markers {
    pub opening: String,
    pub closing: String,
}

/// A turn whose prompt onod delivered, and where that prompt has to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linked {
    pub turn: String,
    pub message: String,
    /// One of these is around the message. Which one depends on the onod that typed it.
    pub markers: Vec<Markers>,
    /// The harness's own ID, if its hook gave one.
    pub native: Option<String>,
    /// How long the file was when the hook of the prompt ran.
    pub hooked: u64,
    /// How long it was when the turn ended. None if onod did not see that.
    pub until: Option<u64>,
}

/// What is known of the end of the turn that is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// It has just ended. Its last lines may not be on disk yet.
    Fresh,
    /// A person stopped it, so nothing marks its end.
    Interrupted,
    Over,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// The beginning of a line.
    pub at: u64,
    /// How many items of the next line were on the page before.
    pub skip: u32,
}

/// The file as far as it was written at the first page. Later pages end there too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub end: u64,
    pub hash: u64,
}

pub struct Query<'a> {
    /// Without one, everything in the part.
    pub turn: Option<(&'a Linked, Ending)>,
    pub from: HistoryEnd,
    pub position: Option<Position>,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub items: Vec<HistoryItem>,
    /// None if this was the last one.
    pub next: Option<Position>,
    /// Something is missing that no other page has.
    pub partial: bool,
}

#[derive(Debug)]
pub enum Failure {
    Refused(HistoryRefusal),
    Io(io::Error),
}
impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<HistoryRefusal> for Failure {
    fn from(refusal: HistoryRefusal) -> Self {
        Self::Refused(refusal)
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => write!(f, "{refusal:?}"),
            Self::Io(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for Failure {}

/// The part of a transcript that is one session's.
pub struct Transcript<'a> {
    harness: Harness,
    conversation: &'a str,
    file: &'a File,
    /// Of this part, in the order of their hooks.
    linked: &'a [Linked],
    begin: u64,
    end: u64,
    /// Makes the IDs of the items.
    seed: u64,
}

struct Found {
    at: u64,
    end: u64,
}

struct Turn {
    begin: u64,
    end: u64,
    /// The agent's last answer is there.
    closed: bool,
    /// The turn went on after `end`, or nobody can tell.
    cut: bool,
}

/// One item before its last touches. `size` is the most that it can need.
struct Draft {
    at: u64,
    nth: usize,
    size: usize,
    status: Option<Status>,
    item: HistoryItem,
}

/// What a line says of the tool calls before it.
enum Trace {
    Calls { at: u64, calls: Vec<usize> },
    Step(ToolStatus),
    Results(Vec<(String, ToolStatus)>),
}

impl<'a> Transcript<'a> {
    /// `path` is only compared with the conversation. The part goes from `begin` to
    /// `limit`, or to the end of the file. Either can be inside a line, which then
    /// belongs to what is before it.
    pub fn open(
        harness: Harness,
        conversation: &'a str,
        path: &Path,
        file: &'a File,
        (begin, limit): (u64, Option<u64>),
        linked: &'a [Linked],
    ) -> Result<Self, Failure> {
        let found = file.metadata()?;
        let length = limit.map_or(found.len(), |limit| limit.min(found.len()));
        let begin = lines::next_beginning(file, begin.min(length), length)?;
        let mut seed = Fnv::default();
        seed.add(conversation.as_bytes());
        seed.add(&found.dev().to_le_bytes());
        seed.add(&found.ino().to_le_bytes());
        let transcript = Self {
            harness,
            conversation,
            file,
            linked,
            begin,
            end: lines::last_end(file, begin, length)?,
            seed: seed.0,
        };
        if transcript.is_of_the_conversation(path)? {
            Ok(transcript)
        } else {
            Err(HistoryRefusal::Unsupported.into())
        }
    }

    fn is_of_the_conversation(&self, path: &Path) -> io::Result<bool> {
        let id = self.conversation;
        if path.extension().is_none_or(|kind| kind != "jsonl") {
            return Ok(false);
        }
        Ok(match self.harness {
            Harness::Claude => path.file_stem().is_some_and(|name| name == id),
            Harness::Agy => path.iter().any(|name| name == id),
            Harness::Codex | Harness::Pi => {
                let mut lines = Forward::new(self.file, 0, self.file.metadata()?.len());
                match lines.next()? {
                    // It is just being written.
                    None => true,
                    Some(line) => {
                        let named =
                            readable(&line).and_then(|text| record::names(self.harness, text));
                        named.is_some_and(|named| named == id)
                    }
                }
            }
        })
    }

    pub fn snapshot(&self) -> io::Result<Snapshot> {
        Ok(Snapshot {
            end: self.end,
            hash: self.hash(self.end)?,
        })
    }
    /// Goes back to what was there at the first page.
    pub fn at(self, snapshot: Snapshot) -> Result<Self, Failure> {
        let Snapshot { end, hash } = snapshot;
        let is_there = end >= self.begin && end <= self.end;
        if !is_there || !lines::is_beginning(self.file, end)? || self.hash(end)? != hash {
            return Err(HistoryRefusal::StaleCursor.into());
        }
        Ok(Self { end, ..self })
    }
    fn hash(&self, end: u64) -> io::Result<u64> {
        let mut hash = Fnv::default();
        hash.add(&lines::read(self.file, end.saturating_sub(HASHED), end)?);
        Ok(hash.0)
    }

    pub fn read(&self, query: &Query<'_>) -> Result<Page, Failure> {
        let (begin, end, partial) = match query.turn {
            None => (self.begin, self.end, false),
            Some((linked, ending)) => {
                let turn = self.turn(linked).map_err(|stop| match stop {
                    // Its prompt can still come.
                    Failure::Refused(HistoryRefusal::Pending) if ending != Ending::Fresh => {
                        HistoryRefusal::TurnUnmapped.into()
                    }
                    stop => stop,
                })?;
                if !turn.closed && !turn.cut && ending == Ending::Fresh {
                    return Err(HistoryRefusal::Pending.into());
                }
                let lacks_end = !turn.closed && ending != Ending::Interrupted;
                (turn.begin, turn.end, turn.cut || lacks_end)
            }
        };
        let position = self.check(query, begin, end)?;
        let mut sheet = Sheet {
            transcript: self,
            only: query.turn.map(|(linked, _)| linked),
            from: query.from,
            limit: query.limit.max(1),
            // What the longest name of a turn takes on each item.
            turn_size: self.linked.iter().map(|l| json(&l.turn)).max().unwrap_or(0),
            left: PAGE - AROUND,
            drafts: vec![],
            traces: vec![],
            top: position.at,
            partial,
        };
        let next = match query.from {
            HistoryEnd::Start => self.forward(&mut sheet, position, end)?,
            HistoryEnd::End => self.backward(&mut sheet, position, begin)?,
        };
        sheet.finish(next)
    }

    /// A position from outside can be anything.
    fn check(&self, query: &Query<'_>, begin: u64, end: u64) -> Result<Position, Failure> {
        let Some(position) = query.position else {
            return Ok(Position {
                at: match query.from {
                    HistoryEnd::Start => begin,
                    HistoryEnd::End => end,
                },
                skip: 0,
            });
        };
        let is_inside = (begin..=end).contains(&position.at);
        if is_inside && lines::is_beginning(self.file, position.at)? {
            Ok(position)
        } else {
            Err(HistoryRefusal::StaleCursor.into())
        }
    }

    fn forward(
        &self,
        sheet: &mut Sheet<'_>,
        position: Position,
        end: u64,
    ) -> Result<Option<Position>, Failure> {
        let mut lines = Forward::new(self.file, position.at, end);
        let mut skip = position.skip;
        while let Some(line) = lines.next()? {
            let (at, line_end) = (line.at, line.end);
            let here = Position { at, skip };
            if line_end - position.at > PARSED && at > position.at {
                return Ok(Some(here));
            }
            if let Some(taken) = sheet.take(&line, skip)? {
                if taken > 0 {
                    sheet.top = line_end;
                }
                return Ok(Some(Position {
                    at,
                    skip: skip + taken,
                }));
            }
            skip = 0;
            sheet.top = line_end;
        }
        Ok(None)
    }

    fn backward(
        &self,
        sheet: &mut Sheet<'_>,
        position: Position,
        begin: u64,
    ) -> Result<Option<Position>, Failure> {
        let mut lines = Backward::new(self.file, begin, position.at);
        let mut skip = position.skip;
        while let Some(line) = lines.next()? {
            let (at, line_end) = (line.at, line.end);
            let here = Position { at: line_end, skip };
            if position.at - at > PARSED && line_end < position.at {
                return Ok(Some(here));
            }
            if let Some(taken) = sheet.take(&line, skip)? {
                return Ok(Some(Position {
                    at: line_end,
                    skip: skip + taken,
                }));
            }
            skip = 0;
        }
        Ok(None)
    }

    /// The prompt of a turn, and nothing that only looks like it.
    fn locate(&self, linked: &Linked) -> Result<Found, Failure> {
        let hooked = linked.hooked.max(self.begin);
        if hooked > self.end {
            return Err(HistoryRefusal::Pending.into());
        }
        let hooked = lines::next_beginning(self.file, hooked, self.end)?;
        // Only `agy` has written the prompt when its hook runs.
        let found = if self.harness == Harness::Agy {
            let mut lines = Backward::new(self.file, self.begin, hooked);
            self.first_prompt(|| {
                lines
                    .next()
                    .map(|line| line.map(|l| self.prompt_in(&l, hooked)))
            })?
        } else {
            let mut lines = Forward::new(self.file, hooked, self.end);
            self.first_prompt(|| {
                lines
                    .next()
                    .map(|line| line.map(|l| self.prompt_in(&l, hooked)))
            })?
        };
        let Some((found, prompt)) = found else {
            return Err(match self.harness {
                Harness::Agy => HistoryRefusal::TurnUnmapped.into(),
                _ => HistoryRefusal::Pending.into(),
            });
        };
        let is_it = prompt.is_persons
            && linked.unwrapped(&prompt.text).is_some()
            && (linked.native.is_none() || prompt.native == linked.native);
        if is_it {
            Ok(found)
        } else {
            Err(HistoryRefusal::TurnUnmapped.into())
        }
    }
    fn first_prompt(
        &self,
        mut next: impl FnMut() -> io::Result<Option<Result<Option<(Found, record::Prompt)>, Failure>>>,
    ) -> Result<Option<(Found, record::Prompt)>, Failure> {
        while let Some(line) = next()? {
            if let Some(prompt) = line? {
                return Ok(Some(prompt));
            }
        }
        Ok(None)
    }
    fn prompt_in(
        &self,
        line: &Line<'_>,
        from: u64,
    ) -> Result<Option<(Found, record::Prompt)>, Failure> {
        if line.at.abs_diff(from) > LOOKED_THROUGH || line.text.is_none() {
            return Err(HistoryRefusal::TooLarge.into());
        }
        match self.bound(line) {
            Bound::Unreadable => Err(HistoryRefusal::TurnUnmapped.into()),
            Bound::Nothing => Ok(None),
            Bound::Record(Record::Prompt(prompt)) => Ok(Some((
                Found {
                    at: line.at,
                    end: line.end,
                },
                prompt,
            ))),
            Bound::Record(_) => Ok(None),
        }
    }

    /// Reads the line only if it can say where a turn ends.
    fn bound(&self, line: &Line<'_>) -> Bound {
        let Some(text) = readable(line) else {
            return Bound::Unreadable;
        };
        if !record::may_bound(self.harness, text) {
            return Bound::Nothing;
        }
        record::parse(self.harness, self.conversation, text)
            .map_or(Bound::Unreadable, Bound::Record)
    }

    /// From its prompt up to the next one.
    fn turn(&self, linked: &Linked) -> Result<Turn, Failure> {
        let prompt = self.locate(linked)?;
        let mut turn = Turn {
            begin: prompt.at,
            end: self.end,
            closed: false,
            cut: false,
        };
        let is_native = |id: &String| Some(id) == linked.native.as_ref();
        let mut lines = Forward::new(self.file, prompt.end, self.end);
        while let Some(line) = lines.next()? {
            if line.end - prompt.end > LOOKED_THROUGH {
                return Err(HistoryRefusal::TooLarge.into());
            }
            let is_codex = self.harness == Harness::Codex;
            let next = match self.bound(&line) {
                Bound::Nothing => continue,
                // It could be a prompt.
                Bound::Unreadable => {
                    turn.cut = true;
                    true
                }
                Bound::Record(record) => match record {
                    // A person's prompt during a turn is of the same native turn.
                    Record::Prompt(next) if is_codex => next.native != linked.native,
                    Record::Begins(id) => !is_native(&id),
                    Record::Ends(id) if is_native(&id) => {
                        turn.closed = true;
                        turn.end = line.end;
                        return Ok(turn);
                    }
                    Record::Answer(answer) if !is_codex => {
                        turn.closed = answer.ends;
                        false
                    }
                    Record::Notice if !turn.closed => false,
                    Record::Prompt(_) | Record::Notice => {
                        // It came before onod saw the end, so the turn went on with it.
                        turn.cut = linked.until.is_none_or(|until| line.at < until);
                        true
                    }
                    _ => false,
                },
            };
            if next {
                turn.end = line.at;
                return Ok(turn);
            }
        }
        Ok(turn)
    }

    /// The turn that goes on at the beginning of a line, if it is one of those known.
    fn turn_over(&self, at: u64) -> Option<(Turn, &'a Linked)> {
        let after = self.linked.partition_point(|linked| linked.hooked <= at);
        // The prompt of `agy` is before the length that its hook found.
        let last = match self.harness {
            Harness::Agy => after + 1,
            _ => after,
        };
        let near = self.linked.get(..last.min(self.linked.len()))?;
        for linked in near.iter().rev().take(2) {
            let Ok(turn) = self.turn(linked) else {
                return None;
            };
            if turn.begin < at {
                return (at < turn.end).then_some((turn, linked));
            }
        }
        None
    }
}

/// Where the last prompt before `at` begins, or `at` if there is none near it. `agy` has
/// written the prompt when the first hook of a conversation runs.
pub fn last_prompt(harness: Harness, conversation: &str, file: &File, at: u64) -> io::Result<u64> {
    let length = file.metadata()?.len();
    let end = lines::last_end(file, 0, at.min(length))?;
    let mut lines = Backward::new(file, 0, end);
    while let Some(line) = lines.next()? {
        if end - line.at > LOOKED_THROUGH {
            break;
        }
        let text = readable(&line).filter(|text| record::may_bound(harness, text));
        let record = text.and_then(|text| record::parse(harness, conversation, text));
        if let Some(Record::Prompt(_)) = record {
            return Ok(line.at);
        }
    }
    Ok(at)
}

enum Bound {
    Unreadable,
    /// Nothing that matters for the end of a turn.
    Nothing,
    Record(Record),
}

fn readable<'l>(line: &Line<'l>) -> Option<&'l str> {
    std::str::from_utf8(line.text?).ok()
}

impl Linked {
    /// The message, if both lines of a pair are around all of the prompt.
    fn unwrapped<'t>(&self, prompt: &'t str) -> Option<&'t str> {
        let prompt = prompt.trim();
        let text = self
            .markers
            .iter()
            .find_map(|Markers { opening, closing }| {
                let rest = prompt.strip_prefix(opening.as_str())?;
                rest.strip_suffix(closing.as_str())
            })?;
        let text = text.strip_prefix('\n').unwrap_or(text);
        Some(text.strip_suffix('\n').unwrap_or(text))
    }
}

/// A page while it is being filled.
struct Sheet<'a> {
    transcript: &'a Transcript<'a>,
    /// The turn that was asked for.
    only: Option<&'a Linked>,
    from: HistoryEnd,
    limit: usize,
    turn_size: usize,
    left: usize,
    /// In the order in which they were read, as are the traces.
    drafts: Vec<Draft>,
    traces: Vec<Trace>,
    /// The end of the last line of the page in the file.
    top: u64,
    partial: bool,
}

impl Sheet<'_> {
    /// None if all of the line is on the page now. Otherwise the page is full, and this
    /// is how many of the line's items are on it besides those skipped.
    fn take(&mut self, line: &Line<'_>, skip: u32) -> Result<Option<u32>, Failure> {
        let source = self.transcript;
        let record = readable(line)
            .and_then(|text| record::parse(source.harness, source.conversation, text));
        let Some(record) = record else {
            self.partial = true;
            return Ok(None);
        };
        let (mut drafts, traces) = self.drafts_of(line.at, record)?;
        let is_backward = self.from == HistoryEnd::End;
        if is_backward {
            drafts.reverse();
        }
        let skip = usize::try_from(skip).map_err(io::Error::other)?;
        if skip > drafts.len() {
            return Err(HistoryRefusal::StaleCursor.into());
        }
        for (taken, draft) in (0..).zip(drafts.into_iter().skip(skip)) {
            if self.drafts.len() >= self.limit || !self.put(draft) {
                if taken > 0 {
                    self.traces.extend(traces);
                }
                return Ok(Some(taken));
            }
        }
        self.traces.extend(traces);
        Ok(None)
    }

    /// False if there is no room. One that is too large for a whole page is cut.
    fn put(&mut self, mut draft: Draft) -> bool {
        if draft.size > self.left {
            if !self.drafts.is_empty() {
                return false;
            }
            let (HistoryContent::User { text, truncated }
            | HistoryContent::Assistant { text, truncated }) = &mut draft.item.content
            else {
                return false;
            };
            let room = self.left.saturating_sub(draft.size - json(text));
            *text = cut(text, room, self.from).to_owned();
            *truncated = true;
            self.partial = true;
            draft.size = self.left;
        }
        self.left -= draft.size;
        self.drafts.push(draft);
        true
    }

    fn drafts_of(&self, at: u64, record: Record) -> Result<(Vec<Draft>, Vec<Trace>), Failure> {
        let source = self.transcript;
        match record {
            Record::Prompt(prompt) if prompt.is_persons => {
                let linked = self.proven(at, &prompt)?;
                let text = linked.and_then(|linked| linked.unwrapped(&prompt.text));
                let text = text.unwrap_or(&prompt.text);
                let message = linked.map(|linked| linked.message.clone());
                let mut draft = self.said(at, 0, text, |text| HistoryContent::User {
                    text,
                    truncated: false,
                });
                draft.size += message.as_ref().map_or(0, |id| SUBMISSION.max(json(id)));
                draft.item.message = message;
                Ok((vec![draft], vec![]))
            }
            Record::Aside(text) => {
                let draft = self.said(at, 0, &text, |text| HistoryContent::User {
                    text,
                    truncated: false,
                });
                Ok((vec![draft], vec![]))
            }
            Record::Answer(answer) => {
                let mut calls = vec![];
                let drafts = answer.blocks.into_iter().enumerate();
                let drafts = drafts
                    .map(|(nth, block)| match block {
                        Block::Text(text) => {
                            self.said(at, nth, &text, |text| HistoryContent::Assistant {
                                text,
                                truncated: false,
                            })
                        }
                        Block::Tool { name, status } => {
                            if status == Status::InOrder {
                                calls.push(nth);
                            }
                            let name = redact::redact(&name);
                            Draft {
                                at,
                                nth,
                                size: FIELDS + self.turn_size + json(&name),
                                status: Some(status),
                                item: source.item(
                                    at,
                                    nth,
                                    HistoryContent::Tool {
                                        name,
                                        status: ToolStatus::Unknown,
                                    },
                                ),
                            }
                        }
                    })
                    .collect();
                let mut traces = vec![Trace::Calls { at, calls }];
                if !answer.results.is_empty() {
                    traces.push(Trace::Results(answer.results));
                }
                Ok((drafts, traces))
            }
            Record::Results(results) => Ok((vec![], vec![Trace::Results(results)])),
            Record::Step(status) => Ok((vec![], vec![Trace::Step(status)])),
            _ => Ok((vec![], vec![])),
        }
    }

    fn said(
        &self,
        at: u64,
        nth: usize,
        text: &str,
        content: impl FnOnce(String) -> HistoryContent,
    ) -> Draft {
        let text = redact::redact(&without_assignment(text));
        Draft {
            at,
            nth,
            size: FIELDS + self.turn_size + json(&text),
            status: None,
            item: self.transcript.item(at, nth, content(text)),
        }
    }

    /// Whose prompt it is. Its text alone says nothing.
    fn proven(&self, at: u64, prompt: &record::Prompt) -> Result<Option<&Linked>, Failure> {
        let mut candidates = self.transcript.linked.iter().filter(|linked| {
            linked.unwrapped(&prompt.text).is_some()
                && self.only.is_none_or(|only| only.turn == linked.turn)
        });
        Ok(candidates.find(|linked| {
            let found = self.transcript.locate(linked);
            found.is_ok_and(|found| found.at == at)
        }))
    }

    fn finish(mut self, next: Option<Position>) -> Result<Page, Failure> {
        if self.from == HistoryEnd::End {
            self.drafts.reverse();
            self.traces.reverse();
        }
        self.settle_tools()?;
        self.name_turns();
        Ok(Page {
            items: self.drafts.into_iter().map(|draft| draft.item).collect(),
            next,
            partial: self.partial,
        })
    }

    /// The result of a call is in a later line, perhaps behind the page.
    fn settle_tools(&mut self) -> Result<(), Failure> {
        let source = self.transcript;
        let mut results = Results::default();
        for trace in &self.traces {
            results.add(trace);
        }
        let mut lines = Forward::new(source.file, self.top, source.end);
        while self.drafts.iter().any(|draft| results.lacks(draft)) {
            let Some(line) = lines.next()? else {
                break;
            };
            if line.end - self.top > RESULTS {
                break;
            }
            let record = readable(&line)
                .and_then(|text| record::parse(source.harness, source.conversation, text));
            match record {
                Some(Record::Answer(answer)) => {
                    results.add(&Trace::Calls {
                        at: line.at,
                        calls: vec![],
                    });
                    results.add(&Trace::Results(answer.results));
                }
                Some(Record::Results(found)) => results.add(&Trace::Results(found)),
                Some(Record::Step(status)) => results.add(&Trace::Step(status)),
                _ => {}
            }
        }
        for draft in &mut self.drafts {
            let found = results.of(draft);
            if let HistoryContent::Tool { status, .. } = &mut draft.item.content {
                *status = found.unwrap_or(ToolStatus::Unknown);
            }
        }
        Ok(())
    }

    fn name_turns(&mut self) {
        let source = self.transcript;
        if let Some(linked) = self.only {
            for draft in &mut self.drafts {
                draft.item.turn = Some(linked.turn.clone());
            }
            return;
        }
        let Some(first) = self.drafts.first() else {
            return;
        };
        let mut over = source.turn_over(first.at);
        for draft in &mut self.drafts {
            if let Some(message) = &draft.item.message {
                let linked = source.linked.iter().filter(|l| l.message == *message);
                let mut turns = linked.filter_map(|l| Some((source.turn(l).ok()?, l)));
                over = turns.find(|(turn, _)| turn.begin == draft.at);
            }
            if let Some((turn, linked)) = &over
                && (turn.begin..turn.end).contains(&draft.at)
            {
                draft.item.turn = Some(linked.turn.clone());
            }
        }
    }
}

#[derive(Default)]
struct Results {
    by_id: HashMap<String, ToolStatus>,
    by_place: HashMap<(u64, usize), ToolStatus>,
    /// The calls of the last answer that have no result yet, the next one last.
    waiting: Vec<(u64, usize)>,
}
impl Results {
    fn add(&mut self, trace: &Trace) {
        match trace {
            Trace::Calls { at, calls } => {
                self.waiting = calls.iter().rev().map(|nth| (*at, *nth)).collect();
            }
            Trace::Step(status) => {
                if let Some(call) = self.waiting.pop() {
                    self.by_place.insert(call, *status);
                }
            }
            Trace::Results(results) => self.by_id.extend(results.iter().cloned()),
        }
    }
    fn of(&self, draft: &Draft) -> Option<ToolStatus> {
        match draft.status.as_ref()? {
            Status::Known(status) => Some(*status),
            Status::Of(id) => self.by_id.get(id).copied(),
            Status::InOrder => self.by_place.get(&(draft.at, draft.nth)).copied(),
        }
    }
    fn lacks(&self, draft: &Draft) -> bool {
        match draft.status {
            Some(Status::InOrder) => self.waiting.contains(&(draft.at, draft.nth)),
            Some(_) => self.of(draft).is_none(),
            None => false,
        }
    }
}

impl Transcript<'_> {
    fn item(&self, at: u64, nth: usize, content: HistoryContent) -> HistoryItem {
        let mut id = Fnv(self.seed);
        id.add(&at.to_le_bytes());
        id.add(&(nth as u64).to_le_bytes());
        HistoryItem {
            id: format!("{:016x}", id.0),
            turn: None,
            message: None,
            content,
        }
    }
}

/// onod can type the assignment ahead of a message. It is the project's and not the
/// message's.
fn without_assignment(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("<ono-assignment revision=\"") {
        out.push_str(&rest[..at]);
        const CLOSE: &str = "</ono-assignment>";
        rest = match rest[at..].find(CLOSE) {
            Some(end) => &rest[at + end + CLOSE.len()..],
            None => "",
        };
        rest = rest.strip_prefix('\n').unwrap_or(rest);
    }
    out.push_str(rest);
    out
}

/// How many bytes a character takes inside a JSON string, in Rust and in JavaScript.
fn escaped(char: char) -> usize {
    match char {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        '\0'..'\u{20}' => 6,
        _ => char.len_utf8(),
    }
}
fn json(text: &str) -> usize {
    text.chars().map(escaped).sum()
}

/// As much as there is room for, from the end that was asked for.
fn cut(text: &str, room: usize, from: HistoryEnd) -> &str {
    let mut left = room;
    let mut fits = |char: char| {
        let size = escaped(char);
        let does = size <= left;
        left = if does { left - size } else { 0 };
        does
    };
    match from {
        HistoryEnd::Start => {
            let end = text.char_indices().find(|(_, char)| !fits(*char));
            &text[..end.map_or(text.len(), |(at, _)| at)]
        }
        HistoryEnd::End => {
            let begin = text.char_indices().rev().find(|(_, char)| !fits(*char));
            &text[begin.map_or(0, |(at, char)| at + char.len_utf8())..]
        }
    }
}

/// FNV-1a. It tells things apart and keeps nothing secret.
struct Fnv(u64);
impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}
impl Fnv {
    fn add(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

/// For whoever keeps a value of its own in a cursor.
pub fn fingerprint<'a>(parts: impl IntoIterator<Item = &'a str>) -> u64 {
    let mut hash = Fnv::default();
    for part in parts {
        hash.add(&(part.len() as u64).to_le_bytes());
        hash.add(part.as_bytes());
    }
    hash.0
}
