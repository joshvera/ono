//! Everything onod does, one step at a time. The daemon holds a lock around it.
use crate::{
    caller::{self, Refusal, Roots},
    clock::SystemClock,
    delivery::{Clock, Conversation, Place, Session, Slot},
    ipc::{self, DaemonStatus, OpenTab, Placement, SessionView},
    link::{self, Link, Listing, Opened, Purpose, Queue, Target, View},
    log::Log,
    process::ProcessIdentity,
    requests::{Plan, Requests},
};
use ono_harnesses::{
    Agy, Claude, Codex, HarnessAdapter, HarnessError, Hook, LaunchRequest, Moment, Pi, event::*,
};
use ono_rex::{Launch, MuxDriver, OpenError, OpenedAs, RexDriver, Settled, TabId};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

const NOT_CONNECTED: &str = "Rex is not connected";
const RECONNECT_MS: u64 = 1000;
/// How often a read is repeated that Rex did not answer.
const RETRY_MS: u64 = 250;
const MAX_LOOK_MS: u64 = 5000;
/// What a prompt hook may cost altogether is a second, half of it for the read.
const CATCH_UP_MS: u64 = 300;

/// Where onod keeps its state, and the one Rex server it works with.
#[derive(Debug, Clone)]
pub struct Settings {
    pub state: PathBuf,
    pub rex: PathBuf,
}

/// The worker's `host_command`, as far as onod carries it out itself.
#[derive(Debug, Clone)]
pub struct HostCommand {
    pub request: String,
    pub session: String,
    pub action: Action,
}
#[derive(Debug, Clone)]
pub enum Action {
    Open(Box<OpenTab>),
    Delete { erase: bool },
}

struct Adapters {
    claude: Claude,
    codex: Codex,
    /// The only one with a memory: `resume` tells it what the hooks do not say.
    agy: Agy,
    pi: Pi,
}
impl Adapters {
    fn get(&self, harness: Harness) -> &dyn HarnessAdapterObject {
        match harness {
            Harness::Claude => &self.claude,
            Harness::Codex => &self.codex,
            Harness::Agy => &self.agy,
            Harness::Pi => &self.pi,
        }
    }
}

/// `HarnessAdapter` without its associated function, so that it can be chosen at run time.
trait HarnessAdapterObject {
    fn start(
        &self,
        request: LaunchRequest<'_>,
        resumed: Option<&ono_harnesses::Conversation>,
    ) -> Result<Launch, HarnessError>;
    fn parse(&self, event: &str, payload: &[u8]) -> Result<Parsed, HarnessError>;
    fn context(&self, hook: &Hook, assignment: &Assignment) -> Result<Vec<u8>, HarnessError>;
}
struct Parsed {
    moment: Moment,
    asks_approval: bool,
    prompt: Option<String>,
    conversation: Conversation,
    hook: Hook,
}
impl<A: HarnessAdapter<Error = HarnessError, Hook = Hook>> HarnessAdapterObject for A {
    fn start(
        &self,
        request: LaunchRequest<'_>,
        resumed: Option<&ono_harnesses::Conversation>,
    ) -> Result<Launch, HarnessError> {
        match resumed {
            Some(conversation) => self.resume(request, conversation),
            None => self.launch(request),
        }
    }
    fn parse(&self, event: &str, payload: &[u8]) -> Result<Parsed, HarnessError> {
        let hook = self.parse_hook(event, payload)?;
        Ok(Parsed {
            moment: self.moment(&hook),
            asks_approval: self.approval(&hook).is_some(),
            prompt: self.submitted_prompt(&hook).map(str::to_owned),
            conversation: Conversation {
                id: self.conversation_id(&hook).to_owned(),
                transcript: self.transcript_path(&hook),
            },
            hook,
        })
    }
    fn context(&self, hook: &Hook, assignment: &Assignment) -> Result<Vec<u8>, HarnessError> {
        self.project_context(hook, assignment)
    }
}

/// The answer to a hook. Call `Engine::answered` once the harness has it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct HookAnswer {
    pub output: Option<String>,
    injected: Option<(String, u32)>,
}

/// A look through Rex's tabs.
struct Look {
    driver: Arc<RexDriver>,
    answer: mpsc::Receiver<io::Result<Found>>,
}
struct Found {
    /// What became of each unanswered open, by request.
    settled: Vec<(String, Outcome)>,
    listing: Listing,
}
enum Outcome {
    Opened(Opened),
    Never,
    Ambiguous,
}

struct Running {
    session: String,
    opens: bool,
}

/// What a host command needs next.
pub enum Next {
    Done(HostReport),
    /// Another command for the same session or request has to finish first.
    Wait,
    /// Rex never said whether the tab opened. There is no answer until onod has
    /// found out, so ask again later. Nothing is opened a second time.
    Unknown,
    /// Call `Work::run` without the engine's lock, then `Engine::complete`.
    Rex(Box<Work>),
}
pub struct Work {
    request: String,
    session: String,
    driver: Arc<RexDriver>,
    call: Call,
}
enum Call {
    Open { target: Target, launch: Launch },
    Close { tab: TabId, erase: bool },
}
enum Answer {
    Open(Result<(Opened, Option<ProcessIdentity>), OpenError<io::Error>>),
    Close { erase: bool, closed: io::Result<()> },
}
pub struct Finished {
    request: String,
    session: String,
    driver: Arc<RexDriver>,
    answer: Answer,
}
impl Work {
    pub fn run(self) -> Finished {
        let Self {
            request,
            session,
            driver,
            call,
        } = self;
        let answer = match call {
            Call::Open { target, launch } => {
                Answer::Open(link::open(&driver, &target, &launch).map(|opened| {
                    let tabs = link::list(&driver).ok();
                    let root = tabs.and_then(|tabs| tabs.get(&opened.tab)?.root);
                    (opened, root)
                }))
            }
            Call::Close { tab, erase } => Answer::Close {
                erase,
                closed: driver.close(&tab),
            },
        };
        Finished {
            request,
            session,
            driver,
            answer,
        }
    }
}

pub struct Engine {
    settings: Settings,
    log: Log,
    requests: Requests,
    journal: File,
    boot: String,
    clock: SystemClock,
    adapters: Adapters,
    link: Option<Link>,
    /// An attempt to connect, which a hung Rex can hold up for many seconds.
    connecting: Option<mpsc::Receiver<io::Result<(Link, Listing)>>>,
    /// A search for missing root processes and for tabs whose open got no answer.
    looking: Option<Look>,
    look_at: u64,
    look_wait: u64,
    /// The commands that wait for Rex, by request.
    running: BTreeMap<String, Running>,
    /// The requests whose open Rex never answered.
    unanswered: BTreeSet<String>,
    /// Those of them for which several tabs could be the one.
    unclear: BTreeSet<String>,
    rex_error: Option<String>,
    connect_at: u64,
    /// Live sessions by tab, and the root process of each one's tab.
    tabs: BTreeMap<TabId, String>,
    roots: Roots,
    retry_at: BTreeMap<String, u64>,
}

impl Engine {
    pub fn open(settings: Settings) -> io::Result<Self> {
        let logs = settings.state.join("sessions");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode_private()
            .create(&logs)?;
        let log = Log::open(&logs).map_err(|e| match e.kind() {
            io::ErrorKind::WouldBlock => io::Error::new(
                e.kind(),
                format!("another onod uses {}", settings.state.display()),
            ),
            _ => e,
        })?;
        let requests = Requests::open(&settings.state, &log)?;
        let journal = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(settings.state.join("onod.log"))?;
        let tabs = log
            .sessions()
            .filter(|s| !s.ended())
            .filter_map(|s| Some((TabId(s.place()?.tab.clone()), s.id().to_owned())))
            .collect();
        // onod stopped before it knew what became of these.
        let unanswered = requests.opening().map(|(r, _)| r.to_owned()).collect();
        let mut engine = Self {
            settings,
            log,
            requests,
            journal,
            boot: crate::clock::boot_id()?,
            clock: SystemClock,
            adapters: Adapters {
                claude: Claude::default(),
                codex: Codex::default(),
                agy: Agy::default(),
                pi: Pi::default(),
            },
            link: None,
            connecting: None,
            looking: None,
            look_at: 0,
            look_wait: RETRY_MS,
            running: BTreeMap::new(),
            unanswered,
            unclear: BTreeSet::new(),
            rex_error: Some("not connected yet".into()),
            connect_at: 0,
            tabs,
            roots: Roots::new(),
            retry_at: BTreeMap::new(),
        };
        engine.note("started");
        Ok(engine)
    }

    /// One line in onod's own log. Losing one is no reason to stop.
    pub fn note(&mut self, line: &str) {
        let at = self.clock.unix_ms();
        let line = line.replace('\n', " ");
        let _ = writeln!(self.journal, "{}.{:03} {line}", at / 1000, at % 1000);
    }

    pub fn log(&self) -> &Log {
        &self.log
    }

    // ─── Rex ─────────────────────────────────────────────────────────────────

    /// Handles what has arrived and whatever is due. Returns the queue to wait on
    /// and for how long. An error is about the disk, and onod has to start again.
    pub fn step(&mut self) -> io::Result<(Option<Arc<Queue>>, Duration)> {
        if self.link.is_none() && self.clock.awake_ms() >= self.connect_at {
            self.connect()?;
        }
        self.pump()?;
        let live: Vec<_> = self.tabs.values().cloned().collect();
        self.look()?;
        let asked = self.connecting.is_some() || self.looking.is_some();
        let mut wait = Duration::from_millis(if asked { 20 } else { 200 });
        for id in live {
            let session = self.log.session(&id)?;
            let typing = matches!(session.slot(), Slot::Typing { .. });
            let repeated = session.wants_read();
            if typing || session.may_wipe() {
                wait = Duration::from_millis(20);
            }
            let now = self.clock.awake_ms();
            if repeated && self.retry_at.get(&id).is_some_and(|at| now < *at) {
                continue;
            }
            // Without a link an attempt still runs into its deadline.
            if self.link.is_none() && !typing {
                continue;
            }
            self.tick(&id)?;
            if repeated {
                self.retry_at.insert(id, self.clock.awake_ms() + RETRY_MS);
            }
        }
        self.pump()?;
        Ok((self.link.as_ref().map(Link::queue), wait))
    }

    fn tick(&mut self, id: &str) -> io::Result<()> {
        let session = self.log.session(id)?;
        let purpose = if session.closing() {
            Purpose::Recover
        } else if session.wants_read() {
            Purpose::Retry
        } else {
            Purpose::Type
        };
        if purpose != Purpose::Recover && !self.catch_up(id, 0)? {
            return Ok(());
        }
        let boot = self.boot.clone();
        self.with_tab(id, purpose, |log, tab, clock| {
            log.tick(id, &boot, tab, clock)
        })?;
        Ok(())
    }

    /// Hooks are matched by the root process of each tab. Until it is known
    /// they are refused, so an answer that Rex did not have is asked for again.
    /// The opens that got no answer are settled at the same time.
    fn look(&mut self) -> io::Result<()> {
        if let Some(look) = &self.looking {
            let found = match look.answer.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Ok(Ok(found)) => Some(found),
                Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => None,
            };
            let driver = Arc::clone(&look.driver);
            self.looking = None;
            let link = self.link.as_ref();
            let current = link.is_some_and(|l| Arc::ptr_eq(l.driver(), &driver));
            if let Some(Found { settled, listing }) = found.filter(|_| current) {
                for (request, outcome) in settled {
                    self.settle_open(&request, outcome, &listing, &driver)?;
                }
                self.learn(listing);
            }
        }
        if !self.lacks_root() && self.unanswered.is_empty() {
            self.look_wait = RETRY_MS;
            return Ok(());
        }
        let now = self.clock.awake_ms();
        let Some(link) = self.link.as_ref().filter(|_| now >= self.look_at) else {
            return Ok(());
        };
        self.look_at = now + self.look_wait;
        self.look_wait = (self.look_wait * 2).min(MAX_LOOK_MS);
        let driver = Arc::clone(link.driver());
        let asked = Arc::clone(&driver);
        // Not the ones that still run: their requests are meant to open a tab.
        let unsettled = self.unanswered.iter().filter_map(|request| {
            let Plan {
                mark, opened_as, ..
            } = self.requests.plan(request)?;
            Some((request.clone(), mark.clone(), *opened_as, self.proof(mark)))
        });
        let unsettled: Vec<_> = unsettled.collect();
        let (done, answer) = mpsc::channel();
        thread::spawn(move || {
            let settle =
                |(request, mark, opened_as, proof): (String, String, OpenedAs, PathBuf)| {
                    let outcome = match asked.settle(&mark, opened_as, &proof)? {
                        Settled::Opened(tab) => Outcome::Opened(link::read(&asked, tab)?),
                        Settled::Never => Outcome::Never,
                        Settled::Ambiguous => Outcome::Ambiguous,
                    };
                    Ok((request, outcome))
                };
            // Whatever fails here is asked again, and holds up nothing else.
            let settled = unsettled.into_iter().map(settle);
            let settled = settled.filter_map(io::Result::ok).collect();
            let found = link::list(&asked).map(|listing| Found { settled, listing });
            // The link may have broken meanwhile.
            let _ = done.send(found);
        });
        self.looking = Some(Look { driver, answer });
        Ok(())
    }

    /// Where a placeholder proves that this open can open nothing any more.
    fn proof(&self, mark: &str) -> PathBuf {
        self.settings.state.join(format!("{mark}.proof"))
    }

    /// Takes in what became of an open that Rex never answered.
    fn settle_open(
        &mut self,
        request: &str,
        outcome: Outcome,
        listing: &Listing,
        driver: &Arc<RexDriver>,
    ) -> io::Result<()> {
        let mut opening = self.requests.opening();
        let Some((_, session)) = opening.find(|(r, _)| *r == request) else {
            return Ok(());
        };
        let session = session.to_owned();
        drop(opening);
        let result = match outcome {
            Outcome::Opened(opened) if !self.tabs.contains_key(&opened.tab) => {
                let root = listing.get(&opened.tab).and_then(|l| l.root);
                self.follow(request, &session, opened, root, driver)?;
                HostResult::Ok
            }
            Outcome::Never => {
                self.note(&format!("session {session} never got a tab"));
                HostResult::Failed {
                    reason: "Rex did not answer, and opened no tab".into(),
                }
            }
            // Following the wrong tab could later close it. A person has to
            // close the copy.
            Outcome::Opened(_) | Outcome::Ambiguous => {
                if self.unclear.insert(request.to_owned()) {
                    self.note(&format!("it is not clear which tab is session {session}"));
                }
                return Ok(());
            }
        };
        let proof = self.requests.plan(request).map(|p| self.proof(&p.mark));
        self.requests.finish(request, &session, &result)?;
        // Only now, or a restart could not tell any more. There may be none.
        if let Some(proof) = proof {
            let _ = std::fs::remove_file(proof);
        }
        self.unanswered.remove(request);
        self.unclear.remove(request);
        Ok(())
    }

    /// Whether some open tab cannot be matched with its hooks yet.
    fn lacks_root(&self) -> bool {
        self.tabs.values().any(|id| {
            let open = self.log.session(id).is_ok_and(|s| !s.closing());
            open && !self.roots.contains_key(id)
        })
    }

    /// Takes in what is new about the tabs that still belong to a session.
    fn learn(&mut self, listing: Listing) {
        for (tab, listed) in listing {
            let Some(id) = self.tabs.get(&tab) else {
                continue;
            };
            if let Some(root) = listed.root {
                self.roots.insert(id.clone(), root);
            }
            if let (Some((seq, exit)), Some(link)) = (listed.exit, &mut self.link) {
                link.exited(tab, seq, exit);
            }
        }
    }

    fn connect(&mut self) -> io::Result<()> {
        let Some(attempt) = &self.connecting else {
            // `complete` starts over if a tab opened that is not on this list.
            let tabs: Vec<_> = self.tabs.keys().cloned().collect();
            let rex = self.settings.rex.clone();
            let (done, attempt) = mpsc::channel();
            thread::spawn(move || {
                let linked = Link::connect(&rex, &tabs)
                    .and_then(|link| link::list(link.driver()).map(|tabs| (link, tabs)));
                // onod may have stopped meanwhile.
                let _ = done.send(linked);
            });
            self.connecting = Some(attempt);
            return Ok(());
        };
        let linked = match attempt.try_recv() {
            Ok(linked) => linked,
            Err(mpsc::TryRecvError::Empty) => return Ok(()),
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(io::Error::other("the attempt to connect failed"))
            }
        };
        self.connecting = None;
        let (link, listing) = match linked {
            Ok(linked) => linked,
            Err(error) => {
                let error = error.to_string();
                if self.rex_error.as_ref() != Some(&error) {
                    self.note(&format!("cannot connect to Rex: {error}"));
                }
                self.rex_error = Some(error);
                self.connect_at = self.clock.awake_ms() + RECONNECT_MS;
                return Ok(());
            }
        };
        self.link = Some(link);
        self.rex_error = None;
        self.note("connected to Rex");
        self.learn(listing);
        self.look_wait = RETRY_MS;
        // Every session has been closing since the link broke or onod started.
        for id in self.tabs.values().cloned().collect::<Vec<_>>() {
            let boot = self.boot.clone();
            self.with_tab(&id, Purpose::Recover, |log, tab, clock| {
                log.reconcile(&id, &boot, tab, clock)
            })?;
        }
        Ok(())
    }

    fn disconnect(&mut self, error: &io::Error) -> io::Result<()> {
        self.note(&format!("lost Rex: {error}"));
        self.link = None;
        self.looking = None;
        self.look_at = 0;
        self.rex_error = Some(error.to_string());
        self.connect_at = self.clock.awake_ms();
        for id in self.tabs.values() {
            self.log.gap(id)?;
        }
        Ok(())
    }

    /// Handles every event that has arrived.
    fn pump(&mut self) -> io::Result<()> {
        let opening = !self.unanswered.is_empty() || self.running.values().any(|r| r.opens);
        while let Some(link) = &mut self.link {
            // An unknown tab may turn out to be the one that is being opened.
            let tabs = &self.tabs;
            let next = link.next(|tab| opening && !tabs.contains_key(tab));
            let Some((tab, change, held)) = next else {
                if let Some(error) = link.broken() {
                    self.disconnect(&error)?;
                }
                break;
            };
            let Some(id) = self.tabs.get(&tab).cloned() else {
                continue;
            };
            if held {
                self.log.held_change(&id, change)?;
            } else {
                self.log.change(&id, change)?;
            }
            self.retire(&id)?;
        }
        Ok(())
    }

    /// Whether the events that the last read included have been handled. Until
    /// then an operation could take one of them for news.
    fn catch_up(&mut self, id: &str, wait_ms: u64) -> io::Result<bool> {
        let deadline = self.clock.awake_ms() + wait_ms;
        loop {
            self.pump()?;
            let Some(tab) = self.tab(id)? else {
                return Ok(true);
            };
            let Some(link) = &self.link else {
                return Ok(true);
            };
            if link.caught_up(&tab) {
                return Ok(true);
            }
            let left = deadline.saturating_sub(self.clock.awake_ms());
            if left == 0 {
                return Ok(false);
            }
            link.queue().wait(Duration::from_millis(left));
        }
    }

    fn tab(&self, id: &str) -> io::Result<Option<TabId>> {
        Ok(self.log.session(id)?.place().map(|p| TabId(p.tab.clone())))
    }

    /// Runs one of the log's operations against the session's tab.
    fn with_tab<T>(
        &mut self,
        id: &str,
        purpose: Purpose,
        f: impl FnOnce(&mut Log, &mut View<'_, SystemClock>, &SystemClock) -> io::Result<T>,
    ) -> io::Result<T> {
        let tab = self.tab(id)?.ok_or(io::ErrorKind::NotFound)?;
        let mut view = View {
            link: self.link.as_mut(),
            tab,
            purpose,
            clock: &self.clock,
        };
        let result = f(&mut self.log, &mut view, &self.clock)?;
        self.retire(id)?;
        Ok(result)
    }

    /// Stops following the tab of a session that has ended.
    fn retire(&mut self, id: &str) -> io::Result<()> {
        if self.log.session(id)?.ended() {
            self.tabs.retain(|_, session| session != id);
            self.roots.remove(id);
            self.retry_at.remove(id);
        }
        Ok(())
    }

    // ─── The worker ──────────────────────────────────────────────────────────

    fn known(&self, id: &str) -> bool {
        self.log.session(id).is_ok()
    }

    pub fn assign(&mut self, id: &str, assignment: Assignment) -> io::Result<()> {
        self.log.assign(id, assignment)
    }

    pub fn deliver(&mut self, delivery: &Delivery) -> io::Result<DeliveryResult> {
        if !self.known(&delivery.session) {
            return Ok(DeliveryResult::SessionEnded);
        }
        let caught_up = self.catch_up(&delivery.session, CATCH_UP_MS)?;
        if !caught_up {
            // Answers a retry from its receipt and types nothing.
            return self.without_rex(|engine| engine.deliver(delivery));
        }
        self.with_tab(&delivery.session, Purpose::Type, |log, tab, clock| {
            log.deliver(delivery, tab, clock)
        })
    }

    pub fn stop(&mut self, stop: &Stop) -> io::Result<StopResult> {
        if !self.known(&stop.session) {
            return Ok(StopResult::AlreadyOver);
        }
        if !self.catch_up(&stop.session, CATCH_UP_MS)? {
            return self.without_rex(|engine| engine.stop(stop));
        }
        self.with_tab(&stop.session, Purpose::Type, |log, tab, clock| {
            log.stop(stop, tab, clock)
        })
    }

    fn without_rex<T>(&mut self, f: impl FnOnce(&mut Self) -> io::Result<T>) -> io::Result<T> {
        let link = self.link.take();
        let result = f(self);
        self.link = link;
        result
    }

    /// None if the session is unknown, which settles the message just as well.
    pub fn settle(&mut self, settle: Settle) -> io::Result<Option<HostReport>> {
        if !self.known(&settle.session) {
            return Ok(None);
        }
        self.log.settle(settle).map(Some)
    }

    pub fn clear(&mut self, clear: Clear) -> io::Result<Option<HostReport>> {
        let session = match &clear {
            Clear::Attempt(key) => &key.session,
            Clear::Hold(key) => &key.session,
            Clear::Both(key) => &key.session,
        };
        if !self.known(session) {
            return Ok(None);
        }
        self.log.clear(clear).map(Some)
    }

    pub fn confirm(&mut self, key: Unresolved) -> io::Result<Option<HostReport>> {
        if !self.known(&key.session) {
            return Ok(None);
        }
        self.log.confirm(key, &self.clock).map(Some)
    }

    pub fn acknowledge(&mut self, session: &str, event: &str) -> io::Result<bool> {
        Ok(self.known(session) && self.log.acknowledge(session, event)?)
    }

    /// Carries out a command once. A repeated request gets the stored answer.
    /// A failure is stored only if repeating the command could do harm or no good.
    pub fn begin(&mut self, command: &HostCommand) -> io::Result<Next> {
        let HostCommand {
            request, session, ..
        } = command;
        // Whether Rex is there has to be known before anything is written down.
        self.pump()?;
        if let Some((session, result)) = self.requests.answer(request) {
            return Ok(done(request, &session, result));
        }
        let busy = |(id, r): (&String, &Running)| id == request || r.session == *session;
        if self.running.iter().any(busy) {
            return Ok(Next::Wait);
        }
        let unknown = |(r, s): (&str, &str)| r == request || s == session;
        if self.requests.opening().any(unknown) {
            return Ok(Next::Unknown);
        }
        let failed = |reason: String| done(request, session, HostResult::Failed { reason });
        let (call, opens) = match &command.action {
            Action::Open(open) => {
                if self.link.is_none() {
                    return Ok(failed(NOT_CONNECTED.into()));
                }
                match self.opening(session, open)? {
                    Ok((target, launch)) => {
                        let plan = Plan {
                            mark: launch.mark.clone(),
                            opened_as: match target {
                                Target::Group(_) => OpenedAs::Tab,
                                Target::Beside(_) => OpenedAs::Split,
                            },
                            harness: open.harness,
                            cwd: open.cwd.clone(),
                            config_dir: open.config_dir.clone(),
                            resumed_from: open.resumed_from.clone(),
                        };
                        self.requests.start(request, session, plan)?;
                        (Call::Open { target, launch }, true)
                    }
                    Err(reason) => {
                        let result = HostResult::Failed { reason };
                        self.requests.finish(request, session, &result)?;
                        return Ok(done(request, session, result));
                    }
                }
            }
            Action::Delete { erase } => {
                if !self.known(session) || self.log.session(session)?.ended() {
                    self.finish_delete(request, session, *erase)?;
                    return Ok(done(request, session, HostResult::Ok));
                }
                let tab = self.tab(session)?.ok_or(io::ErrorKind::NotFound)?;
                (Call::Close { tab, erase: *erase }, false)
            }
        };
        let Some(link) = &self.link else {
            return Ok(failed(NOT_CONNECTED.into()));
        };
        let work = Work {
            request: request.clone(),
            session: session.clone(),
            driver: Arc::clone(link.driver()),
            call,
        };
        let running = Running {
            session: session.clone(),
            opens,
        };
        self.running.insert(request.clone(), running);
        Ok(Next::Rex(Box::new(work)))
    }

    /// Takes in what Rex answered. Anything may have happened meanwhile. None if
    /// it is not known yet whether there is a tab, as with `Next::Unknown`.
    pub fn complete(&mut self, finished: Finished) -> io::Result<Option<HostReport>> {
        let Finished {
            request,
            session,
            driver,
            answer,
        } = finished;
        self.running.remove(&request);
        let result = match answer {
            Answer::Open(Ok((opened, root))) => {
                self.follow(&request, &session, opened, root, &driver)?;
                HostResult::Ok
            }
            Answer::Open(Err(OpenError::Refused(error))) => HostResult::Failed {
                reason: format!("Rex did not open the tab: {error}"),
            },
            Answer::Open(Err(OpenError::Unanswered(error))) => {
                self.note(&format!("it is not known if {session} has a tab: {error}"));
                self.unanswered.insert(request);
                self.look_wait = RETRY_MS;
                return Ok(None);
            }
            Answer::Close { erase, closed } => {
                let gone = !self.known(&session) || {
                    let session = self.log.session(&session)?;
                    session.closing() || session.ended()
                };
                match closed {
                    Ok(()) => {}
                    // A hidden tab ends by itself.
                    Err(e) if gone && e.kind() == io::ErrorKind::NotFound => {}
                    // Closing twice does no harm, so only success is final.
                    Err(e) => {
                        let reason = format!("Rex did not close the tab: {e}");
                        let result = HostResult::Failed { reason };
                        return Ok(Some(report(&request, &session, result)));
                    }
                }
                self.finish_delete(&request, &session, erase)?;
                return Ok(Some(report(&request, &session, HostResult::Ok)));
            }
        };
        self.requests.finish(&request, &session, &result)?;
        Ok(Some(report(&request, &session, result)))
    }

    /// The session has a tab from now on.
    fn follow(
        &mut self,
        request: &str,
        session: &str,
        opened: Opened,
        root: Option<ProcessIdentity>,
        driver: &Arc<RexDriver>,
    ) -> io::Result<()> {
        let plan = self.requests.plan(request).ok_or(io::ErrorKind::NotFound)?;
        let Plan {
            harness,
            cwd,
            config_dir,
            resumed_from,
            ..
        } = plan.clone();
        let place = Place {
            tab: opened.tab.0.clone(),
            cwd,
            config_dir,
            resumed_from,
        };
        self.log.place(session, harness, &self.boot, place)?;
        self.tabs.insert(opened.tab.clone(), session.to_owned());
        self.roots
            .extend(root.map(|root| (session.to_owned(), root)));
        self.note(&format!("opened session {session}"));
        match &mut self.link {
            Some(link) if Arc::ptr_eq(link.driver(), driver) => link.adopt(opened),
            // The next connection has to know the tab from the start.
            Some(_) => self.disconnect(&io::Error::other("a tab opened during a reconnect"))?,
            // Only a session with a gap is read again after connecting.
            None => {
                self.connecting = None;
                self.log.gap(session)?;
            }
        }
        Ok(())
    }

    /// The tab's `ended` follows from Rex as for any other tab.
    fn finish_delete(&mut self, request: &str, session: &str, erase: bool) -> io::Result<()> {
        if erase && self.known(session) {
            self.log.erase(session)?;
        }
        self.requests.finish(request, session, &HostResult::Ok)
    }

    /// What to ask of Rex, or why nothing can be.
    fn opening(&self, id: &str, open: &OpenTab) -> io::Result<Result<(Target, Launch), String>> {
        let failed = |reason: String| Ok(Err(reason));
        if self.known(id) {
            return failed(format!("session {id} exists already"));
        }
        if !open.cwd.is_absolute() || !open.cwd.is_dir() {
            return failed(format!("{} is not a directory", open.cwd.display()));
        }
        let resumed = match self.resumed(open) {
            Ok(resumed) => resumed,
            Err(reason) => return failed(reason),
        };
        // Claude Code is the only one that takes an ID from us.
        let chosen = (open.harness == Harness::Claude && resumed.is_none())
            .then(new_id)
            .transpose()?;
        let request = LaunchRequest {
            cwd: &open.cwd,
            prompt: open.prompt.as_deref(),
            model: open.model.as_deref(),
            conversation_id: chosen.as_deref(),
            config_dir: &open.config_dir,
        };
        let adapter = self.adapters.get(open.harness);
        let mut launch = match adapter.start(request, resumed.as_ref()) {
            Ok(launch) => launch,
            Err(error) => return failed(error.to_string()),
        };
        launch.mark = format!("ono {}", new_id()?);
        if let Some(program) = &open.program {
            launch.program = program.into();
        }
        for (name, value) in &open.env {
            // What the adapter sets keeps the harness in its own directory.
            launch
                .env
                .entry(name.into())
                .or_insert_with(|| value.into());
        }
        launch.env.insert(
            ipc::SOCKET_VARIABLE.into(),
            ipc::socket(&self.settings.state).into(),
        );
        let target = match &open.placement {
            Placement::Group(group) => Target::Group(group.clone()),
            Placement::SplitWith(other) => match self.log.session(other).map(Session::place) {
                Ok(Some(place)) if self.tabs.contains_key(&TabId(place.tab.clone())) => {
                    Target::Beside(TabId(place.tab.clone()))
                }
                _ => return failed(format!("there is no open session {other}")),
            },
        };
        Ok(Ok((target, launch)))
    }

    fn resumed(&self, open: &OpenTab) -> Result<Option<ono_harnesses::Conversation>, String> {
        let Some(old) = &open.resumed_from else {
            return Ok(None);
        };
        let session = self
            .log
            .session(old)
            .map_err(|_| format!("there is no session {old}"))?;
        if !session.ended() {
            return Err(format!("session {old} is still open"));
        }
        if session.harness() != open.harness {
            return Err(format!("session {old} belongs to another harness"));
        }
        let conversation = session
            .conversation()
            .ok_or_else(|| format!("session {old} never had a conversation"))?;
        Ok(Some(ono_harnesses::Conversation {
            id: conversation.id.clone(),
            transcript: conversation.transcript.clone(),
        }))
    }

    // ─── ono ─────────────────────────────────────────────────────────────────

    /// Whether this caller may be in a tab that onod is still getting to know. Its
    /// hook is worth a short wait, or a new agent could miss its assignment.
    pub fn may_know_soon(&self, caller: Option<ProcessIdentity>) -> bool {
        let expected = self.running.values().any(|r| r.opens) || self.lacks_root();
        expected && caller::session_of(caller, &self.roots) == Err(Refusal::NoTab)
    }

    /// A hook that `ono hook` passed on. A refused one changes nothing.
    pub fn hook(
        &mut self,
        caller: Option<ProcessIdentity>,
        harness: Harness,
        event: &str,
        payload: &[u8],
    ) -> io::Result<HookAnswer> {
        let nothing = Ok(HookAnswer::default());
        let id = match caller::session_of(caller, &self.roots) {
            Ok(id) => id.to_owned(),
            Err(refusal) => {
                let reason = match refusal {
                    Refusal::Unidentified => "its process is unknown",
                    Refusal::NoTab => "it runs in no tab of a session",
                    Refusal::Nested => "another agent in the tab sent it",
                };
                let pid = caller.map_or(0, |c| c.pid);
                self.refuse(harness, event, &format!("{reason} (pid {pid})"));
                return nothing;
            }
        };
        if self.log.session(&id)?.harness() != harness {
            self.refuse(harness, event, &format!("session {id} runs another agent"));
            return nothing;
        }
        let parsed = match self.adapters.get(harness).parse(event, payload) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.refuse(harness, event, &error.to_string());
                return nothing;
            }
        };
        if let Moment::Foreign { reason } = &parsed.moment {
            self.refuse(harness, event, reason);
            return nothing;
        }
        if parsed.asks_approval {
            // Without the worker nobody else may answer, so the agent asks in its tab.
            self.note(&format!("session {id} asks for an approval in its tab"));
        }
        // The prompt first: it may confirm a delivery that is about to run out.
        let mut typed = false;
        if self.catch_up(&id, CATCH_UP_MS)? {
            typed = self.pass_on(&id, &parsed)?;
        } else {
            self.without_rex(|engine| {
                typed = engine.pass_on(&id, &parsed)?;
                Ok(())
            })?;
        }
        if self.log.session(&id)?.ended() {
            return nothing;
        }
        self.log.converse(&id, parsed.conversation, typed)?;
        let Some(assignment) = self.log.session(&id)?.context(&parsed.moment, typed) else {
            return nothing;
        };
        let added = self
            .adapters
            .get(harness)
            .context(&parsed.hook, assignment)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let revision = assignment.revision;
        match added {
            Ok(output) => Ok(HookAnswer {
                output: Some(output),
                injected: Some((id, revision)),
            }),
            Err(error) => {
                self.note(&format!("no assignment for session {id}: {error}"));
                nothing
            }
        }
    }

    fn pass_on(&mut self, id: &str, parsed: &Parsed) -> io::Result<bool> {
        let (moment, prompt) = (parsed.moment.clone(), parsed.prompt.as_deref());
        self.with_tab(id, Purpose::Look, |log, tab, clock| {
            log.hook(id, moment, prompt, tab, clock)
        })
    }

    fn refuse(&mut self, harness: Harness, event: &str, reason: &str) {
        self.note(&format!("refused a {event} hook of {harness:?}: {reason}"));
    }

    /// The harness has its answer, so the conversation holds this revision.
    pub fn answered(&mut self, answer: &HookAnswer) -> io::Result<()> {
        match &answer.injected {
            Some((id, revision)) if self.known(id) => self.log.injected(id, *revision),
            _ => Ok(()),
        }
    }

    /// What to call `focus` on, without the engine's lock.
    pub fn focusing(&self, id: &str) -> Result<(Arc<RexDriver>, TabId), String> {
        let tab = match self.log.session(id) {
            Ok(s) if !s.ended() => s.place().map(|p| TabId(p.tab.clone())),
            _ => None,
        };
        let tab = tab.ok_or_else(|| format!("there is no open session {id}"))?;
        let link = self.link.as_ref().ok_or(NOT_CONNECTED)?;
        Ok((Arc::clone(link.driver()), tab))
    }

    /// Lets the next onod have the state directory.
    pub fn close(&mut self) -> io::Result<()> {
        self.link = None;
        self.log.close()
    }

    pub fn sessions(&self) -> Vec<SessionView> {
        self.log.sessions().map(view).collect()
    }

    pub fn status(&self) -> DaemonStatus {
        DaemonStatus {
            version: env!("CARGO_PKG_VERSION").into(),
            pid: std::process::id(),
            rex: self.settings.rex.clone(),
            rex_error: self.rex_error.clone(),
            sessions: self.tabs.len(),
        }
    }
}

fn report(request: &str, session: &str, result: HostResult) -> HostReport {
    HostReport::HostResult {
        request: request.into(),
        session: session.into(),
        result,
    }
}

fn done(request: &str, session: &str, result: HostResult) -> Next {
    Next::Done(report(request, session, result))
}

fn view(session: &Session) -> SessionView {
    let place = session.place();
    SessionView {
        id: session.id().into(),
        harness: session.harness(),
        tab: place.map(|p| p.tab.clone()),
        cwd: place.map(|p| p.cwd.clone()),
        conversation: session.conversation().map(|c| c.id.clone()),
        resumed_from: place.and_then(|p| p.resumed_from.clone()),
        turn: session.turn().map(str::to_owned),
        hold: session.hold().map(str::to_owned),
        waiting_for: if session.ended() {
            None
        } else {
            session.waiting_for()
        },
        ended: session.ended(),
    }
}

/// A random UUID, which is what Claude Code wants as a session ID.
pub fn new_id() -> io::Result<String> {
    let mut bytes = [0_u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

trait Private {
    fn mode_private(&mut self) -> &mut Self;
}
impl Private for std::fs::DirBuilder {
    fn mode_private(&mut self) -> &mut Self {
        use std::os::unix::fs::DirBuilderExt;
        self.mode(0o700)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::support::Server;
    use ono_rex::{Change, Exit, RecordId, Report, Status, TabRead};
    use std::time::Instant;

    fn until(engine: &mut Engine, what: &str, done: impl Fn(&Engine) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(engine) {
            assert!(Instant::now() < deadline, "waited too long for {what}");
            engine.step().unwrap();
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn command(session: &str, request: &str, action: Action) -> HostCommand {
        HostCommand {
            request: request.into(),
            session: session.into(),
            action,
        }
    }

    fn sleeper(state: &std::path::Path) -> Action {
        Action::Open(Box::new(OpenTab {
            harness: Harness::Claude,
            cwd: state.to_owned(),
            config_dir: state.to_owned(),
            placement: Placement::Group("tests".into()),
            prompt: None,
            model: None,
            resumed_from: None,
            // It takes any arguments, and stays.
            program: Some(state.join("agent")),
            env: BTreeMap::new(),
        }))
    }

    /// An engine on a Rex server of its own.
    fn connected() -> (Engine, Server, PathBuf) {
        let server = Server::start();
        let state = server.socket.with_file_name("onod");
        std::fs::create_dir(&state).unwrap();
        let agent = state.join("agent");
        std::fs::write(&agent, "#!/bin/sh\nwhile :; do sleep 1; done\n").unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&agent, mode).unwrap();
        let mut engine = Engine::open(Settings {
            state: state.clone(),
            rex: server.socket.clone(),
        })
        .unwrap();
        until(&mut engine, "Rex", |e| e.link.is_some());
        (engine, server, state)
    }

    fn work(engine: &mut Engine, command: &HostCommand) -> Work {
        match engine.begin(command).unwrap() {
            Next::Rex(work) => *work,
            Next::Done(report) => panic!("{report:?}"),
            Next::Wait => panic!("another command runs"),
            Next::Unknown => panic!("Rex did not answer an earlier one"),
        }
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_root_process_that_rex_did_not_name_at_first_is_found_later() {
        let (mut engine, _server, state) = connected();
        let mut finished = work(&mut engine, &command("s", "r", sleeper(&state))).run();
        let Answer::Open(Ok((_, root))) = &mut finished.answer else {
            panic!("the tab did not open");
        };
        let agent = root.take();
        assert!(agent.is_some());
        engine.complete(finished).unwrap();
        assert_eq!(
            caller::session_of(agent, &engine.roots),
            Err(Refusal::NoTab)
        );
        until(&mut engine, "the root", |e| !e.roots.is_empty());
        assert_eq!(caller::session_of(agent, &engine.roots), Ok("s"));
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_tab_that_opens_while_rex_reconnects_is_followed() {
        for reconnected in [true, false] {
            let (mut engine, _server, state) = connected();
            // It reports once, so only a read can show that to the next connection.
            let script =
                "#!/bin/sh\nprintf '\\033]7501;state=working\\007'\nwhile :; do sleep 1; done\n";
            std::fs::write(state.join("agent"), script).unwrap();
            let open = command("s", "r", sleeper(&state));
            let work_open = work(&mut engine, &open);
            let driver = Arc::clone(&work_open.driver);
            let finished = work_open.run();
            let Answer::Open(Ok((opened, _))) = &finished.answer else {
                panic!("the tab did not open");
            };
            until(&mut engine, "the agent's report", |_| {
                let read = driver.program_status_records(&opened.tab).unwrap();
                matches!(read, TabRead::Found { records, .. } if !records.is_empty())
            });
            // Meanwhile nothing else runs for this session or request.
            let delete = command("s", "other", Action::Delete { erase: false });
            assert!(matches!(engine.begin(&delete).unwrap(), Next::Wait));
            assert!(matches!(engine.begin(&open).unwrap(), Next::Wait));
            engine.disconnect(&io::Error::other("test")).unwrap();
            if reconnected {
                until(&mut engine, "Rex again", |e| e.link.is_some());
            }

            let report = engine.complete(finished).unwrap();
            assert_eq!(report, Some(super::report("r", "s", HostResult::Ok)));
            assert!(
                engine.link.is_none(),
                "the new connection was not told of the tab"
            );
            let what = format!("the turn, reconnected first: {reconnected}");
            until(&mut engine, &what, |e| {
                e.log.session("s").unwrap().turn().is_some()
            });
            let session = engine.log.session("s").unwrap();
            assert!(!session.closing());
            assert_eq!(session.records()[&RecordId::Main].status, Status::Working);
            let closing = work(&mut engine, &delete).run();
            engine.complete(closing).unwrap();
            until(&mut engine, "the end", |e| {
                e.log.session("s").unwrap().ended()
            });
        }
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_tab_that_closes_before_its_open_is_complete_has_still_ended() {
        let (mut engine, _server, state) = connected();
        let work = work(&mut engine, &command("s", "r", sleeper(&state)));
        let driver = Arc::clone(&work.driver);
        let finished = work.run();
        let Answer::Open(Ok((opened, _))) = &finished.answer else {
            panic!("the tab did not open");
        };
        driver.close(&opened.tab).unwrap();
        let read = driver.reconcile().unwrap().seq;
        // The events are taken in while the tab is unknown.
        until(&mut engine, "the events", |e| {
            e.link.as_ref().is_some_and(|l| l.taken() >= read)
        });
        engine.complete(finished).unwrap();
        until(&mut engine, "the end", |e| {
            e.log.session("s").unwrap().ended()
        });
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_delivery_whose_hook_shows_the_conversation_first_brings_its_assignment() {
        let (mut engine, _server, state) = connected();
        let script = "#!/bin/sh\nprintf '\\033]7501;state=idle\\007'\nwhile :; do sleep 1; done\n";
        std::fs::write(state.join("agent"), script).unwrap();
        let mut finished = work(&mut engine, &command("s", "r", sleeper(&state))).run();
        // The test process stands in for the agent.
        if let Answer::Open(Ok((_, root))) = &mut finished.answer {
            *root = ProcessIdentity::of(std::process::id());
        }
        engine.complete(finished).unwrap();
        let assignment = Assignment {
            role: Role::Worker,
            project_id: None,
            project_name: None,
            instructions: "rules".into(),
            revision: 1,
        };
        engine.assign("s", assignment).unwrap();
        until(&mut engine, "idle", |e| {
            e.log.session("s").unwrap().gate_open()
        });
        let delivery = Delivery {
            message: "m".into(),
            session: "s".into(),
            attempt: "a".into(),
            text: "first".into(),
        };
        let typing = DeliveryResult::Busy {
            state: BusyState::Typing,
        };
        assert_eq!(engine.deliver(&delivery).unwrap(), typing);
        let caller = ProcessIdentity::of(std::process::id());
        let mut prompt = |text: &str| {
            let payload = serde_json::json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "conversation",
                "prompt": text,
            });
            let payload = serde_json::to_vec(&payload).unwrap();
            let answer = engine
                .hook(caller, Harness::Claude, "UserPromptSubmit", &payload)
                .unwrap();
            engine.answered(&answer).unwrap();
            answer.output.is_some()
        };
        // The start hook was missed. The delivered text has the assignment in it.
        assert!(!prompt("[ono [\"m\",\"a\"]]\nfirst"));
        assert!(!prompt("second"));
        assert_eq!(
            engine.deliver(&delivery).unwrap(),
            DeliveryResult::Delivered
        );
    }

    /// Rex carried the open out, but its answer never came.
    fn unanswered(engine: &mut Engine, open: &HostCommand) {
        let mut finished = work(engine, open).run();
        finished.answer = Answer::Open(Err(OpenError::Unanswered(io::ErrorKind::TimedOut.into())));
        assert_eq!(engine.complete(finished).unwrap(), None);
    }

    fn answer(engine: &mut Engine, command: &HostCommand) -> HostResult {
        match engine.begin(command).unwrap() {
            Next::Done(HostReport::HostResult {
                session, result, ..
            }) => {
                assert_eq!(session, "s");
                result
            }
            _ => panic!("no answer yet"),
        }
    }

    fn reporting(state: &std::path::Path, status: &str, then: &str) {
        let script = format!("#!/bin/sh\nprintf '\\033]7501;state={status}\\007'\n{then}\n");
        std::fs::write(state.join("agent"), script).unwrap();
    }

    fn tab_count(engine: &Engine) -> usize {
        let driver = engine.link.as_ref().unwrap().driver();
        driver.reconcile().unwrap().tabs.len()
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_tab_whose_open_got_no_answer_is_found_and_followed() {
        for restarted in [false, true] {
            let (mut engine, server, state) = connected();
            reporting(&state, "working", "while :; do sleep 1; done");
            let open = command("s", "r", sleeper(&state));
            unanswered(&mut engine, &open);
            // Until onod knows, nobody is told anything and nothing else happens.
            let erase = command("s", "other", Action::Delete { erase: true });
            let again = command("t", "r", sleeper(&state));
            for early in [&open, &again, &erase] {
                assert!(matches!(engine.begin(early).unwrap(), Next::Unknown));
            }
            engine.disconnect(&io::Error::other("test")).unwrap();
            if restarted {
                drop(engine);
                engine = Engine::open(Settings {
                    state: state.clone(),
                    rex: server.socket.clone(),
                })
                .unwrap();
                assert!(matches!(engine.begin(&open).unwrap(), Next::Unknown));
            }
            until(&mut engine, "the turn", |e| {
                let session = e.log.session("s");
                session.is_ok_and(|s| s.turn().is_some())
            });
            assert_eq!(answer(&mut engine, &again), HostResult::Ok);
            assert_eq!(tab_count(&engine), 1);
            let session = engine.log.session("s").unwrap();
            assert_eq!(session.place().unwrap().cwd, state);
            until(&mut engine, "the root", |e| e.roots.contains_key("s"));
            let closing = work(&mut engine, &erase).run();
            engine.complete(closing).unwrap();
            until(&mut engine, "the end", |e| {
                e.log.session("s").is_err() || e.log.session("s").unwrap().ended()
            });
        }
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn an_open_that_never_reached_rex_fails_and_takes_no_other_tab() {
        let (mut engine, server, state) = connected();
        // Not onod's, though it looks like it.
        let other = Launch {
            program: state.join("agent").into(),
            args: vec![],
            cwd: state.clone(),
            env: BTreeMap::new(),
            mark: "ono s".into(),
        };
        let driver = Arc::clone(engine.link.as_ref().unwrap().driver());
        driver.open("tests", &other).unwrap();
        let open = command("s", "r", sleeper(&state));
        // Rex never got the request.
        let Work {
            request,
            session,
            driver,
            ..
        } = work(&mut engine, &open);
        let error = OpenError::Unanswered(io::ErrorKind::TimedOut.into());
        let finished = Finished {
            request,
            session,
            driver,
            answer: Answer::Open(Err(error)),
        };
        assert_eq!(engine.complete(finished).unwrap(), None);
        drop(engine);
        let mut engine = Engine::open(Settings {
            state,
            rex: server.socket.clone(),
        })
        .unwrap();
        until(&mut engine, "Rex again", |e| e.link.is_some());
        let deadline = Instant::now() + Duration::from_secs(20);
        while matches!(engine.begin(&open).unwrap(), Next::Unknown) {
            assert!(Instant::now() < deadline, "it never failed");
            engine.step().unwrap();
            thread::sleep(Duration::from_millis(10));
        }
        let result = answer(&mut engine, &open);
        assert!(matches!(result, HostResult::Failed { .. }), "{result:?}");
        assert!(!engine.known("s"));
        assert!(engine.tabs.is_empty());
        // Nothing keeps onod looking, and only the other tab stays.
        assert!(engine.unanswered.is_empty());
        let files = std::fs::read_dir(&engine.settings.state).unwrap();
        let mut names = files.map(|f| f.unwrap().file_name().into_string().unwrap());
        assert!(!names.any(|name| name.ends_with(".proof")));
        until(&mut engine, "the placeholder to go", |e| tab_count(e) == 1);
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn an_open_whose_tab_is_unclear_stays_unanswered() {
        let (mut engine, _server, state) = connected();
        let first = work(&mut engine, &command("s", "r", sleeper(&state))).run();
        engine.complete(first).unwrap();
        let (tab, _) = engine.tabs.first_key_value().unwrap();
        let tab = tab.clone();
        let open = command("t", "q", sleeper(&state));
        unanswered(&mut engine, &open);
        let driver = Arc::clone(engine.link.as_ref().unwrap().driver());
        let taken = Outcome::Opened(link::read(&driver, tab.clone()).unwrap());
        for outcome in [Outcome::Ambiguous, taken] {
            let listing = link::list(&driver).unwrap();
            engine.settle_open("q", outcome, &listing, &driver).unwrap();
            assert!(matches!(engine.begin(&open).unwrap(), Next::Unknown));
            assert_eq!(engine.tabs.get(&tab).map(String::as_str), Some("s"));
            assert!(!engine.known("t"));
        }
    }

    /// The listing already tells of the exit while the end of the turn still waits.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_listed_exit_comes_after_the_reports_before_it() {
        let (mut engine, _server, state) = connected();
        reporting(&state, "working", "while :; do sleep 1; done");
        let open = work(&mut engine, &command("s", "r", sleeper(&state))).run();
        engine.complete(open).unwrap();
        until(&mut engine, "the turn", |e| {
            e.log.session("s").is_ok_and(|s| s.turn().is_some())
        });
        let tab = engine.tabs.keys().next().unwrap().clone();
        let link = engine.link.as_mut().unwrap();
        let tabs = link.driver().reconcile().unwrap().tabs;
        let (record, working) = tabs[&tab].records.first_key_value().unwrap();
        let report = Report {
            status: Status::Idle,
            updated_at: working.updated_at + 1,
        };
        let record = record.clone();
        let seq = link.inject(tab.clone(), Change::Reported { record, report });
        let exit = Exit {
            exit_code: 7,
            error: None,
        };
        link.exited(tab, seq, exit);
        until(&mut engine, "the end", |e| {
            e.log.session("s").is_ok_and(Session::ended)
        });
        let events = engine.log.session("s").unwrap().events();
        let at = |wanted: fn(&Lifecycle) -> bool| events.iter().position(|e| wanted(&e.event));
        let turn = at(|e| matches!(e, Lifecycle::TurnEnded { .. }));
        let end = at(|e| matches!(e, Lifecycle::Ended { .. }));
        assert!(turn.is_some() && turn < end, "{turn:?} {end:?}");
    }

    /// Rex keeps the tab of a program that fails at once, so the tab alone does
    /// not tell.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn an_agent_that_fails_at_launch_unseen_has_still_ended() {
        for answered in [true, false] {
            let (mut engine, _server, state) = connected();
            std::fs::write(state.join("agent"), "#!/bin/sh\nexit 7\n").unwrap();
            // If it took a moment longer to fail, Rex closed the tab.
            let (id, finished) = (0..20)
                .find_map(|n| {
                    let id = format!("s{n}");
                    let open = command(&id, &format!("r{n}"), sleeper(&state));
                    let finished = work(&mut engine, &open).run();
                    let driver = engine.link.as_ref().unwrap().driver();
                    let Answer::Open(Ok((opened, _))) = &finished.answer else {
                        panic!("the tab did not open");
                    };
                    let deadline = Instant::now() + Duration::from_secs(10);
                    let kept = loop {
                        match link::list(driver).unwrap().remove(&opened.tab) {
                            Some(tab) if tab.exit.is_none() => {}
                            other => break other.is_some(),
                        }
                        assert!(Instant::now() < deadline, "the agent never exited");
                    };
                    kept.then_some((id, finished))
                })
                .expect("Rex kept no tab");
            // The event of the exit is lost with this connection.
            engine.disconnect(&io::Error::other("test")).unwrap();
            if answered {
                engine.complete(finished).unwrap();
            } else {
                let error = OpenError::Unanswered(io::ErrorKind::TimedOut.into());
                let answer = Answer::Open(Err(error));
                let finished = Finished { answer, ..finished };
                assert_eq!(engine.complete(finished).unwrap(), None);
            }
            until(&mut engine, "the end", |e| {
                e.log.session(&id).is_ok_and(Session::ended)
            });
            let events = engine.log.session(&id).unwrap().events();
            let reason = events.iter().find_map(|e| match e.event {
                Lifecycle::Ended { reason, .. } => Some(reason),
                _ => None,
            });
            assert_eq!(reason, Some(EndReason::Crashed));
        }
    }
}
