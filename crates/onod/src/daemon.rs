//! Runs the engine: one thread for Rex and the deadlines, one per connection to
//! the socket. The engine's lock puts everything in one order.
use crate::{
    caller,
    engine::{Action, Engine, HostCommand, Settings, new_id},
    ipc::{self, Receiver, Request, Response},
};
use ono_harnesses::event::{Event, HostReport};
use std::{
    collections::BTreeMap,
    fs::{self, Permissions},
    io,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::Duration,
};

struct Shared {
    engine: Mutex<Engine>,
    /// Told after every step, for those who watch the log.
    changed: Condvar,
    /// Why the daemon stops, once it does.
    stopped: Mutex<Option<io::Result<()>>>,
    stopping: Condvar,
    socket: PathBuf,
}

impl Shared {
    /// A step that panicked may have left half a decision in memory, never on
    /// disk. Whoever comes next stops the daemon instead of building on it.
    fn engine(&self) -> io::Result<MutexGuard<'_, Engine>> {
        self.engine
            .lock()
            .map_err(|_| io::Error::other("onod failed in the middle of a step"))
    }
    fn stop(&self, why: io::Result<()>) {
        let mut stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        stopped.get_or_insert(why);
        self.stopping.notify_all();
        self.changed.notify_all();
    }
    fn is_stopping(&self) -> bool {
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
        let shared = Arc::new(Shared {
            engine: Mutex::new(engine),
            changed: Condvar::new(),
            stopped: Mutex::new(None),
            stopping: Condvar::new(),
            socket,
        });
        let run = |f: fn(&Arc<Shared>)| {
            let shared = Arc::clone(&shared);
            thread::spawn(move || f(&shared))
        };
        let threads = vec![run(follow), {
            let shared = Arc::clone(&shared);
            thread::spawn(move || accept(&shared, &listener))
        }];
        Ok(Self { shared, threads })
    }

    /// What the connection to the worker will use. Nothing on the socket gets here.
    pub fn with<T>(&self, f: impl FnOnce(&mut Engine) -> io::Result<T>) -> io::Result<T> {
        change(&self.shared, f)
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
        // Connections still being served keep the log locked. They end by themselves.
        for _ in 0..200 {
            if Arc::strong_count(&self.shared) == 1 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn follow(shared: &Arc<Shared>) {
    while !shared.is_stopping() {
        let step = shared.engine().and_then(|mut engine| engine.step());
        shared.changed.notify_all();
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
            let answer = change(shared, |engine| {
                engine.hook(caller, harness, &event, payload.as_bytes())
            })?;
            let output = answer.output.clone();
            ipc::send(stream, &Response::Hook { output })?;
            change(shared, |engine| engine.answered(&answer))
        }
        Request::Open { request, open } => {
            let session = new_id()?;
            let report = change(shared, |engine| {
                engine.command(&HostCommand {
                    request,
                    session,
                    action: Action::Open(Box::new(open)),
                })
            })?;
            let response = match report {
                HostReport::HostResult {
                    session, result, ..
                } => Response::Opened { session, result },
                _ => Response::Error {
                    message: "unexpected answer".into(),
                },
            };
            ipc::send(stream, &response)
        }
        Request::Focus { session } => {
            let response = match shared.engine()?.focus(&session) {
                Ok(()) => Response::Done,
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

/// An error here is about the disk, so the daemon cannot go on with it.
fn change<T>(shared: &Shared, f: impl FnOnce(&mut Engine) -> io::Result<T>) -> io::Result<T> {
    let result = f(&mut *shared.engine()?);
    shared.changed.notify_all();
    if let Err(error) = &result {
        shared.stop(Err(io::Error::new(error.kind(), error.to_string())));
    }
    result
}

fn watch(shared: &Shared, stream: &UnixStream, only: Option<&str>, all: bool) -> io::Result<()> {
    let mut seen: BTreeMap<String, u32> = BTreeMap::new();
    let fresh = |engine: &Engine, seen: &mut BTreeMap<String, u32>| -> Vec<Event> {
        let mut events = Vec::new();
        for session in engine.log().sessions() {
            if only.is_some_and(|id| id != session.id()) {
                continue;
            }
            let last = seen.entry(session.id().to_owned()).or_default();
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

/// Refuses the server that people and Axo use. Until cutover onod may only work
/// on one of its own (RFD 0001's checklist, "Rules while both exist").
pub fn allowed_rex(socket: &Path, home: &Path) -> Result<(), String> {
    let default = if cfg!(target_vendor = "apple") {
        home.join("Library/Application Support/rex")
    } else {
        home.join(".local/state/rex")
    };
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
    allowed_rex(&settings.rex, home).map_err(io::Error::other)?;
    Daemon::start(settings)?.wait()
}
