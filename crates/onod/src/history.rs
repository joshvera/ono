//! Reads one page of a session's transcript, for whoever the person lets. The page is
//! made here and kept nowhere.
use crate::{
    config::{self, Config, HistoryExport},
    daemon::Shared,
    delivery::{FileId, Source},
};
use ono_harnesses::{
    event::Harness,
    history::{
        Ending, Failure, HistoryEnd, HistoryItem, HistoryRead, HistoryRefusal, HistoryReply, Page,
        Position, Query, Snapshot, Transcript, fingerprint, last_prompt,
    },
};
use std::{
    fs::{File, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime},
};

/// How long to look again for the end of a turn. Claude Code took up to 21 ms.
const LOOK_FOR: Duration = Duration::from_millis(500);
const LOOK_AGAIN: Duration = Duration::from_millis(50);
const MOST_ITEMS: u32 = 200;
const LONGEST_CURSOR: usize = 512;
const VERSION: &str = "1";

/// The export is checked before and after, since a person can stop it meanwhile.
pub(crate) fn answer(shared: &Shared, state: &Path, read: &HistoryRead) -> HistoryReply {
    let is_allowed = || HistoryExport::load(state).allows(read.reader);
    let result = if is_allowed() {
        look(shared, state, read)
    } else {
        Err(HistoryRefusal::Denied)
    };
    let result = result.and_then(|found| {
        if !is_allowed() {
            return Err(HistoryRefusal::Denied);
        }
        // It may have been erased, or another account's by now.
        let engine = shared.engine().map_err(|_| HistoryRefusal::Unsupported)?;
        let session = engine.log().session(&read.session);
        if session.is_ok_and(|session| session.is_readable()) {
            Ok(found)
        } else {
            Err(HistoryRefusal::Unsupported)
        }
    });
    let id = read.id.clone();
    match result {
        Ok(Found {
            items,
            cursor,
            partial,
        }) => HistoryReply::Page {
            id,
            items,
            cursor,
            partial,
        },
        Err(reason) => HistoryReply::Refuse { id, reason },
    }
}

fn look(shared: &Shared, state: &Path, read: &HistoryRead) -> Result<Found, HistoryRefusal> {
    let cursor = read.cursor.as_deref().map(|text| {
        let cursor = Cursor::parse(text).filter(|cursor| cursor.args == args(read));
        cursor.ok_or(HistoryRefusal::StaleCursor)
    });
    let cursor = cursor.transpose()?;
    let config = Config::load(state).map_err(|_| HistoryRefusal::Denied)?;
    let deadline = Instant::now() + LOOK_FOR;
    loop {
        let source = {
            let engine = shared.engine().map_err(|_| HistoryRefusal::Unsupported)?;
            let session = engine.log().session(&read.session);
            let session = session.map_err(|_| HistoryRefusal::Unsupported)?;
            let part = cursor.as_ref().map(|cursor| cursor.part);
            session.source(read.turn.as_deref(), part, Instant::now())?
        };
        let home = std::env::home_dir();
        let roots = roots(&source, &config, home.as_deref());
        match page(&source, &roots, read, cursor.as_ref()) {
            Ok(found) => return Ok(found),
            Err(Failure::Refused(HistoryRefusal::Pending)) if Instant::now() < deadline => {
                thread::sleep(LOOK_AGAIN);
            }
            Err(Failure::Refused(refusal)) => return Err(refusal),
            // The file changed while it was read.
            Err(Failure::Io(_)) if cursor.is_some() => return Err(HistoryRefusal::StaleCursor),
            Err(Failure::Io(error)) => {
                if let Ok(mut engine) = shared.engine() {
                    let id = &read.session;
                    engine.note(&format!(
                        "cannot read the transcript of session {id}: {error}"
                    ));
                }
                return Err(HistoryRefusal::Unsupported);
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Found {
    items: Vec<HistoryItem>,
    cursor: Option<String>,
    partial: bool,
}

/// Where this harness writes its transcripts. A hook could name any file.
fn roots(source: &Source, config: &Config, home: Option<&Path>) -> Vec<PathBuf> {
    let harness = source.harness;
    let directories = match &source.config_dir {
        Some(directory) => vec![directory.clone()],
        // A person started it, with the usual directory or the one that ono has hooks in.
        None => {
            let own = home.map(|home| match harness {
                Harness::Claude => home.join(".claude"),
                Harness::Codex => home.join(".codex"),
                Harness::Agy | Harness::Pi => home.to_owned(),
            });
            let known = config.harnesses.get(config::name(harness));
            own.into_iter()
                .chain(known.map(|known| known.config_dir.clone()))
                .collect()
        }
    };
    let below = match harness {
        Harness::Claude => "projects",
        Harness::Codex => "sessions",
        Harness::Agy => ".gemini",
        Harness::Pi => ".pi/agent/sessions",
    };
    directories.iter().map(|dir| dir.join(below)).collect()
}

/// None if the harness has not written it yet.
fn open(path: &Path, roots: &[PathBuf]) -> io::Result<Option<File>> {
    let missing = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
    let outside = || io::Error::other("it is not in the harness's directory");
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(outside());
    };
    let parent = match parent.canonicalize() {
        Err(error) if missing(&error) => return Ok(None),
        parent => parent?,
    };
    let mut roots = roots.iter().filter_map(|root| root.canonicalize().ok());
    if !roots.any(|root| parent.starts_with(root)) {
        return Err(outside());
    }
    match open_file(&parent.join(name)) {
        Err(error) if missing(&error) => Ok(None),
        file => file.map(Some),
    }
}

/// When the transcript that the session writes now was last written. None if there is none
/// yet, or it is not where this harness has them.
pub(crate) fn last_written(source: &Source, config: &Config) -> Option<SystemTime> {
    let roots = roots(source, config, std::env::home_dir().as_deref());
    let file = open(&source.part.path, &roots).ok()??;
    file.metadata().ok()?.modified().ok()
}

pub(crate) fn open_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        // Neither a link nor something that waits for a writer.
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("it is no regular file"));
    }
    Ok(file)
}

fn page(
    source: &Source,
    roots: &[PathBuf],
    read: &HistoryRead,
    cursor: Option<&Cursor>,
) -> Result<Found, Failure> {
    let part = &source.part;
    let is_older_left = source.turn.is_none() && source.number > 0;
    let Some(file) = open(&part.path, roots)? else {
        return match (cursor, source.turn) {
            (Some(_), _) => Err(HistoryRefusal::StaleCursor.into()),
            (None, Some((_, Ending::Fresh))) => Err(HistoryRefusal::Pending.into()),
            (None, Some(_)) => Err(HistoryRefusal::TurnUnmapped.into()),
            (None, None) => Ok(Found {
                items: vec![],
                cursor: None,
                partial: is_older_left,
            }),
        };
    };
    let id = FileId::from(&file.metadata()?);
    if cursor.is_some_and(|cursor| cursor.file != id) {
        return Err(HistoryRefusal::StaleCursor.into());
    }
    if part.file.is_some_and(|known| known != id) {
        return Err(HistoryRefusal::Unsupported.into());
    }
    let begin = if part.behind_prompt {
        last_prompt(source.harness, &part.conversation, &file, part.begin)?
    } else {
        part.begin
    };
    let range = (begin, part.end);
    let (conversation, linked) = (part.conversation.as_str(), &source.linked);
    let mut transcript = Transcript::open(
        source.harness,
        conversation,
        &part.path,
        &file,
        range,
        linked,
    )?;
    let snapshot = match cursor {
        Some(cursor) => {
            transcript = transcript.at(cursor.snapshot)?;
            cursor.snapshot
        }
        None => transcript.snapshot()?,
    };
    let turn = source.turn.and_then(|(place, ending)| {
        let linked = source.linked.get(place)?;
        Some((linked, ending))
    });
    let limit = read.limit.clamp(1, MOST_ITEMS);
    let Page {
        items,
        next,
        partial,
    } = transcript.read(&Query {
        turn,
        from: read.from,
        position: cursor.map(|cursor| cursor.position),
        limit: usize::try_from(limit).map_err(io::Error::other)?,
    })?;
    let next = next.map(|position| Cursor {
        args: args(read),
        part: source.number,
        file: id,
        snapshot,
        position,
    });
    Ok(Found {
        items,
        partial: partial || next.is_none() && is_older_left,
        cursor: next.map(|cursor| cursor.to_string()),
    })
}

/// What has to stay the same from page to page.
fn args(read: &HistoryRead) -> u64 {
    let from = match read.from {
        HistoryEnd::Start => "start",
        HistoryEnd::End => "end",
    };
    let turn = read.turn.as_deref();
    let is_turn = if turn.is_some() { "turn" } else { "session" };
    fingerprint([&read.session, is_turn, turn.unwrap_or_default(), from])
}

/// Where a page ended. It is not signed: a made-up one gets no line that a plain read
/// would not. It names a part by its number and never a path.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cursor {
    args: u64,
    part: usize,
    file: FileId,
    snapshot: Snapshot,
    position: Position,
}
impl std::fmt::Display for Cursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            args,
            part,
            file,
            snapshot,
            position,
        } = self;
        write!(f, "{VERSION}-{args:x}-{part:x}-")?;
        write!(f, "{:x}-{:x}-", file.device, file.inode)?;
        write!(f, "{:x}-{:x}-", snapshot.end, snapshot.hash)?;
        write!(f, "{:x}-{:x}", position.at, position.skip)
    }
}
impl Cursor {
    fn parse(text: &str) -> Option<Self> {
        if text.len() > LONGEST_CURSOR {
            return None;
        }
        let mut fields = text.strip_prefix(VERSION)?.strip_prefix('-')?.split('-');
        let mut next = || {
            let field = fields.next()?;
            let is_hex = field.bytes().all(|b| b.is_ascii_hexdigit());
            u64::from_str_radix(field, 16).ok().filter(|_| is_hex)
        };
        let cursor = Self {
            args: next()?,
            part: usize::try_from(next()?).ok()?,
            file: FileId {
                device: next()?,
                inode: next()?,
            },
            snapshot: Snapshot {
                end: next()?,
                hash: next()?,
            },
            position: Position {
                at: next()?,
                skip: u32::try_from(next()?).ok()?,
            },
        };
        fields.next().is_none().then_some(cursor)
    }
}
