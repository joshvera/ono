//! The second connection to `ono-worker`, only for reading transcripts. It is there also
//! while the person has turned them off, so that the worker can tell that from a machine
//! that is away. It shares nothing with the first one, so that whatever happens here,
//! supervision does not notice.
use crate::{
    config::HistoryExport,
    daemon::Shared,
    history,
    worker::{
        Backoff,
        connection::{self, Beat, End, Pulse, Socket},
        drain,
        link::{Approvals, Link},
        usable,
    },
};
use ono_harnesses::history::{HistoryRefusal, HistoryReply, HistoryRequest};
use std::{
    io::{self, Write},
    os::unix::net::UnixStream,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::Message;

const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// How soon the worker hears that a person has changed who may read.
const CHECK_EXPORT: Duration = Duration::from_secs(5);
/// How many reads run at once.
const READERS: usize = 4;

/// Runs until the daemon stops.
pub(crate) fn run(shared: &Arc<Shared>, state: &Path, approvals: &Approvals) {
    let mut backoff = Backoff::new();
    // Another onod has this host's name, or the last try failed.
    let mut resting: Option<(Link, Option<Instant>)> = None;
    let mut told = String::new();
    while !shared.is_stopping() {
        let link = usable(state, approvals).ok().flatten();
        let Some((link, export)) = link.zip(HistoryExport::said(state)) else {
            resting = None;
            thread::sleep(LOOK_AGAIN);
            continue;
        };
        let rests = resting.as_ref().is_some_and(|(old, until)| {
            *old == link && until.is_none_or(|until| Instant::now() < until)
        });
        if rests {
            thread::sleep(LOOK_AGAIN.min(connection::FIRST_LOOK));
            continue;
        }
        let began = Instant::now();
        let still_linked = || usable(state, approvals).is_ok_and(|l| l.as_ref() == Some(&link));
        let end = match connection::connect(&link, link.worker.history(&link.host), None) {
            Ok(_) if !still_linked() => End::Relinked,
            Ok(socket) => {
                told.clear();
                note_export(shared, export);
                serve(shared, state, socket, export, still_linked)
            }
            Err(reason) => End::Lost(reason),
        };
        let (reason, until) = match end {
            End::Stopping => return,
            End::Relinked => {
                resting = None;
                continue;
            }
            End::Replaced => ("another onod has this host's name".to_owned(), None),
            End::Lost(reason) => {
                let wait = backoff.after(began.elapsed());
                (reason, Some(Instant::now() + wait))
            }
        };
        if told != reason {
            note(shared, &format!("no connection for transcripts: {reason}"));
            told = reason;
        }
        resting = Some((link, until));
    }
}

fn note(shared: &Shared, line: &str) {
    if let Ok(mut engine) = shared.engine() {
        engine.note(line);
    }
}

fn note_export(shared: &Shared, export: HistoryExport) {
    note(
        shared,
        if export.is_off() {
            "transcripts are not exported"
        } else {
            "transcripts can be read through the worker"
        },
    );
}

/// One of the few reads that may run at once.
struct Reader(Arc<AtomicUsize>);
impl Reader {
    fn new(running: &Arc<AtomicUsize>) -> Option<Self> {
        let more = |count| (count < READERS).then_some(count + 1);
        let started = running.try_update(Ordering::AcqRel, Ordering::Acquire, more);
        started.ok().map(|_| Self(Arc::clone(running)))
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Reading {
    shared: Arc<Shared>,
    state: std::path::PathBuf,
    running: Arc<AtomicUsize>,
    replies: mpsc::Sender<HistoryReply>,
    waker: Arc<UnixStream>,
}
impl Reading {
    /// Never waits. The answer comes through `replies`, if anybody still listens then.
    fn begin(&self, request: HistoryRequest) {
        let HistoryRequest::Read(read) = request;
        let Some(reader) = Reader::new(&self.running) else {
            let reason = HistoryRefusal::Busy;
            let _ = self.replies.send(HistoryReply::Refuse {
                id: read.id,
                reason,
            });
            return;
        };
        let (shared, state) = (Arc::clone(&self.shared), self.state.clone());
        let (replies, waker) = (self.replies.clone(), Arc::clone(&self.waker));
        thread::spawn(move || {
            let reply = history::answer(&shared, &state, &read);
            // Whoever has the answer may ask again at once.
            drop(reader);
            if replies.send(reply).is_ok() {
                // If it is full, there is enough to wake up for already.
                let _ = (&*waker).write(&[0]);
            }
        });
    }
}

fn pair() -> io::Result<(UnixStream, UnixStream)> {
    let (waker, woken) = UnixStream::pair()?;
    waker.set_nonblocking(true)?;
    woken.set_nonblocking(true)?;
    Ok((waker, woken))
}

fn hello(export: HistoryExport) -> HistoryReply {
    HistoryReply::Hello {
        viewer: export.viewer,
        mcp: export.mcp,
    }
}

fn serve(
    shared: &Arc<Shared>,
    state: &Path,
    mut socket: Socket,
    export: HistoryExport,
    still_linked: impl Fn() -> bool,
) -> End {
    let (waker, woken) = match pair() {
        Ok(pair) => pair,
        Err(error) => return End::Lost(error.to_string()),
    };
    let (replies, answers) = mpsc::channel();
    let _ = replies.send(hello(export));
    let reading = Reading {
        shared: Arc::clone(shared),
        state: state.to_owned(),
        running: Arc::default(),
        replies,
        waker: Arc::new(waker),
    };
    let end = talk(
        &reading,
        &mut socket,
        &woken,
        &answers,
        export,
        still_linked,
    );
    if !matches!(end, End::Lost(_) | End::Replaced) {
        socket.close();
    }
    end
}

fn talk(
    reading: &Reading,
    socket: &mut Socket,
    woken: &UnixStream,
    answers: &mpsc::Receiver<HistoryReply>,
    mut export: HistoryExport,
    still_linked: impl Fn() -> bool,
) -> End {
    let mut pulse = Pulse::new(Instant::now());
    let (mut looked, mut checked) = (Instant::now(), Instant::now());
    loop {
        drain(woken);
        if reading.shared.is_stopping() {
            return End::Stopping;
        }
        if looked.elapsed() >= LOOK_AGAIN {
            looked = Instant::now();
            if !still_linked() {
                return End::Relinked;
            }
        }
        if checked.elapsed() >= CHECK_EXPORT {
            checked = Instant::now();
            let Some(now) = HistoryExport::said(&reading.state) else {
                note(&reading.shared, "transcripts are not exported any more");
                return End::Relinked;
            };
            if now != export {
                if now.is_off() != export.is_off() {
                    note_export(&reading.shared, now);
                }
                export = now;
                let _ = reading.replies.send(hello(export));
            }
        }
        let wait = match pulse.beat(Instant::now()) {
            Beat::Dead => return End::Lost("it stopped answering".into()),
            Beat::Wait(wait) => wait.min(LOOK_AGAIN),
            Beat::Ping => {
                if let Err(error) = socket.write(Message::text("ping")) {
                    return End::Lost(error);
                }
                Duration::ZERO
            }
        };
        let blocked = match say(socket, answers) {
            Ok(blocked) => blocked,
            Err(reason) => return End::Lost(reason),
        };
        let heard = socket.hear(|text| {
            if text != "pong" {
                match serde_json::from_str(text) {
                    Ok(request) => reading.begin(request),
                    Err(_) => note(&reading.shared, "cannot read a request for a transcript"),
                }
            }
            Ok(())
        });
        match heard {
            Ok(true) => pulse.heard(),
            Ok(false) => {}
            Err(end) => return end,
        }
        if let Err(error) = socket.wait(blocked, woken, wait) {
            return End::Lost(error.to_string());
        }
    }
}

/// Whether something could not be sent yet.
fn say(socket: &mut Socket, answers: &mpsc::Receiver<HistoryReply>) -> Result<bool, String> {
    while let Ok(reply) = answers.try_recv() {
        let text = serde_json::to_string(&reply).map_err(|e| e.to_string())?;
        socket.write(Message::text(text))?;
    }
    socket.flush()
}
