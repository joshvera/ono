//! Runs the engine: one thread for Rex and the deadlines, one per connection to
//! the socket. The engine's lock puts everything in one order.
use crate::{
    caller,
    engine::{Action, Engine, HostCommand, Next, Question, Settings, Told, new_id},
    ipc::{self, Receiver, Request, Response},
    worker::{self, WorkerStatus},
};
use ono_harnesses::event::{Event, HostReport};
use ono_rex::MuxDriver;
use std::{
    collections::BTreeMap,
    fs::{self, Permissions},
    io::{self, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

mod restart;

/// How long a hook waits for its tab to become known. It still has to be
/// answered within a second.
const UNKNOWN_TAB: Duration = Duration::from_millis(300);
/// How long the worker may take to answer `ono settle`. Less than `ono` waits.
const WORKER_ANSWERS: Duration = Duration::from_secs(10);

pub(crate) struct Shared {
    engine: Mutex<Engine>,
    /// Told after every step, for those who watch the log.
    changed: Condvar,
    /// The same for the connection to the worker, which waits on its socket too.
    waker: UnixStream,
    /// Why the daemon stops, once it does.
    stopped: Mutex<Option<io::Result<()>>>,
    stopping: Condvar,
    socket: PathBuf,
}

impl Shared {
    /// And the other end of the waker.
    pub(crate) fn new(engine: Engine, socket: PathBuf) -> io::Result<(Self, UnixStream)> {
        let (waker, woken) = UnixStream::pair()?;
        waker.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        let shared = Self {
            engine: Mutex::new(engine),
            changed: Condvar::new(),
            waker,
            stopped: Mutex::new(None),
            stopping: Condvar::new(),
            socket,
        };
        Ok((shared, woken))
    }

    /// A step that panicked may have left half a decision in memory, never on
    /// disk. Whoever comes next stops the daemon instead of building on it.
    pub(crate) fn engine(&self) -> io::Result<MutexGuard<'_, Engine>> {
        let engine = self
            .engine
            .lock()
            .map_err(|_| io::Error::other("onod failed in the middle of a step"))?;
        // Another onod may have the state directory already.
        if self.is_stopping() {
            return Err(io::Error::other("onod stops"));
        }
        Ok(engine)
    }
    /// Lets others at the engine until something has changed, or for `limit`.
    fn wait_for_change(&self, limit: Duration) -> io::Result<()> {
        let engine = self.engine()?;
        let _ = self
            .changed
            .wait_timeout(engine, limit)
            .map_err(|_| io::Error::other("onod failed in the middle of a step"))?;
        Ok(())
    }
    fn announce(&self) {
        self.changed.notify_all();
        // If it is full, there is enough to wake up for already.
        let _ = (&self.waker).write(&[0]);
    }
    pub(crate) fn set_worker(&self, status: WorkerStatus) -> io::Result<()> {
        self.engine()?.set_worker(status);
        Ok(())
    }
    fn stop(&self, why: io::Result<()>) {
        let mut stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        stopped.get_or_insert(why);
        self.stopping.notify_all();
        self.announce();
    }
    pub(crate) fn is_stopping(&self) -> bool {
        self.stopped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

pub struct Daemon {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl Daemon {
    pub fn start(settings: Settings) -> io::Result<Self> {
        let state = &settings.state;
        fs::create_dir_all(state)?;
        fs::set_permissions(state, Permissions::from_mode(0o700))?;
        let socket = ipc::socket(state);
        let engine = Engine::open(settings.clone())?;
        // The log's lock says that no other daemon uses this directory.
        match fs::remove_file(&socket) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let listener = UnixListener::bind(&socket)?;
        fs::set_permissions(&socket, Permissions::from_mode(0o600))?;
        let (shared, woken) = Shared::new(engine, socket)?;
        let shared = Arc::new(shared);
        let run = |f: fn(&Arc<Shared>)| {
            let shared = Arc::clone(&shared);
            thread::spawn(move || f(&shared))
        };
        let threads = vec![run(follow), {
            let shared = Arc::clone(&shared);
            thread::spawn(move || accept(&shared, &listener))
        }];
        // Nobody waits for these two. They can be in the middle of a handshake, and once
        // onod stops they can change nothing.
        {
            let (shared, settings) = (Arc::clone(&shared), settings.clone());
            thread::spawn(move || {
                worker::history::run(&shared, &settings.state, &settings.approvals);
            });
        }
        {
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                worker::run(&shared, &settings.state, &settings.approvals, &woken);
            });
        }
        Ok(Self { shared, threads })
    }

    /// What the worker's messages do. Nothing on the local socket gets here.
    pub fn with<T>(&self, f: impl FnOnce(&mut Engine) -> io::Result<T>) -> io::Result<T> {
        change(&self.shared, f)
    }

    /// None if it is not known yet whether a tab opened, or has closed and not only
    /// moved. Repeat the command until there is an answer. It opens nothing twice.
    pub fn command(&self, command: &HostCommand) -> io::Result<Option<HostReport>> {
        carry_out(&self.shared, command, || true)
    }

    /// Returns when the disk fails or a step panics. launchd then starts onod again.
    pub fn wait(&self) -> io::Result<()> {
        let mut stopped = self
            .shared
            .stopped
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(why) = stopped.take() {
                *stopped = Some(Ok(()));
                return why;
            }
            stopped = self
                .shared
                .stopping
                .wait(stopped)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.shared.stop(Ok(()));
        // Wakes the thread that waits for connections.
        let _ = UnixStream::connect(&self.shared.socket);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        // Whoever is still being served can change nothing from here on.
        let engine = self.shared.engine.lock();
        let _ = engine.unwrap_or_else(PoisonError::into_inner).close();
    }
}

fn follow(shared: &Arc<Shared>) {
    while !shared.is_stopping() {
        let step = shared.engine().and_then(|mut engine| engine.step());
        shared.announce();
        match step {
            Ok((Some(queue), wait)) => queue.wait(wait),
            Ok((None, wait)) => thread::sleep(wait),
            Err(error) => shared.stop(Err(error)),
        }
    }
}

fn accept(shared: &Arc<Shared>, listener: &UnixListener) {
    for stream in listener.incoming() {
        if shared.is_stopping() {
            return;
        }
        // Out of files, perhaps. Connections that end make room.
        let Ok(stream) = stream else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        let shared = Arc::clone(shared);
        thread::spawn(move || {
            if let Err(error) = serve(&shared, &stream)
                && let Ok(mut engine) = shared.engine()
            {
                engine.note(&format!("a connection failed: {error}"));
            }
        });
    }
}

fn serve(shared: &Arc<Shared>, stream: &UnixStream) -> io::Result<()> {
    let caller = caller::connected(stream)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let Some(request) = Receiver::new(stream).receive()? else {
        return Ok(());
    };
    match request {
        Request::Hook {
            harness,
            event,
            payload,
        } => {
            let deadline = Instant::now() + UNKNOWN_TAB;
            while shared.engine()?.may_know_soon(caller) {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                shared.wait_for_change(left)?;
            }
            let answer = change(shared, |engine| {
                engine.hook(caller, harness, &event, payload.as_bytes())
            })?;
            let response = if answer.is_early {
                // Pi takes an empty answer for a sign that onod has heard of a compaction.
                Response::Error {
                    message: "onod does not know this tab yet".into(),
                }
            } else {
                Response::Hook {
                    output: answer.output.clone(),
                }
            };
            ipc::send(stream, &response)?;
            change(shared, |engine| engine.answered(&answer))
        }
        Request::Open { request, open } => {
            let session = new_id()?;
            let command = HostCommand {
                request,
                session,
                action: Action::Open(open),
            };
            let report = carry_out(shared, &command, || true)?;
            let response = match report {
                Some(HostReport::HostResult {
                    session, result, ..
                }) => Response::Opened { session, result },
                Some(_) => Response::Error {
                    message: "unexpected answer".into(),
                },
                None => Response::Error {
                    message: format!(
                        "Rex did not say whether the tab opened. onod is finding out: see {} in `ono ls`",
                        command.session
                    ),
                },
            };
            ipc::send(stream, &response)
        }
        Request::RestartPlan { targets } => {
            let sessions = restart::plan(shared, &targets, caller)?;
            ipc::send(stream, &Response::RestartPlan { sessions })
        }
        Request::Restart { approval, wait_s } => {
            let wait = Duration::from_secs(wait_s);
            restart::run(shared, stream, caller, &approval, wait)
        }
        Request::Focus { session } => {
            let found = shared.engine()?.focusing(&session);
            let focused =
                found.and_then(|(driver, tab)| driver.focus(&tab).map_err(|e| e.to_string()));
            let response = match focused {
                Ok(()) => Response::Done,
                Err(message) => Response::Error { message },
            };
            ipc::send(stream, &response)
        }
        Request::Strays { session } => {
            let strays = shared.engine()?.strays(&session);
            let tabs = strays.and_then(|s| s.list().map_err(|e| e.to_string()));
            let response = match tabs {
                Ok(tabs) => Response::Strays { tabs },
                Err(message) => Response::Error { message },
            };
            ipc::send(stream, &response)
        }
        Request::NoTab { session, shown } => {
            let strays = shared.engine()?.strays(&session);
            let tabs = strays.and_then(|s| s.list().map_err(|e| e.to_string()));
            let known = |tab: &str| shown.iter().any(|s| s.tab == tab);
            let settled = match tabs {
                Ok(tabs) if tabs.iter().any(|t| !known(&t.tab)) => {
                    Err("another tab has appeared, so look again".into())
                }
                Ok(_) => change(shared, |engine| engine.settle_without_tab(&session))?,
                Err(message) => Err(message),
            };
            let response = match settled {
                Ok(()) => Response::Done,
                Err(message) => Response::Error { message },
            };
            ipc::send(stream, &response)
        }
        Request::Undecided { session } => {
            let told = ask_worker(shared, stream, Question::Prompts { session })?;
            let response = match told {
                Ok(Told::Prompts(prompts)) => Response::Undecided { prompts },
                Ok(Told::Settled | Told::Restart(_)) => Response::Done,
                Err(message) => Response::Error { message },
            };
            ipc::send(stream, &response)
        }
        Request::Settle { settle } => {
            let approved = shared.engine()?.approved(&settle);
            let response = match approved {
                None => Response::NotApproved,
                Some(decide) => match ask_worker(shared, stream, decide)? {
                    Ok(_) => Response::Done,
                    Err(message) => Response::Error { message },
                },
            };
            ipc::send(stream, &response)
        }
        Request::Adopt {
            session,
            name,
            emoji,
        } => {
            let session = match session {
                Some(session) => Ok(session),
                None => shared.engine()?.agent_of(caller),
            };
            let adopted = match session {
                Ok(session) => adopt(shared, stream, &session, name, emoji)?.map(|()| session),
                Err(message) => Err(message),
            };
            let response = match adopted {
                Ok(session) => Response::Adopted { session },
                Err(message) => Response::Error { message },
            };
            ipc::send(stream, &response)
        }
        Request::List => {
            let sessions = shared.engine()?.sessions();
            ipc::send(stream, &Response::Sessions { sessions })
        }
        Request::Status => {
            let status = shared.engine()?.status();
            ipc::send(stream, &Response::Status { status })
        }
        Request::Watch { session, all } => watch(shared, stream, session.as_deref(), all),
    }
}

/// Until the worker has registered the agent and onod has drawn the line, or one of the
/// two is not going to happen.
fn adopt(
    shared: &Shared,
    stream: &UnixStream,
    session: &str,
    name: Option<String>,
    emoji: Option<String>,
) -> io::Result<Result<(), String>> {
    wait_for_hello(shared)?;
    let asked = change(shared, |engine| engine.ask_to_adopt(session, name, emoji))?;
    let request = match asked {
        Ok(request) => request,
        Err(message) => return Ok(Err(message)),
    };
    if let Some(result) = wait_for(shared, stream, None, |engine| engine.asked(&request))? {
        return Ok(result);
    }
    shared.engine()?.forget_ask(&request);
    Ok(Err("nobody waits for it".into()))
}

/// For `ono settle`.
fn ask_worker(
    shared: &Shared,
    stream: &UnixStream,
    question: Question,
) -> io::Result<Result<Told, String>> {
    wait_for_hello(shared)?;
    let late = match question {
        Question::Prompts { .. } | Question::Restart { .. } => {
            "the worker did not answer in time: run this again"
        }
        Question::Decide(_) => {
            "the worker did not answer in time, so it is not known whether the prompt was settled: run this again"
        }
    };
    let request = match change(shared, |engine| engine.pose(question))? {
        Ok(request) => request,
        Err(message) => return Ok(Err(message)),
    };
    let limit = Some(WORKER_ANSWERS);
    if let Some(told) = wait_for(shared, stream, limit, |engine| engine.told(&request))? {
        return Ok(told);
    }
    shared.engine()?.forget_question(&request);
    Ok(Err(late.into()))
}

/// A worker may still say what it knows.
fn wait_for_hello(shared: &Shared) -> io::Result<()> {
    while shared.engine()?.awaits_hello() {
        shared.wait_for_change(Duration::from_millis(100))?;
    }
    Ok(())
}

/// None once the caller has gone, or after `limit`.
fn wait_for<T>(
    shared: &Shared,
    stream: &UnixStream,
    limit: Option<Duration>,
    mut answer: impl FnMut(&mut Engine) -> Option<T>,
) -> io::Result<Option<T>> {
    let began = Instant::now();
    stream.set_nonblocking(true)?;
    let answer = loop {
        if let Some(answer) = answer(&mut *shared.engine()?) {
            break Some(answer);
        }
        if gone(stream) || limit.is_some_and(|limit| began.elapsed() >= limit) {
            break None;
        }
        shared.wait_for_change(Duration::from_millis(200))?;
    };
    stream.set_nonblocking(false)?;
    Ok(answer)
}

/// Rex may take seconds to answer, so the engine's lock is not held meanwhile.
///
/// None if the outcome is not known yet, see `Daemon::command`, or if the command is no
/// longer `wanted` before it has begun.
pub(crate) fn carry_out(
    shared: &Shared,
    command: &HostCommand,
    wanted: impl Fn() -> bool,
) -> io::Result<Option<HostReport>> {
    loop {
        let next = change(shared, |engine| {
            if wanted() {
                engine.begin(command)
            } else {
                Ok(Next::Unknown)
            }
        })?;
        match next {
            Next::Done(report) => return Ok(Some(report)),
            Next::Unknown => return Ok(None),
            Next::Wait => shared.wait_for_change(Duration::from_millis(100))?,
            Next::Rex(work) => {
                let finished = work.run();
                return change(shared, |engine| engine.complete(finished));
            }
        }
    }
}

/// An error here is about the disk, so the daemon cannot go on with it.
pub(crate) fn change<T>(
    shared: &Shared,
    f: impl FnOnce(&mut Engine) -> io::Result<T>,
) -> io::Result<T> {
    let result = f(&mut *shared.engine()?);
    shared.announce();
    if let Err(error) = &result {
        shared.stop(Err(io::Error::new(error.kind(), error.to_string())));
    }
    result
}

fn watch(shared: &Shared, stream: &UnixStream, only: Option<&str>, all: bool) -> io::Result<()> {
    // By session, where its log began and the last event of it.
    type Seen = BTreeMap<String, (u64, u32)>;
    let mut seen = Seen::new();
    let fresh = |engine: &Engine, seen: &mut Seen| -> Vec<Event> {
        let mut events = Vec::new();
        for session in engine.log().sessions() {
            if only.is_some_and(|id| id != session.id()) {
                continue;
            }
            let (line, last) = seen.entry(session.id().to_owned()).or_default();
            if *line != session.line() {
                (*line, *last) = (session.line(), 0);
            }
            for event in session.events().iter().filter(|e| e.sequence > *last) {
                events.push(event.clone());
            }
            *last = session.events().back().map_or(*last, |e| e.sequence);
        }
        events
    };
    let mut engine = shared.engine()?;
    if only.is_some_and(|id| engine.log().session(id).is_err()) {
        drop(engine);
        let message = "there is no such session".into();
        return ipc::send(stream, &Response::Error { message });
    }
    if !all {
        fresh(&engine, &mut seen);
    }
    stream.set_nonblocking(true)?;
    while !shared.is_stopping() {
        let mut events = fresh(&engine, &mut seen);
        if events.is_empty() {
            (engine, _) = shared
                .changed
                .wait_timeout(engine, Duration::from_secs(1))
                .map_err(|_| io::Error::other("onod failed in the middle of a step"))?;
            events = fresh(&engine, &mut seen);
        }
        drop(engine);
        // Nothing more is said on this connection, so anything to read is its end.
        if gone(stream) {
            return Ok(());
        }
        stream.set_nonblocking(false)?;
        for event in events {
            ipc::send(stream, &Response::Event { event })?;
        }
        stream.set_nonblocking(true)?;
        engine = shared.engine()?;
    }
    Ok(())
}

fn gone(mut stream: &UnixStream) -> bool {
    match io::Read::read(&mut stream, &mut [0]) {
        Ok(_) => true,
        Err(e) => e.kind() != io::ErrorKind::WouldBlock,
    }
}

fn default_rex_dir(home: &Path) -> PathBuf {
    if cfg!(target_vendor = "apple") {
        home.join("Library/Application Support/rex")
    } else {
        home.join(".local/state/rex")
    }
}

/// The default Rex server socket for `home`.
pub fn default_rex(home: &Path) -> PathBuf {
    default_rex_dir(home).join("server.sock")
}

/// Refuses the server that people and Axo use. Until cutover onod may only work
/// on one of its own (RFD 0001's checklist, "Rules while both exist").
pub fn allowed_rex(socket: &Path, home: &Path) -> Result<(), String> {
    let default = default_rex_dir(home);
    if !socket.is_absolute() {
        return Err(format!("{} is not an absolute path", socket.display()));
    }
    let resolve = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let parent = resolve(socket.parent().unwrap_or(socket));
    if parent.starts_with(resolve(&default)) || resolve(socket).starts_with(resolve(&default)) {
        return Err(format!(
            "{} is the default Rex server, which Axo still watches",
            socket.display()
        ));
    }
    Ok(())
}

/// How `onod` and `ono daemon run` start. Returns only when something failed.
pub fn run(settings: Settings, home: &Path) -> io::Result<()> {
    run_with_default_rex(settings, home, false)
}

/// Starts `onod`, optionally allowing the default Rex server after cutover.
pub fn run_with_default_rex(
    settings: Settings,
    home: &Path,
    allow_default: bool,
) -> io::Result<()> {
    if !allow_default {
        allowed_rex(&settings.rex, home).map_err(io::Error::other)?;
    } else if !settings.rex.is_absolute() {
        return Err(io::Error::other(format!(
            "{} is not an absolute path",
            settings.rex.display()
        )));
    }
    Daemon::start(settings)?.wait()
}
