//! One connection, from the handshake to its end.
use crate::{
    clock::SystemClock,
    config::Config,
    daemon::{Shared, carry_out, change},
    delivery::Source,
    engine::{self, Engine, Told},
    history::last_written,
    worker::{
        WorkerStatus,
        activity::Activity,
        drain,
        link::Link,
        outgoing::Outgoing,
        wire::{HostMessage, Own, Refusal, WorkerMessage},
    },
};
use ono_harnesses::event::{DeliveryResult, HostReport, Unresolved, Written};
use std::{
    collections::{BTreeMap, VecDeque, btree_map::Entry},
    io,
    net::{TcpStream, ToSocketAddrs},
    os::{
        fd::{AsRawFd, RawFd},
        unix::net::UnixStream,
    },
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
use tungstenite::{
    Error, HandshakeError, Message, WebSocket,
    client::IntoClientRequest,
    http::{HeaderValue, StatusCode, header::AUTHORIZATION},
    stream::MaybeTlsStream,
};

/// For each step of getting connected.
const PATIENCE: Duration = Duration::from_secs(10);
/// The worker takes a host for gone after three times this without a ping.
const PING: Duration = Duration::from_secs(30);
/// How long the answer to a ping may take.
const PONG: Duration = Duration::from_secs(15);
/// How often an open connection looks whether it is still wanted.
const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// How often a connection for transcripts looks whether it may try again.
pub(super) const FIRST_LOOK: Duration = Duration::from_millis(250);
/// How soon a command is repeated that nobody knows the outcome of yet.
const ASK_AGAIN: Duration = Duration::from_millis(500);
/// The worker's close code for a host that connected twice.
const REPLACED: u16 = 4409;

/// What this onod knows that an older one would ignore without a word. It is in the
/// handshake, since the worker repeats its commands before onod has said anything.
const FEATURES: (&str, &str) = ("ono-features", "effort,names,recovery,adopt");

type Tls = MaybeTlsStream<TcpStream>;
pub(super) struct Socket {
    web: WebSocket<Tls>,
    /// The same connection, to wait on.
    tcp: TcpStream,
}
impl Socket {
    /// Whether the socket is full.
    pub(super) fn write(&mut self, message: Message) -> Result<bool, String> {
        written(self.web.write(message))
    }
    pub(super) fn flush(&mut self) -> Result<bool, String> {
        written(self.web.flush())
    }
    pub(super) fn close(&mut self) {
        let _ = self.web.close(None);
        let _ = self.web.flush();
    }
    /// Until there is something to read, room to write if it is `blocked`, or for `limit`.
    pub(super) fn wait(
        &self,
        blocked: bool,
        woken: &UnixStream,
        limit: Duration,
    ) -> io::Result<()> {
        let mut tcp = readable(&self.tcp);
        if blocked {
            tcp.events |= libc::POLLOUT;
        }
        poll(&mut [tcp, readable(woken)], limit)
    }
    /// Takes in all that has arrived. Whether that was anything.
    pub(super) fn hear(
        &mut self,
        mut take: impl FnMut(&str) -> Result<(), End>,
    ) -> Result<bool, End> {
        let mut heard = false;
        loop {
            let message = match self.web.read() {
                Ok(message) => message,
                Err(Error::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => return Ok(heard),
                Err(error) => return Err(End::Lost(error.to_string())),
            };
            heard = true;
            match message {
                Message::Text(text) => take(text.as_str())?,
                Message::Close(frame) => {
                    // Sends the answer to it, as far as that is still possible.
                    let _ = self.web.flush();
                    return Err(match frame {
                        Some(frame) if u16::from(frame.code) == REPLACED => End::Replaced,
                        // Without its reason, which could repeat the token.
                        Some(frame) => End::Lost(format!(
                            "it closed the connection with code {}",
                            u16::from(frame.code)
                        )),
                        None => End::Lost("it closed the connection".into()),
                    });
                }
                _ => {}
            }
        }
    }
}

/// What the worker has sent, in order.
#[derive(Debug)]
enum Heard {
    Pong,
    Message(Box<WorkerMessage>),
}

/// Why a connection ended, or never began.
#[derive(Debug)]
pub(super) enum End {
    Stopping,
    /// `ono link` was run, or its approval taken back.
    Relinked,
    /// The same host connected again, and has everything from here on.
    Replaced,
    Lost(String),
}

pub(super) fn open(link: &Link) -> Result<Socket, String> {
    connect(link, link.worker.socket(&link.host), Some(FEATURES))
}
/// Nothing that this returns has the token in it.
pub(super) fn connect(
    link: &Link,
    address: String,
    header: Option<(&'static str, &'static str)>,
) -> Result<Socket, String> {
    let tcp = dial(link).map_err(|e| format!("cannot reach it: {e}"))?;
    let mut request = address.into_client_request().map_err(|e| e.to_string())?;
    let mut token = HeaderValue::from_str(&link.token.authorization())
        .map_err(|_| "the token does not fit in a header")?;
    token.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, token);
    if let Some((name, value)) = header {
        let value = HeaderValue::from_static(value);
        request.headers_mut().insert(name, value);
    }
    let waiting = tcp.try_clone().map_err(|e| e.to_string())?;
    let (web, _) = tungstenite::client_tls(request, waiting).map_err(|error| match error {
        HandshakeError::Failure(Error::Http(response)) => match response.status() {
            StatusCode::UNAUTHORIZED => "it does not know the token: link again".into(),
            StatusCode::FORBIDDEN => format!("the token is not for a host named {}", link.host),
            status => format!("it answered with {status}"),
        },
        HandshakeError::Failure(error) => format!("the handshake failed: {error}"),
        HandshakeError::Interrupted(_) => "the handshake took too long".into(),
    })?;
    tcp.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(Socket { web, tcp })
}

fn dial(link: &Link) -> io::Result<TcpStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "its name has no address");
    for address in link.worker.address().to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, PATIENCE) {
            Ok(tcp) => {
                tcp.set_read_timeout(Some(PATIENCE))?;
                tcp.set_write_timeout(Some(PATIENCE))?;
                tcp.set_nodelay(true)?;
                return Ok(tcp);
            }
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// What the threads of one connection share.
struct Connection {
    shared: Arc<Shared>,
    open: AtomicBool,
    outgoing: Mutex<Outgoing>,
    /// By session, the commands that wait for the one that is being carried out.
    waiting: Mutex<BTreeMap<String, VecDeque<engine::HostCommand>>>,
}

impl Connection {
    fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire) && !self.shared.is_stopping()
    }

    /// Only with the engine's lock held, or to take something out.
    fn outgoing(&self) -> MutexGuard<'_, Outgoing> {
        self.outgoing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Carries out one request. Whatever it caused is said before its answer. Once the
    /// connection is over it does nothing: the news is for the next one.
    fn answer<M: Into<HostMessage>>(
        &self,
        f: impl FnOnce(&mut Engine) -> io::Result<Option<M>>,
    ) -> io::Result<()> {
        change(&self.shared, |engine| {
            if !self.is_open() {
                return Ok(());
            }
            let answer = f(engine)?;
            let mut outgoing = self.outgoing();
            outgoing.add_news(engine);
            if let Some(answer) = answer {
                outgoing.add(engine.log(), answer.into());
            }
            Ok(())
        })
    }

    /// An error stops the daemon, see `change`. A worker says its `hello` first or not at
    /// all, so even a pong tells that there is none.
    fn take(self: &Arc<Self>, state: &Path, heard: Heard) -> io::Result<()> {
        let is_hello = matches!(&heard, Heard::Message(message) if matches!(**message, WorkerMessage::Hello { .. }));
        if !is_hello && self.outgoing().awaits_hello() {
            change(&self.shared, |engine| {
                self.outgoing().not_greeted(engine);
                Ok(())
            })?;
        }
        match heard {
            Heard::Pong => Ok(()),
            Heard::Message(message) => self.obey(state, *message),
        }
    }

    fn obey(self: &Arc<Self>, state: &Path, message: WorkerMessage) -> io::Result<()> {
        match message {
            WorkerMessage::Hello { features, adopted } => change(&self.shared, |engine| {
                // First, since it says whose events and renames are to be told.
                if features.iter().any(|feature| feature == "adopt") {
                    engine.follow_hello(&adopted)?;
                }
                engine.worker_takes_decisions(features.iter().any(|f| f == "settle"));
                engine.worker_takes_restarts(features.iter().any(|f| f == "restart"));
                self.outgoing().greeted(engine, &features);
                Ok(())
            }),
            WorkerMessage::AdoptResult { request, error } => change(&self.shared, |engine| {
                engine.adopt_result(&request, error);
                Ok(())
            }),
            WorkerMessage::UnresolvedList { request, prompts } => change(&self.shared, |engine| {
                let gone = "the worker has no such session on this machine: see `ono ls`";
                let told = prompts.map(Told::Prompts).ok_or_else(|| gone.into());
                engine.tell(&request, told);
                Ok(())
            }),
            WorkerMessage::RestartResult { request, answer } => change(&self.shared, |engine| {
                engine.tell(&request, Ok(Told::Restart(answer)));
                Ok(())
            }),
            WorkerMessage::DecideResult { request, error } => change(&self.shared, |engine| {
                engine.tell(&request, error.map_or(Ok(Told::Settled), Err));
                Ok(())
            }),
            WorkerMessage::Name {
                session,
                label,
                taken,
            } => change(&self.shared, |e| e.name(&session, label, taken)),
            WorkerMessage::Assign {
                session,
                assignment,
            } => change(&self.shared, |e| e.assign(&session, assignment)),
            WorkerMessage::Deliver { delivery } => self.answer(|engine| {
                let result: DeliveryResult = engine.deliver(&delivery)?;
                let key = Unresolved {
                    message: delivery.message.clone(),
                    session: delivery.session.clone(),
                    attempt: delivery.attempt.clone(),
                };
                Ok(Some(Own::Reply { key, result }))
            }),
            WorkerMessage::Stop { stop } => self.answer(|engine| {
                let result = engine.stop(&stop)?;
                Ok(Some(HostReport::StopResult { stop, result }))
            }),
            // Without the session the gate is not open either, and the worker would
            // ask again on every connection.
            WorkerMessage::Confirm { key } => self.answer(|engine| {
                let gone = HostReport::Confirmed {
                    key: key.clone(),
                    gate_open: false,
                };
                Ok(Some(engine.confirm(key)?.unwrap_or(gone)))
            }),
            WorkerMessage::Settle { settle } => self.answer(|engine| engine.settle(settle)),
            WorkerMessage::Clear { clear } => self.answer(|engine| engine.clear(clear)),
            WorkerMessage::AckEvent { session, id } => {
                change(&self.shared, |e| e.acknowledge(&session, &id)).map(drop)
            }
            WorkerMessage::AckUnresolved { key } => {
                change(&self.shared, |e| e.acknowledge_unresolved(&key)).map(drop)
            }
            WorkerMessage::Refused { session, error } => change(&self.shared, |engine| {
                let found = engine.log().session(&session).ok();
                let note = self.outgoing().refused(&session, &error, found);
                if let Some(note) = note {
                    engine.note(&note);
                }
                if matches!(error, Refusal::NotFound) {
                    engine.refused_ended(&session)?;
                }
                Ok(())
            }),
            WorkerMessage::HostCommand(command) => {
                self.admit(command.into_engine(|| Config::load(state)));
                Ok(())
            }
            WorkerMessage::Elicit | WorkerMessage::ElicitClosed => Ok(()),
            WorkerMessage::Unknown => change(&self.shared, |engine| {
                engine.note("the worker said something that this onod does not know");
                Ok(())
            }),
        }
    }

    /// To the thread that carries it out.
    fn pass_on(&self, text: &str, orders: &mpsc::Sender<Heard>) -> Result<(), End> {
        let heard = match text {
            "pong" => Heard::Pong,
            text => match serde_json::from_str(text) {
                Ok(message) => Heard::Message(message),
                Err(error) => {
                    // Without its text, which can be somebody's prompt.
                    let (line, column) = (error.line(), error.column());
                    let note = format!(
                        "cannot read a message of the worker (line {line}, column {column})"
                    );
                    if let Ok(mut engine) = self.shared.engine() {
                        engine.note(&note);
                    }
                    return Ok(());
                }
            },
        };
        orders.send(heard).map_err(|_| End::Stopping)
    }

    fn waiting(&self) -> MutexGuard<'_, BTreeMap<String, VecDeque<engine::HostCommand>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The commands for one session run one after another, in the order they came. A
    /// delete that overtook its open would leave a tab behind. Other sessions do not wait.
    fn admit(self: &Arc<Self>, command: engine::HostCommand) {
        match self.waiting().entry(command.session.clone()) {
            Entry::Occupied(mut waiting) => waiting.get_mut().push_back(command),
            Entry::Vacant(free) => {
                free.insert(VecDeque::new());
                let connection = Arc::clone(self);
                thread::spawn(move || {
                    let mut next = Some(command);
                    while let Some(command) = next {
                        connection.carry_out(&command);
                        next = connection.after(&command.session);
                    }
                });
            }
        }
    }

    /// The next command for this session. The rest comes again on the next connection
    /// if this one is over.
    fn after(&self, session: &str) -> Option<engine::HostCommand> {
        let mut waiting = self.waiting();
        let next = waiting.get_mut(session).and_then(VecDeque::pop_front);
        if next.is_none() {
            waiting.remove(session);
        }
        next.filter(|_| self.is_open())
    }

    /// Says nothing until the outcome is known. If the connection ends before that, the
    /// worker repeats the command on the next one.
    fn carry_out(&self, command: &engine::HostCommand) {
        while self.is_open() {
            // An error has stopped the daemon.
            match carry_out(&self.shared, command, || self.is_open()) {
                Ok(Some(report)) => {
                    let _ = self.answer(|engine| {
                        engine.answered_command(&command.session);
                        Ok(Some(report))
                    });
                    return;
                }
                Ok(None) => thread::sleep(ASK_AGAIN),
                Err(_) => return,
            }
        }
    }
}

/// When to ping, and when to give up on a connection that says nothing.
pub(super) struct Pulse {
    /// When the last ping went out, or the connection began.
    pinged: Instant,
    awaiting: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Beat {
    Wait(Duration),
    Ping,
    Dead,
}
impl Pulse {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            pinged: now,
            awaiting: false,
        }
    }
    pub(super) fn heard(&mut self) {
        self.awaiting = false;
    }
    pub(super) fn beat(&mut self, now: Instant) -> Beat {
        let since = now.saturating_duration_since(self.pinged);
        if self.awaiting && since >= PONG {
            return Beat::Dead;
        }
        if since >= PING {
            *self = Self {
                pinged: now,
                awaiting: true,
            };
            return Beat::Ping;
        }
        Beat::Wait(if self.awaiting { PONG } else { PING } - since)
    }
}

pub(super) fn serve(
    shared: &Arc<Shared>,
    state: &Path,
    link: &Link,
    mut socket: Socket,
    woken: &UnixStream,
    still_linked: impl Fn() -> bool,
) -> End {
    let begun = change(shared, |engine| {
        engine.set_worker(WorkerStatus::Connected {
            worker: link.worker.to_string(),
            host: link.host.to_string(),
        });
        Ok(Outgoing::begin(engine, link))
    });
    let Ok(outgoing) = begun else {
        return End::Stopping;
    };
    let connection = Arc::new(Connection {
        shared: Arc::clone(shared),
        open: AtomicBool::new(true),
        outgoing: Mutex::new(outgoing),
        waiting: Mutex::default(),
    });
    let (orders, inbox) = mpsc::channel();
    let hands = {
        let (connection, state) = (Arc::clone(&connection), state.to_owned());
        thread::spawn(move || {
            // What was not carried out in time comes again on the next connection.
            while let Ok(heard) = inbox.recv()
                && connection.is_open()
            {
                if connection.take(&state, heard).is_err() {
                    return;
                }
            }
        })
    };
    let end = talk(
        &connection,
        state,
        &mut socket,
        woken,
        &orders,
        still_linked,
    );
    connection.open.store(false, Ordering::Release);
    if !matches!(end, End::Lost(_) | End::Replaced) {
        socket.close();
    }
    drop((socket, orders));
    // Its messages come before those of the next connection. Nobody has to wait for a
    // daemon that stops, since nothing can be changed any more.
    if !matches!(end, End::Stopping) {
        let _ = hands.join();
        let _ = change(shared, |engine| {
            engine.worker_gone();
            Ok(())
        });
    }
    end
}

fn talk(
    connection: &Connection,
    state: &Path,
    socket: &mut Socket,
    woken: &UnixStream,
    orders: &mpsc::Sender<Heard>,
    still_linked: impl Fn() -> bool,
) -> End {
    let mut pulse = Pulse::new(Instant::now());
    let mut looked = Instant::now();
    let mut activity = Activity::default();
    loop {
        drain(woken);
        let Ok(mut engine) = connection.shared.engine() else {
            return End::Stopping;
        };
        let at_work = {
            let mut outgoing = connection.outgoing();
            outgoing.add_news(&mut engine);
            let is_due = outgoing.tells_activity() && activity.is_due(SystemClock.since_boot_ms());
            is_due.then(|| outgoing.at_work(engine.log()))
        };
        drop(engine);
        // Without the engine's lock: every hook waits for that, and a disk can be slow.
        let news = at_work.map(|at_work| look(&mut activity, at_work, state));
        if let Some(news) = news.filter(|news| !news.is_empty()) {
            let Ok(_engine) = connection.shared.engine() else {
                return End::Stopping;
            };
            connection.outgoing().add_activity(news);
        }
        if looked.elapsed() >= LOOK_AGAIN {
            looked = Instant::now();
            if !still_linked() {
                return End::Relinked;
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
        let blocked = match say(connection, socket) {
            Ok(blocked) => blocked,
            Err(reason) => return End::Lost(reason),
        };
        match socket.hear(|text| connection.pass_on(text, orders)) {
            Ok(true) => pulse.heard(),
            Ok(false) => {}
            Err(end) => return end,
        }
        if let Err(error) = socket.wait(blocked, woken, wait) {
            return End::Lost(error.to_string());
        }
    }
}

/// Which of them have written to their transcripts since they were last told.
fn look(activity: &mut Activity, at_work: Vec<(String, Source)>, state: &Path) -> Vec<Written> {
    // Without a config that can be read, the usual directories are left.
    let config = if at_work.is_empty() {
        Config::default()
    } else {
        Config::load(state).unwrap_or_default()
    };
    let written = |source: &Source| last_written(source, &config);
    activity.news(at_work, SystemTime::now, written)
}

/// Whether something could not be sent yet. It is sent once there is room.
fn say(connection: &Connection, socket: &mut Socket) -> Result<bool, String> {
    loop {
        // Not in the condition: that would keep the lock while the socket is written to.
        let next = connection.outgoing().next();
        let Some(message) = next else { break };
        let text = serde_json::to_string(&message).map_err(|e| e.to_string())?;
        socket.write(Message::text(text))?;
    }
    socket.flush()
}

/// Whether the socket is full. The WebSocket keeps what did not fit.
fn written(result: tungstenite::Result<()>) -> Result<bool, String> {
    match result {
        Ok(()) => Ok(false),
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => Ok(true),
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn readable(file: &impl AsRawFd) -> libc::pollfd {
    let fd: RawFd = file.as_raw_fd();
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}

/// Waits until one of them is ready, or for `limit`.
pub(super) fn poll(files: &mut [libc::pollfd], limit: Duration) -> io::Result<()> {
    // Rounded up, or the last millisecond would be spent asking.
    let limit = libc::c_int::try_from(limit.as_micros().div_ceil(1000)).unwrap_or(libc::c_int::MAX);
    let count = libc::nfds_t::try_from(files.len()).map_err(io::Error::other)?;
    // SAFETY: the pointer and the count are those of one slice, borrowed for the call.
    if unsafe { libc::poll(files.as_mut_ptr(), count, limit) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decision::{Decisions, Restarts},
        log::Log,
        worker::link::Approvals,
    };
    use ono_harnesses::event::{ActiveHold, Clear, ClearState, Harness, HostResult};
    use ono_rex::{Change, RecordId, Report, Status};

    /// A command can take so long that its connection is over by then.
    #[test]
    fn a_late_answer_takes_no_news_from_the_next_connection() {
        let state = std::env::temp_dir().join(format!("onod-late-{}", std::process::id()));
        let sessions = state.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let mut log = Log::open(&sessions).unwrap();
        log.register("s", Harness::Claude, "boot").unwrap();
        for (at, status) in [Status::Idle, Status::Working, Status::Idle]
            .into_iter()
            .enumerate()
        {
            let report = Report {
                status,
                updated_at: at as u64 + 1,
            };
            let (record, reporter) = (RecordId::Main, None);
            log.change(
                "s",
                Change::Reported {
                    record,
                    reporter,
                    report,
                },
                &crate::clock::SystemClock,
            )
            .unwrap();
        }
        let Some(ActiveHold::Held { key: hold }) =
            log.session("s").unwrap().holds().into_iter().next()
        else {
            panic!("no hold");
        };
        drop(log);

        let engine = Engine::open(engine::Settings {
            state: state.clone(),
            rex: state.join("no-rex.sock"),
            placeholder: vec!["unused".into()],
            approvals: Approvals::at(state.join("approval.json"), u32::MAX),
            decisions: Decisions::at(state.join("settle.json"), u32::MAX),
            restarts: Restarts::at(state.join("restart.json"), u32::MAX),
        })
        .unwrap();
        let (shared, _woken) = Shared::new(engine, state.join("sock")).unwrap();
        let shared = Arc::new(shared);
        let connection = |open| Connection {
            shared: Arc::clone(&shared),
            open: AtomicBool::new(open),
            outgoing: Mutex::default(),
            waiting: Mutex::default(),
        };
        let (old, new) = (connection(false), connection(true));
        change(&shared, |e| e.clear(Clear::Hold(hold.clone()))).unwrap();
        let result = HostResult::Ok;
        let (request, session) = ("r".to_owned(), "other".to_owned());
        let late = HostReport::HostResult {
            request,
            session,
            result,
        };
        old.answer(|_| Ok(Some(late))).unwrap();
        assert!(old.outgoing().next().is_none());

        new.outgoing().add_news(&mut shared.engine().unwrap());
        let first = serde_json::to_value(new.outgoing().next().unwrap()).unwrap();
        let change = ClearState::Freed {
            key: Clear::Hold(hold),
        };
        let freed = HostReport::TabHold { change };
        assert_eq!(first, serde_json::to_value(freed).unwrap());
        std::fs::remove_dir_all(state).unwrap();
    }

    /// With nothing to say, an older worker is only heard when it answers a ping.
    #[test]
    fn a_pong_before_any_hello_tells_that_the_worker_is_an_older_one() {
        let state = std::env::temp_dir().join(format!("onod-pong-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let engine = Engine::open(engine::Settings {
            state: state.clone(),
            rex: state.join("no-rex.sock"),
            placeholder: vec!["unused".into()],
            approvals: Approvals::at(state.join("approval.json"), u32::MAX),
            decisions: Decisions::at(state.join("settle.json"), u32::MAX),
            restarts: Restarts::at(state.join("restart.json"), u32::MAX),
        })
        .unwrap();
        let (shared, _woken) = Shared::new(engine, state.join("sock")).unwrap();
        let shared = Arc::new(shared);
        let connection = || {
            Arc::new(Connection {
                shared: Arc::clone(&shared),
                open: AtomicBool::new(true),
                outgoing: Mutex::default(),
                waiting: Mutex::default(),
            })
        };
        let hello = || {
            let features = vec!["recovery".into()];
            let adopted = vec![];
            Heard::Message(Box::new(WorkerMessage::Hello { features, adopted }))
        };
        let refusals = |connection: &Connection| {
            let next = connection.outgoing().next();
            matches!(
                next,
                Some(HostMessage::Report(HostReport::ComposerRefusals { .. }))
            )
        };
        let older = connection();
        assert!(older.outgoing().awaits_hello());
        older.take(&state, Heard::Pong).unwrap();
        assert!(!older.outgoing().awaits_hello());
        assert!(!refusals(&older));

        let newer = connection();
        newer.take(&state, hello()).unwrap();
        newer.take(&state, Heard::Pong).unwrap();
        assert!(refusals(&newer));
        drop((older, newer, shared));
        std::fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn a_silent_connection_is_pinged_and_given_up_only_without_an_answer() {
        let start = Instant::now();
        let mut pulse = Pulse::new(start);
        assert_eq!(pulse.beat(start), Beat::Wait(PING));
        assert_eq!(pulse.beat(start + PING), Beat::Ping);
        assert_eq!(pulse.beat(start + PING), Beat::Wait(PONG));
        pulse.heard();
        assert_eq!(pulse.beat(start + PING + PONG), Beat::Wait(PING - PONG));
        assert_eq!(pulse.beat(start + PING * 2), Beat::Ping);
        assert_eq!(pulse.beat(start + PING * 2 + PONG), Beat::Dead);
    }
}
