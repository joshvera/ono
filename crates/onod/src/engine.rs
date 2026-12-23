//! Everything onod does, one step at a time. The daemon holds a lock around it.
use crate::{
    caller::{self, Refusal, Roots},
    clock::SystemClock,
    delivery::{Clock, Conversation, Place, Session, Slot},
    ipc::{self, DaemonStatus, OpenTab, Placement, SessionView},
    link::{Link, Purpose, Queue, Target, View},
    log::Log,
    process::ProcessIdentity,
    requests::Requests,
};
use ono_harnesses::{
    Agy, Claude, Codex, HarnessAdapter, HarnessError, Hook, LaunchRequest, Moment, Pi, event::*,
};
use ono_rex::{Launch, Snapshot, TabId};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

const RECONNECT_MS: u64 = 1000;
/// How often a read is repeated that Rex did not answer.
const RETRY_MS: u64 = 250;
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
    connecting: Option<mpsc::Receiver<io::Result<(Link, Snapshot)>>>,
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
        let mut wait = Duration::from_millis(if self.connecting.is_some() { 20 } else { 200 });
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
        // A tab that was hidden when onod connected is back.
        let session = self.log.session(id)?;
        if purpose == Purpose::Recover
            && !session.closing()
            && !session.ended()
            && !self.roots.contains_key(id)
            && let Some(Ok(snapshot)) = self.link.as_ref().map(Link::snapshot)
        {
            self.find_roots(&snapshot);
        }
        Ok(())
    }

    /// Hooks are matched by the root process of each tab.
    fn find_roots(&mut self, snapshot: &Snapshot) {
        for (tab, found) in &snapshot.tabs {
            if let Some(id) = self.tabs.get(tab) {
                match found.root_pid.and_then(ProcessIdentity::of) {
                    Some(root) => self.roots.insert(id.clone(), root),
                    None => self.roots.remove(id),
                };
            }
        }
    }

    fn connect(&mut self) -> io::Result<()> {
        let Some(attempt) = &self.connecting else {
            // No tab opens without a link, so this list stays complete.
            let tabs: Vec<_> = self.tabs.keys().cloned().collect();
            let rex = self.settings.rex.clone();
            let (done, attempt) = mpsc::channel();
            thread::spawn(move || {
                let linked = Link::connect(&rex, &tabs)
                    .and_then(|link| link.snapshot().map(|snapshot| (link, snapshot)));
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
        let (link, snapshot) = match linked {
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
        self.find_roots(&snapshot);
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
        self.rex_error = Some(error.to_string());
        self.connect_at = self.clock.awake_ms();
        for id in self.tabs.values() {
            self.log.gap(id)?;
        }
        Ok(())
    }

    /// Handles every event that has arrived.
    fn pump(&mut self) -> io::Result<()> {
        while let Some(link) = &mut self.link {
            let Some((tab, change, held)) = link.next() else {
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
    pub fn command(&mut self, command: &HostCommand) -> io::Result<HostReport> {
        let HostCommand {
            request, session, ..
        } = command;
        // Whether Rex is there has to be known before anything is written down.
        self.pump()?;
        let (session, result) = match (self.requests.answer(request), &command.action) {
            (Some(stored), _) => stored,
            (None, Action::Open(_)) if self.link.is_none() => (
                session.clone(),
                HostResult::Failed {
                    reason: "Rex is not connected".into(),
                },
            ),
            (None, Action::Open(open)) => {
                self.requests.start(request, session)?;
                // Even if Rex gave no answer, a tab may have opened. Another
                // attempt could open a second one.
                let result = self.open_tab(session, open)?;
                self.requests.finish(request, session, &result)?;
                (session.clone(), result)
            }
            (None, Action::Delete { erase }) => {
                // Closing twice does no harm, so only success is final.
                let result = self.delete(session, *erase)?;
                if result == HostResult::Ok {
                    self.requests.finish(request, session, &result)?;
                }
                (session.clone(), result)
            }
        };
        Ok(HostReport::HostResult {
            request: request.clone(),
            session,
            result,
        })
    }

    fn open_tab(&mut self, id: &str, open: &OpenTab) -> io::Result<HostResult> {
        let failed = |reason: String| Ok(HostResult::Failed { reason });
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
        let beside = match &open.placement {
            Placement::Group(_) => None,
            Placement::SplitWith(other) => match self.log.session(other) {
                Ok(s) if !s.ended() => s.place().map(|p| TabId(p.tab.clone())),
                _ => return failed(format!("there is no open session {other}")),
            },
        };
        let target = match (&open.placement, &beside) {
            (_, Some(tab)) => Target::Beside(tab),
            (Placement::Group(group) | Placement::SplitWith(group), None) => Target::Group(group),
        };
        let Some(link) = &mut self.link else {
            return failed("Rex is not connected".into());
        };
        let tab = match link.open(target, &launch) {
            Ok(tab) => tab,
            Err(error) => return failed(format!("Rex did not open the tab: {error}")),
        };
        let root = link
            .snapshot()
            .ok()
            .and_then(|snapshot| snapshot.tabs.get(&tab)?.root_pid)
            .and_then(ProcessIdentity::of);
        let place = Place {
            tab: tab.0.clone(),
            cwd: open.cwd.clone(),
            config_dir: open.config_dir.clone(),
            resumed_from: open.resumed_from.clone(),
        };
        self.log.place(id, open.harness, &self.boot, place)?;
        self.tabs.insert(tab, id.to_owned());
        if let Some(root) = root {
            self.roots.insert(id.to_owned(), root);
        }
        self.note(&format!("opened session {id}"));
        Ok(HostResult::Ok)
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

    /// Closes the tab. Its `ended` follows from Rex as for any other tab.
    fn delete(&mut self, id: &str, erase: bool) -> io::Result<HostResult> {
        let Ok(session) = self.log.session(id) else {
            return Ok(HostResult::Ok);
        };
        if !session.ended() {
            let closing = session.closing();
            let tab = self.tab(id)?.ok_or(io::ErrorKind::NotFound)?;
            let Some(link) = &self.link else {
                return Ok(HostResult::Failed {
                    reason: "Rex is not connected".into(),
                });
            };
            match link.close(&tab) {
                Ok(()) => {}
                // A hidden tab ends by itself.
                Err(e) if closing && e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Ok(HostResult::Failed {
                        reason: format!("Rex did not close the tab: {e}"),
                    });
                }
            }
        }
        if erase {
            self.log.erase(id)?;
        }
        Ok(HostResult::Ok)
    }

    // ─── ono ─────────────────────────────────────────────────────────────────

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
        self.log.converse(&id, parsed.conversation)?;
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

    pub fn focus(&self, id: &str) -> Result<(), String> {
        let tab = match self.log.session(id) {
            Ok(s) if !s.ended() => s.place().map(|p| TabId(p.tab.clone())),
            _ => None,
        };
        let tab = tab.ok_or_else(|| format!("there is no open session {id}"))?;
        let link = self.link.as_ref().ok_or("Rex is not connected")?;
        link.focus(&tab).map_err(|e| e.to_string())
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
