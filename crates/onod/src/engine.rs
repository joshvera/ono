//! Everything onod does, one step at a time. The daemon holds a lock around it.
use crate::{
    background::{self, Background, Heard, Sender},
    caller::{self, Refusal, Roots},
    clock::SystemClock,
    config::Config,
    decision::{Decisions, Restarts},
    delivery::{Adoption, Clock, Conversation, Injection, Place, Session, Sighting, Slot},
    ipc::{self, DaemonStatus, OpenTab, Placement, SessionView, StrayTab},
    link::{self, Ask, Link, Listing, Opened, Purpose, Queue, Said, Target, View},
    log::Log,
    names::{self, Era, Label, Names, Seen},
    opens::{self, Mux, Now, Opens, Reply, Verdict},
    placeholder,
    process::ProcessIdentity,
    requests::Plan,
    worker::{
        WorkerStatus,
        link::{Approval, Approvals, Link as WorkerLink},
    },
};
use ono_harnesses::{
    Agy, Claude, Codex, HarnessAdapter, HarnessError, Hook, LaunchRequest, Moment, Pi, event::*,
    trust::TrustedWorkspace,
};
use ono_rex::{
    Change, Launch, MuxDriver, OpenError, OpenedAs, Program, RexDriver, TabId, WindowChange,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

mod adoption;
pub(crate) use adoption::Adopted;
mod deciding;
mod restarting;
pub(crate) use deciding::{Question, Restarted, Told};
pub(crate) use restarting::{CloseOf, Refused};

const NOT_CONNECTED: &str = "Rex is not connected";
const RECONNECT_MS: u64 = 1000;
/// How often a read is repeated that Rex did not answer.
const RETRY_MS: u64 = 250;
const MAX_LOOK_MS: u64 = 5000;
/// Any program can report a status, as often as it likes, so not at each report.
const MEET_MS: u64 = 1000;
/// A tab that closes takes its agent with it. Its own events tell of that.
const GONE_MS: u64 = 1000;
/// What a prompt hook may cost altogether is a second, half of it for the read.
const CATCH_UP_MS: u64 = 300;

/// Where onod keeps its state, and the one Rex server it works with.
#[derive(Debug, Clone)]
pub struct Settings {
    pub state: PathBuf,
    pub rex: PathBuf,
    /// The command that runs `placeholder::run`.
    pub placeholder: Vec<OsString>,
    /// Which link to a worker a person has approved.
    pub approvals: Approvals,
    /// Which decision about a prompt a person has approved.
    pub decisions: Decisions,
    /// Which restart a person has approved.
    pub restarts: Restarts,
}

/// This program itself as a placeholder. Its `main` has to know the argument.
pub fn own_placeholder() -> io::Result<Vec<OsString>> {
    Ok(vec![std::env::current_exe()?.into(), "placeholder".into()])
}

/// Rex, as far as `opens` has to ask it.
struct Asked {
    driver: Arc<RexDriver>,
    placeholder: Vec<OsString>,
}
impl Mux for Asked {
    fn reopen(&self, key: &str, opened_as: OpenedAs, file: &Path) -> io::Result<String> {
        let mut command = self.placeholder.iter().cloned();
        let launch = Launch {
            program: command.next().ok_or(io::ErrorKind::InvalidInput)?,
            args: command.collect(),
            cwd: "/".into(),
            env: BTreeMap::from([(placeholder::FILE_VARIABLE.into(), file.into())]),
            env_remove: Default::default(),
            key: String::new(),
        };
        self.driver.reopen(key, opened_as, &launch)
    }
    fn tabs(&self) -> io::Result<(u64, Vec<TabId>)> {
        let tabs = self.driver.tabs()?;
        Ok((tabs.seq, tabs.labels.into_keys().collect()))
    }
    fn program(&self, tab: &TabId) -> io::Result<Option<String>> {
        Ok(self.driver.program(tab)?.map(|program| program.name))
    }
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
    Delete {
        erase: bool,
    },
    /// Takes over an agent that a person started. `label` is what its tab was called.
    Adopt {
        label: Label,
    },
    /// This machine cannot do it, unless this very request was carried out before.
    Refuse {
        reason: String,
    },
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
    /// It was refused, but its tab may be one that onod does not know yet.
    pub is_early: bool,
    injected: Option<Injection>,
}

/// A look through Rex's tabs.
struct Look {
    driver: Arc<RexDriver>,
    answer: mpsc::Receiver<io::Result<Found>>,
}
struct Found {
    /// What Rex says about each open that it never answered, by request, with the
    /// first read of a tab that turned up.
    replies: Vec<(String, Reply, Option<Opened>)>,
    /// The first read of each tab with an agent that no session knows, by block.
    strangers: Vec<(String, Opened)>,
    listing: Listing,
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
                    let root = tabs.and_then(|tabs| tabs.get(opened.tab.block())?.root);
                    (opened, root)
                }))
            }
            Call::Close { tab, erase } => Answer::Close {
                erase,
                closed: link::close(&driver, &tab),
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
    opens: Opens,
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
    rex_error: Option<String>,
    connect_at: u64,
    /// Live sessions by their tab's block, and the root process of each one's tab.
    /// Where the tab is stands in the log.
    tabs: BTreeMap<String, String>,
    /// Of an agent that a person started, that agent itself.
    roots: Roots,
    /// Blocks of no session that may have an agent which a person started.
    strangers: BTreeSet<String>,
    /// Those that are being read. Their events wait until that is done.
    reading: BTreeSet<String>,
    /// Which session has a conversation of Codex's shared daemon. onod forgets it
    /// when it stops, since the conversation may go on in another tab meanwhile.
    ties: BTreeMap<String, String>,
    /// Hooks of sessions that Claude Code has moved to a daemon of its own.
    background: Background,
    /// Since when an agent that a person started has been gone, by session.
    gone: BTreeMap<String, u64>,
    /// Those whose tab goes on without them, once these events have been handled.
    left: BTreeMap<String, u64>,
    retry_at: BTreeMap<String, u64>,
    /// Assignments of sessions that have no tab yet. The worker sends them ahead of the
    /// command that opens it, and all of them again on every connection.
    early: BTreeMap<String, Assignment>,
    /// Names of such sessions, with the count of renames that the worker has taken.
    early_names: BTreeMap<String, (Label, u32)>,
    /// What the tabs of agents are called that nobody has adopted, by session.
    seen: BTreeMap<String, Seen>,
    /// When to forget those that have ended.
    forget_at: BTreeMap<String, u64>,
    asks: adoption::Asks,
    questions: deciding::Questions,
    /// A restart is under way.
    restarting: bool,
    /// The approval that has started the last one.
    restart_spent: Option<String>,
    /// When to read a window's label again that Rex did not tell.
    label_at: BTreeMap<String, u64>,
    /// The link that they came over. It has the token's hash only.
    early_from: Option<Approval>,
    worker: WorkerStatus,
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
        let own = settings.placeholder.first().map(Path::new);
        let own = own.and_then(|p| p.file_name()).unwrap_or_default();
        let opens = Opens::open(&settings.state, &own.to_string_lossy(), &log)?;
        let background = Background::open(&settings.state)?;
        let journal = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(settings.state.join("onod.log"))?;
        let tabs = log
            .sessions()
            .filter(|s| !s.ended())
            .filter_map(|s| {
                let tab = TabId(s.place()?.tab.clone());
                Some((tab.block().to_owned(), s.id().to_owned()))
            })
            .collect();
        let by_hand = log.sessions().filter(|s| !s.ended());
        let roots = by_hand
            .filter_map(|s| Some((s.id().to_owned(), s.by_hand()?)))
            .collect();
        let mut engine = Self {
            settings,
            log,
            opens,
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
            rex_error: Some("not connected yet".into()),
            connect_at: 0,
            tabs,
            roots,
            strangers: BTreeSet::new(),
            reading: BTreeSet::new(),
            ties: BTreeMap::new(),
            background,
            gone: BTreeMap::new(),
            left: BTreeMap::new(),
            retry_at: BTreeMap::new(),
            early: BTreeMap::new(),
            early_names: BTreeMap::new(),
            seen: BTreeMap::new(),
            forget_at: BTreeMap::new(),
            asks: adoption::Asks::default(),
            questions: deciding::Questions::default(),
            restarting: false,
            restart_spent: None,
            label_at: BTreeMap::new(),
            early_from: None,
            worker: WorkerStatus::default(),
        };
        let now = engine.clock.awake_ms();
        for id in engine.tabs.values().cloned().collect::<Vec<_>>() {
            if engine.is_managed(&id) {
                engine.log.names(&id, |names| names.gap(now))?;
            } else {
                engine.watch_label(&id);
            }
        }
        engine.note("started");
        engine.write_notes();
        Ok(engine)
    }

    /// One line in onod's own log. Losing one is no reason to stop.
    pub fn note(&mut self, line: &str) {
        let at = self.clock.unix_ms();
        let line = line.replace('\n', " ");
        let _ = writeln!(self.journal, "{}.{:03} {line}", at / 1000, at % 1000);
    }

    /// What became of deliveries, which only the session log knows.
    fn write_notes(&mut self) {
        for note in self.log.drain_notes() {
            self.note(&note.to_string());
        }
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
        self.notice_the_gone(&live)?;
        self.look()?;
        // It may have found exits.
        self.pump()?;
        self.keep_names()?;
        self.forget_the_ended(self.clock.awake_ms())?;
        let labels = self.link.as_ref().is_some_and(Link::asks_any);
        let asked = labels || self.connecting.is_some() || self.looking.is_some();
        let mut wait = Duration::from_millis(if asked { 20 } else { 200 });
        for id in live {
            let session = self.log.session(&id)?;
            let typing = matches!(session.slot(), Slot::Typing { .. });
            let repeated = session.wants_read();
            if session.is_urgent() {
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
        self.write_notes();
        Ok((self.link.as_ref().map(Link::queue), wait))
    }

    fn tick(&mut self, id: &str) -> io::Result<()> {
        let session = self.log.session(id)?;
        // Rex can still show the tab as open. It would say `ready`, and get no prompt.
        if session.is_out_of_reach() && self.is_being_closed(id) {
            return Ok(());
        }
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
            let read = std::mem::take(&mut self.reading);
            if found.is_none() {
                self.strangers.extend(read);
            }
            if let Some(found) = found.filter(|_| current) {
                let Found {
                    replies,
                    strangers,
                    listing,
                } = found;
                // What has happened since may be about these tabs.
                self.pump()?;
                for (request, reply, opened) in replies {
                    self.hear(&request, reply, opened, &listing, &driver)?;
                }
                for (block, opened) in strangers {
                    self.meet(&block, opened, &listing)?;
                }
                self.learn(listing);
            }
        }
        let now = self.clock.awake_ms();
        // Until each open has its answer, its tab could be among the strangers.
        let meets = !self.strangers.is_empty() && self.opens.opening().next().is_none();
        let gone = self.gone.values().any(|since| now >= since + GONE_MS);
        if !self.lacks_root() && !self.opens.any_unanswered() && !meets && !gone {
            self.look_wait = RETRY_MS;
            return Ok(());
        }
        let Some(link) = self.link.as_ref().filter(|_| now >= self.look_at) else {
            return Ok(());
        };
        self.look_at = now + self.look_wait;
        self.look_wait = (self.look_wait * 2).min(MAX_LOOK_MS);
        let driver = Arc::clone(link.driver());
        let questions = self.opens.questions()?;
        if meets {
            self.look_at = self.look_at.max(now + MEET_MS);
            // What happens to them from here on comes after their first read.
            self.reading = std::mem::take(&mut self.strangers);
        }
        let strangers = self.reading.clone();
        let asked = Asked {
            driver: Arc::clone(&driver),
            placeholder: self.settings.placeholder.clone(),
        };
        let (done, answer) = mpsc::channel();
        thread::spawn(move || {
            let mut replies = Vec::new();
            for question in questions {
                // Whatever fails here is asked again, and holds up nothing else.
                let now = || opens::Moment {
                    awake_ms: SystemClock.awake_ms(),
                    since_boot_ms: SystemClock.since_boot_ms(),
                };
                if let Ok(reply) = question.ask(&asked, now) {
                    replies.push((question.request, reply));
                }
            }
            let found = link::list(&asked.driver).map(|listing| {
                // Last, so that little can happen before onod follows the tab.
                let read = |(request, reply)| {
                    let opened = match &reply {
                        Reply::Seen {
                            tab: Some((tab, true)),
                            ..
                        } => Some(link::read(&asked.driver, tab.clone()).ok()?),
                        _ => None,
                    };
                    Some((request, reply, opened))
                };
                let replies = replies.into_iter().filter_map(read).collect();
                let strangers = strangers.into_iter().filter_map(|block| {
                    let listed = listing.get(&block).filter(|l| l.agent.is_some())?;
                    let opened = link::read(&asked.driver, listed.tab.clone()).ok()?;
                    Some((block, opened))
                });
                Found {
                    replies,
                    strangers: strangers.collect(),
                    listing,
                }
            });
            // The link may have broken meanwhile.
            let _ = done.send(found);
        });
        self.looking = Some(Look { driver, answer });
        Ok(())
    }

    /// Takes in what Rex says about an open that it never answered.
    fn hear(
        &mut self,
        request: &str,
        reply: Reply,
        opened: Option<Opened>,
        listing: &Listing,
        driver: &Arc<RexDriver>,
    ) -> io::Result<()> {
        let Some(link) = &self.link else {
            return Ok(());
        };
        let mut opening = self.opens.opening();
        let Some((_, session)) = opening.find(|(r, _)| *r == request) else {
            return Ok(());
        };
        let session = session.to_owned();
        drop(opening);
        let heard = matches!(reply, Reply::Heard { .. });
        let found = opened.is_some();
        let block = self.opens.answer(request).map(|(block, _)| block);
        let now = Now {
            instance: link.instance(),
            awake_ms: self.clock.awake_ms(),
            handled: link.taken(),
            news: block.and_then(|block| link.news(block)),
        };
        let result = match (self.opens.take(request, reply, now), opened) {
            (Verdict::Opened(_), Some(opened)) if link.stays(&opened) => {
                let root = listing.get(opened.tab.block()).and_then(|l| l.root);
                self.follow(request, &session, opened, root, driver)?;
                HostResult::Ok
            }
            (Verdict::NoTab, _) => {
                self.note(&format!("session {session} has no tab"));
                HostResult::Failed {
                    reason: "Rex did not answer, and there is no tab".into(),
                }
            }
            _ => {
                if heard || found {
                    // The next question is another one, or the tab has just moved.
                    self.look_wait = RETRY_MS;
                    self.look_at = 0;
                }
                return Ok(());
            }
        };
        self.opens.finish(request, &session, &result)
    }

    /// A person has started this agent, so its tab gets a session of its own.
    fn meet(&mut self, block: &str, opened: Opened, listing: &Listing) -> io::Result<()> {
        let Some(link) = &self.link else {
            return Ok(());
        };
        let ours = self.tabs.contains_key(block) || self.opens.opening().next().is_some();
        // If it is not registered, `learn` finds it again.
        let Some(listed) = listing.get(block).filter(|_| !ours && link.stays(&opened)) else {
            return Ok(());
        };
        let Some((harness, agent)) = listed.agent.filter(|(_, agent)| agent.is_running()) else {
            return Ok(());
        };
        let id = new_id()?;
        let place = Place {
            tab: opened.tab.0.clone(),
            cwd: listed.cwd.clone().unwrap_or_default(),
            config_dir: None,
            resumed_from: None,
            by_hand: Some(agent),
            effort_only: false,
        };
        self.log
            .place(&id, harness, &self.boot, place, Names::default())?;
        self.tabs.insert(block.to_owned(), id.clone());
        self.roots.insert(id.clone(), agent);
        self.watch_label(&id);
        self.note(&format!("a person started {harness:?}: session {id}"));
        if let Some(link) = &mut self.link {
            link.adopt(opened);
        }
        Ok(())
    }

    /// An agent that a person started can end without its tab.
    fn notice_the_gone(&mut self, live: &[String]) -> io::Result<()> {
        let now = self.clock.awake_ms();
        for id in live {
            let session = self.log.session(id)?;
            let gone = session.by_hand().is_some_and(|agent| !agent.is_running());
            // Rex may have nothing more to say about it.
            let read = !session.closing() || session.out_of_sight();
            if gone && read && !session.ended() {
                if !self.gone.contains_key(id) {
                    self.look_wait = RETRY_MS;
                    self.look_at = now + GONE_MS;
                    self.gone.insert(id.clone(), now);
                }
            } else {
                self.gone.remove(id);
                self.left.remove(id);
            }
        }
        Ok(())
    }

    /// Ends the sessions of agents that have left their tab, as far as every event
    /// up to then has been handled. Another agent may run there by now.
    fn let_go(&mut self) -> io::Result<()> {
        let Some(link) = &self.link else {
            return Ok(());
        };
        let blocks = self.tabs.iter();
        let ready = blocks.filter_map(|(block, id)| {
            let seq = self.left.get(id)?;
            let session = self.log.session(id).ok()?;
            let read = !session.closing() || session.out_of_sight();
            (read && link.processed(block) >= *seq).then(|| (block.clone(), id.clone()))
        });
        for (block, id) in ready.collect::<Vec<_>>() {
            self.log.leave(&id)?;
            self.retire(&id)?;
            self.strangers.insert(block);
        }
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
        for (block, listed) in listing {
            let Some(id) = self.tabs.get(&block) else {
                if listed.agent.is_some() {
                    self.strangers.insert(block);
                }
                continue;
            };
            let by_hand = self.log.session(id).ok().and_then(Session::by_hand);
            match (by_hand, listed.root) {
                (None, Some(root)) => {
                    self.roots.insert(id.clone(), root);
                }
                // Without a root, Rex tells how the tab's program ended.
                (Some(agent), Some(root)) if root != agent && self.gone.contains_key(id) => {
                    self.left.insert(id.clone(), listed.seq);
                }
                _ => {}
            }
            if let (Some((seq, exit)), Some(link)) = (listed.exit, &mut self.link) {
                link.exited(block, seq, exit);
            }
        }
    }

    fn connect(&mut self) -> io::Result<()> {
        let Some(attempt) = &self.connecting else {
            // `complete` starts over if a tab opened that is not on this list.
            let tabs = self.tabs.values().filter_map(|id| self.tab(id).ok()?);
            let tabs: Vec<_> = tabs.collect();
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
        self.strangers.clear();
        self.reading.clear();
        self.left.clear();
        self.look_at = 0;
        self.opens.gap();
        self.rex_error = Some(error.to_string());
        self.connect_at = self.clock.awake_ms();
        self.label_at.clear();
        self.seen.values_mut().for_each(Seen::moved);
        for id in self.tabs.values() {
            self.log.gap(id)?;
            self.log.names(id, |names| names.gap(self.connect_at))?;
        }
        Ok(())
    }

    // ─── Names ───────────────────────────────────────────────────────────────

    fn era(&self) -> Option<Era> {
        Some(Era {
            instance: self.link.as_ref()?.instance().to_owned(),
            boot: self.boot.clone(),
        })
    }

    fn has_names(&self, id: &str) -> bool {
        self.log.session(id).is_ok_and(|s| s.names().is_some())
    }

    /// The sessions with a name whose tab was in this window when it was last in one.
    fn last_in_window(&self, window: &str) -> Vec<String> {
        let is_there = |id: &&String| {
            let names = self.log.session(id).ok().and_then(Session::names);
            names.is_some_and(|names| names.window() == Some(window))
        };
        self.tabs.values().filter(is_there).cloned().collect()
    }

    /// The tab may be in another window now.
    fn tab_moved(&mut self, id: &str) -> io::Result<()> {
        if let Some(link) = &mut self.link {
            link.moved(id);
        }
        self.label_at.remove(id);
        match self.seen.get_mut(id) {
            Some(seen) => seen.moved(),
            None => self.log.names(id, Names::moved)?,
        }
        Ok(())
    }

    /// The agent whose name a window had is in it no longer. Another one takes over.
    fn vacate(&mut self, window: &str) -> io::Result<()> {
        for id in self.last_in_window(window) {
            let names = self.log.session(&id)?.names();
            if names.is_some_and(|names| names.is_guest() && names.is_here()) {
                self.tab_moved(&id)?;
            }
        }
        Ok(())
    }

    fn window_changed(&mut self, change: &WindowChange) -> io::Result<()> {
        let (Some(era), awake_ms) = (self.era(), self.clock.awake_ms()) else {
            return Ok(());
        };
        let now = names::Now {
            awake_ms,
            era: &era,
        };
        match change {
            WindowChange::Moved(tab) => {
                if let Some(id) = self.tabs.get(tab.block()).cloned() {
                    self.tab_moved(&id)?;
                }
            }
            WindowChange::Labeled(at) => {
                self.seen.values_mut().for_each(|seen| seen.labeled(at));
                for id in self.tabs.values().cloned().collect::<Vec<_>>() {
                    if self.has_names(&id) {
                        self.log.names(&id, |names| names.labeled(at, now))?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Takes in what Rex has said about labels, then asks what there is to ask. Each
    /// label is written down before Rex gets it.
    fn keep_names(&mut self) -> io::Result<()> {
        let Some(era) = self.era() else {
            return Ok(());
        };
        while let Some((id, said)) = self.link.as_mut().and_then(Link::said) {
            // Its session may be gone altogether.
            if self.known(&id) {
                self.take_label(&id, said, &era)?;
            }
        }
        for id in self.tabs.values().cloned().collect::<Vec<_>>() {
            let now = self.clock.awake_ms();
            let waits = self.label_at.get(&id).is_some_and(|at| now < *at);
            let asked = self.link.as_ref().is_none_or(|link| link.asks(&id));
            if asked || waits {
                continue;
            }
            let names = self.log.session(&id)?.names();
            let seen = self.seen.get(&id);
            let ask = if names.is_some_and(Names::wants_read) || seen.is_some_and(Seen::wants_read)
            {
                self.tab(&id)?.map(Ask::Read)
            } else if names.is_some_and(Names::wants_write) {
                let write = self.log.names(&id, |names| names.write(&era))?;
                self.note_bad(&id, false)?;
                write.map(Ask::Write)
            } else {
                None
            };
            if let (Some(ask), Some(link)) = (ask, &mut self.link) {
                link.ask(&id, ask);
            }
        }
        Ok(())
    }

    fn take_label(&mut self, id: &str, said: Said, era: &Era) -> io::Result<()> {
        let awake_ms = self.clock.awake_ms();
        let now = names::Now { awake_ms, era };
        match said {
            Said::Read(Ok(at)) if self.seen.contains_key(id) => {
                if let Some(seen) = self.seen.get_mut(id) {
                    seen.found(at);
                }
            }
            Said::Read(Ok(at)) => {
                let window = at.as_ref().map(|at| at.window.clone());
                let there = window.as_deref().map(|window| self.last_in_window(window));
                let mut taken = false;
                let mut away = Vec::new();
                for other in there.unwrap_or_default() {
                    let names = self.log.session(&other)?.names();
                    let owner = names.filter(|names| other != id && !names.is_guest());
                    match owner.map(Names::is_here) {
                        Some(true) => taken = true,
                        Some(false) => away.push(other),
                        None => {}
                    }
                }
                // On file, since after a restart onod does not know who is away.
                for other in away.iter().filter(|_| !taken) {
                    self.log.names(other, Names::lose_window)?;
                }
                let names = self.log.session(id)?.names();
                let left = names.and_then(Names::window).map(str::to_owned);
                self.log.names(id, |names| names.found(at, taken, now))?;
                if let Some(left) = left.filter(|left| window.as_deref() != Some(left.as_str())) {
                    self.vacate(&left)?;
                }
            }
            // It was closing or moving just then, or Rex does not answer.
            Said::Read(Err(_)) => {
                self.label_at.insert(id.to_owned(), awake_ms + RETRY_MS);
            }
            Said::Written(answer) => {
                if let Err(ono_rex::LabelError::Refused(error)) = &answer {
                    self.note(&format!("Rex did not rename the tab of {id}: {error}"));
                }
                let was_bad = self.is_bad(id)?;
                self.log.names(id, |names| names.answered(answer, now))?;
                self.note_bad(id, was_bad)?;
            }
        }
        Ok(())
    }

    fn is_bad(&self, id: &str) -> io::Result<bool> {
        let names = self.log.session(id)?.names();
        Ok(names.is_some_and(Names::is_bad))
    }

    fn note_bad(&mut self, id: &str, was_bad: bool) -> io::Result<()> {
        if !was_bad && self.is_bad(id)? {
            self.note(&format!("Rex takes no such label as the name of {id}"));
        }
        Ok(())
    }

    /// What the worker calls an agent, and how many renames of its tab it has taken.
    pub(crate) fn name(&mut self, id: &str, label: Label, taken: u32) -> io::Result<()> {
        if self.is_managed(id) {
            self.log.names(id, |names| names.told(label, taken))?;
        } else {
            // Its tab opens later, or its adoption follows.
            self.early_names.insert(id.to_owned(), (label, taken));
        }
        Ok(())
    }

    /// Every rename that the worker has not taken yet.
    pub(crate) fn renames(&self) -> Vec<HostReport> {
        self.log.sessions().filter_map(Session::renamed).collect()
    }

    /// Handles every event that has arrived.
    fn pump(&mut self) -> io::Result<()> {
        let opening = self.running.values().any(|r| r.opens);
        let watched = self.opens.watched();
        while let Some(link) = &mut self.link {
            // An unknown tab may turn out to be the one that is being opened.
            let (tabs, reading) = (&self.tabs, &self.reading);
            let next = link.next(|block| {
                let wanted =
                    opening || reading.contains(block) || watched.iter().any(|w| w == block);
                wanted && !tabs.contains_key(block)
            });
            let Some((block, change, held)) = next else {
                if let Some(error) = link.broken() {
                    self.disconnect(&error)?;
                }
                break;
            };
            let Some(id) = self.tabs.get(&block).cloned() else {
                if matches!(change, Change::Reported { .. }) && self.strangers.insert(block) {
                    self.look_wait = RETRY_MS;
                }
                continue;
            };
            // Closed or not, it can be in another window by now, or in none.
            if matches!(change, Change::Hidden | Change::Returned) {
                self.tab_moved(&id)?;
            }
            if held {
                self.log.held_change(&id, change, &self.clock)?;
            } else {
                self.log.change(&id, change, &self.clock)?;
            }
            self.retire(&id)?;
        }
        while let Some(change) = self.link.as_mut().and_then(Link::next_window) {
            self.window_changed(&change)?;
        }
        self.let_go()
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
            only_to: self.log.session(id)?.by_hand(),
            clock: &self.clock,
        };
        let result = f(&mut self.log, &mut view, &self.clock);
        self.write_notes();
        let result = result?;
        self.retire(id)?;
        Ok(result)
    }

    /// Stops following the tab of a session that has ended.
    fn retire(&mut self, id: &str) -> io::Result<()> {
        if self.log.session(id)?.ended() {
            let count = self.tabs.len();
            self.tabs.retain(|_, session| session != id);
            let names = self.log.session(id)?.names();
            let window = names.and_then(Names::window).map(str::to_owned);
            if let Some(window) = window.filter(|_| self.tabs.len() < count) {
                self.vacate(&window)?;
            }
            self.label_at.remove(id);
            self.seen.remove(id);
            self.roots.remove(id);
            self.ties.retain(|_, session| session != id);
            self.gone.remove(id);
            self.left.remove(id);
            self.retry_at.remove(id);
        }
        Ok(())
    }

    // ─── The worker ──────────────────────────────────────────────────────────

    fn known(&self, id: &str) -> bool {
        self.log.session(id).is_ok()
    }

    pub fn assign(&mut self, id: &str, assignment: Assignment) -> io::Result<()> {
        if self.is_managed(id) {
            return self.log.assign(id, assignment);
        }
        self.early.insert(id.to_owned(), assignment);
        Ok(())
    }

    /// Starts a connection to the worker: every hold, then the known links. The
    /// assignments that were kept for later come again too, but a tab that is just
    /// opening may be there before them. Another link's are none of its business.
    pub(crate) fn replay(&mut self, link: &WorkerLink) -> Vec<HostReport> {
        let from = Approval::from(link);
        if self.early_from.as_ref() == Some(&from) {
            let opens = &self.opens;
            let is_opening = |id: &String| opens.opening().any(|(_, session)| session == id);
            self.early.retain(|id, _| is_opening(id));
            self.early_names.retain(|id, _| is_opening(id));
        } else {
            self.early.clear();
            self.early_names.clear();
            self.early_from = Some(from);
        }
        self.worker_begins();
        self.log.replay(link.host.to_string())
    }

    /// The worker hears how a command went. If its session has no tab after that, it
    /// needs no assignment. Until then a repeated open could still use it.
    pub(crate) fn answered_command(&mut self, session: &str) {
        if !self.is_managed(session) {
            self.early.remove(session);
            self.early_names.remove(session);
        }
    }

    /// What has changed about holds and links since the last time.
    pub(crate) fn drain_reports(&mut self) -> Vec<HostReport> {
        self.log.drain_reports()
    }

    pub(crate) fn set_worker(&mut self, status: WorkerStatus) {
        if self.worker == status {
            return;
        }
        match &status {
            WorkerStatus::NotLinked => self.note("linked to no worker"),
            WorkerStatus::Unusable { reason } => self.note(reason),
            WorkerStatus::Offline { worker, reason } => {
                self.note(&format!("no connection to {worker}: {reason}"));
            }
            WorkerStatus::Connected { worker, host } => {
                self.note(&format!("connected to {worker} as {host}"));
            }
        }
        self.worker = status;
    }

    pub fn deliver(&mut self, delivery: &Delivery) -> io::Result<DeliveryResult> {
        if !self.known(&delivery.session) {
            return Ok(DeliveryResult::SessionEnded);
        }
        let deliver = |engine: &mut Self| {
            engine.with_tab(&delivery.session, Purpose::Type, |log, tab, clock| {
                log.deliver(delivery, tab, clock)
            })
        };
        // The close can reach Rex between the look at the tab and the paste. The text would
        // be lost, and count as typed.
        let why = if self.is_being_closed(&delivery.session) {
            "its tab is being closed"
        } else if !self.catch_up(&delivery.session, CATCH_UP_MS)? {
            "the events did not catch up with Rex"
        } else {
            return deliver(self);
        };
        self.note(&format!(
            "session {}: typing nothing: {why}",
            delivery.session
        ));
        // Answers a retry from its receipt.
        self.without_rex(deliver)
    }

    /// Whether Rex has been asked to close its tab, or is about to be.
    fn is_being_closed(&self, id: &str) -> bool {
        self.running.values().any(|r| !r.opens && r.session == id)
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

    /// None if the answer has to wait. It comes with `drain_reports` then.
    pub fn settle(&mut self, settle: Settle) -> io::Result<Option<HostReport>> {
        let session = settle.session.clone();
        if !self.known(&session) {
            // That settles the message just as well.
            let key = Unresolved {
                message: settle.message,
                session,
                attempt: settle.attempt,
            };
            let gate_open = false;
            return Ok(Some(HostReport::Settled { key, gate_open }));
        }
        if !self.catch_up(&session, CATCH_UP_MS)? {
            return self.without_rex(|engine| engine.settle(settle));
        }
        self.with_tab(&session, Purpose::Type, |log, tab, clock| {
            log.settle(settle, tab, clock)
        })
    }

    /// None if the answer has to wait. It comes with `drain_reports` then.
    pub fn clear(&mut self, clear: Clear) -> io::Result<Option<HostReport>> {
        if !self.known(clear.session()) {
            let (key, gate_open) = (clear, false);
            return Ok(Some(HostReport::Cleared { key, gate_open }));
        }
        self.log.clear(clear)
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

    pub fn acknowledge_unresolved(&mut self, key: &Unresolved) -> io::Result<bool> {
        Ok(self.known(&key.session) && self.log.acknowledge_unresolved(key)?)
    }

    /// Carries out a command once. A repeated request gets the stored answer.
    /// A failure is stored only if repeating the command could do harm or no good.
    pub fn begin(&mut self, command: &HostCommand) -> io::Result<Next> {
        // Whether Rex is there has to be known before anything is written down.
        self.pump()?;
        self.begin_heard(command)
    }

    /// As `begin`, after what Rex has said has been taken in.
    pub(crate) fn begin_heard(&mut self, command: &HostCommand) -> io::Result<Next> {
        let HostCommand {
            request, session, ..
        } = command;
        if let Some((session, result)) = self.opens.outcome(request) {
            return Ok(done(request, &session, result));
        }
        let busy = |(id, r): (&String, &Running)| id == request || r.session == *session;
        if self.running.iter().any(busy) {
            return Ok(Next::Wait);
        }
        let unknown = |(r, s): (&str, &str)| r == request || s == session;
        if self.opens.opening().any(unknown) {
            return Ok(Next::Unknown);
        }
        let failed = |reason: String| done(request, session, HostResult::Failed { reason });
        let (call, opens) = match &command.action {
            Action::Refuse { reason } => return Ok(failed(reason.clone())),
            Action::Open(open) => {
                let Some(link) = &self.link else {
                    return Ok(failed(NOT_CONNECTED.into()));
                };
                let instance = link.instance().to_owned();
                match self.opening(session, open)? {
                    Ok((target, launch)) => {
                        let plan = Plan {
                            key: launch.key.clone(),
                            sent_ms: self.clock.since_boot_ms(),
                            instance,
                            opened_as: match target {
                                Target::Group { .. } => OpenedAs::Tab,
                                Target::Beside(_) => OpenedAs::Split,
                            },
                            harness: open.harness,
                            cwd: open.cwd.clone(),
                            config_dir: open.config_dir.clone(),
                            resumed_from: open.resumed_from.clone(),
                            label: open.label.clone(),
                            effort_only: open.effort.is_some() && open.model.is_none(),
                        };
                        self.opens.start(request, session, plan)?;
                        self.answer_trust(open);
                        (Call::Open { target, launch }, true)
                    }
                    Err(reason) => {
                        let result = HostResult::Failed { reason };
                        self.opens.finish(request, session, &result)?;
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
            Action::Adopt { label } => {
                return Ok(match self.adopt(session, label)? {
                    Some(result) => done(request, session, result),
                    None => Next::Unknown,
                });
            }
        };
        let Some(link) = &self.link else {
            return Ok(failed(NOT_CONNECTED.into()));
        };
        let driver = match call {
            Call::Open { .. } => link.driver(),
            Call::Close { .. } => link.closer(),
        };
        let work = Work {
            request: request.clone(),
            session: session.clone(),
            driver: Arc::clone(driver),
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
    /// it is not known yet whether there is a tab, as with `Next::Unknown`. After a
    /// delete it can stay so until the session has ended.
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
            Answer::Open(Err(error)) => {
                if let OpenError::Unanswered(error) = &error {
                    self.note(&format!("it is not known if {session} has a tab: {error}"));
                    self.look_wait = RETRY_MS;
                }
                let result = self.opens.failed(&request, &session, error)?;
                return Ok(result.map(|result| report(&request, &session, result)));
            }
            Answer::Close { erase, closed } => {
                // Up to Rex's answer.
                self.pump()?;
                let ended = !self.known(&session) || self.log.session(&session)?.ended();
                match closed {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        // It may be moving, or hidden until somebody brings it back.
                        // Asked again, onod closes it wherever it is by then.
                        if !ended {
                            return Ok(None);
                        }
                    }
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
        self.opens.finish(&request, &session, &result)?;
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
        let plan = self.opens.plan(request).ok_or(io::ErrorKind::NotFound)?;
        let Plan {
            harness,
            cwd,
            config_dir,
            resumed_from,
            label,
            opened_as,
            effort_only,
            ..
        } = plan.clone();
        let place = Place {
            tab: opened.tab.0.clone(),
            cwd,
            config_dir: Some(config_dir),
            resumed_from,
            by_hand: None,
            effort_only,
        };
        let names = Names::opened(label, opened_as == OpenedAs::Split);
        self.log.place(session, harness, &self.boot, place, names)?;
        self.note_bad(session, false)?;
        if let Some((label, taken)) = self.early_names.remove(session) {
            self.name(session, label, taken)?;
        }
        if let Some(assignment) = self.early.remove(session) {
            self.log.assign(session, assignment)?;
        }
        self.tabs
            .insert(opened.tab.block().into(), session.to_owned());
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
        self.opens.finish(request, session, &HostResult::Ok)
    }

    /// What to ask of Rex, or why nothing can be.
    fn opening(&self, id: &str, open: &OpenTab) -> io::Result<Result<(Target, Launch), String>> {
        let failed = |reason: String| Ok(Err(reason));
        if self.known(id) {
            return failed(format!("session {id} exists already"));
        }
        // An open whose failure was not stored can come again after its delete, which
        // would then find its own answer and leave the new tab open.
        if self.opens.has_been(id) {
            return failed(format!("session {id} was deleted"));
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
            effort: open.effort,
            conversation_id: chosen.as_deref(),
            config_dir: &open.config_dir,
        };
        let adapter = self.adapters.get(open.harness);
        let mut launch = match adapter.start(request, resumed.as_ref()) {
            Ok(launch) => launch,
            Err(error) => return failed(error.to_string()),
        };
        launch.key = new_id()?;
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
            Placement::Group(group) => Target::Group {
                group: group.clone(),
                label: names::for_rex(&open.label).map(str::to_owned),
            },
            Placement::SplitWith(other) => match self.log.session(other).map(Session::place) {
                Ok(Some(place)) if self.tabs.values().any(|id| id == other) => {
                    Target::Beside(TabId(place.tab.clone()))
                }
                _ => return failed(format!("there is no open session {other}")),
            },
        };
        Ok(Ok((target, launch)))
    }

    /// Spares the person the harness's question about the folder, if they trust it. If
    /// this fails, the harness asks in its tab.
    fn answer_trust(&mut self, open: &OpenTab) {
        let cwd = open.cwd.display();
        match self.trust(open) {
            Ok(Some(file)) => {
                self.note(&format!("marked {cwd} as trusted in {}", file.display()));
            }
            Ok(None) => {}
            Err(error) => self.note(&format!("cannot mark {cwd} as trusted: {error}")),
        }
    }

    /// The file that this changed, if any.
    fn trust(&self, open: &OpenTab) -> Result<Option<PathBuf>, String> {
        let roots = Config::load(&self.settings.state)?.trusted_roots;
        let workspace = TrustedWorkspace::find(&roots, &open.cwd).map_err(|e| e.to_string())?;
        let Some(workspace) = workspace else {
            return Ok(None);
        };
        let home = std::env::home_dir().ok_or("there is no home directory")?;
        workspace
            .accept(open.harness, &open.config_dir, &home)
            .map_err(|e| e.to_string())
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
        // A tab that only showed a session that still ran never said which one.
        let mut said = session;
        let mut passed = BTreeSet::new();
        while said.conversation().is_none() && passed.insert(said.id()) {
            let before = said.place().and_then(|p| p.resumed_from.as_deref());
            let Some(before) = before.and_then(|id| self.log.session(id).ok()) else {
                break;
            };
            said = before;
        }
        let conversation = background::latest(said)
            .ok_or_else(|| format!("session {old} never had a conversation"))?;
        Ok(Some(conversation))
    }

    // ─── ono ─────────────────────────────────────────────────────────────────

    /// Whether this caller may be in a tab that onod is still getting to know. Its
    /// hook is worth a short wait, or a new agent could miss its assignment.
    pub fn may_know_soon(&self, caller: Option<ProcessIdentity>) -> bool {
        // Without Rex every session is closing, and after a restart its tab is not listed yet.
        let unlisted = self.link.is_none() && self.has_unlisted();
        let expected = self.running.values().any(|r| r.opens) || self.lacks_root() || unlisted;
        let refusal = caller::session_of(caller, &self.roots).err();
        expected && matches!(refusal, Some(Refusal::NoTab | Refusal::OtherCodex))
    }

    fn has_unlisted(&self) -> bool {
        self.tabs.values().any(|id| !self.roots.contains_key(id))
    }

    /// Whether a refused caller may still turn out to be in one of the tabs, however long
    /// that takes.
    fn is_early(&self, refusal: Refusal) -> bool {
        match refusal {
            Refusal::Unidentified => true,
            Refusal::NoTab | Refusal::OtherCodex => {
                self.has_unlisted() || self.opens.opening().next().is_some()
            }
            Refusal::Nested => false,
        }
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
        let mut sender = Sender::Tab;
        let (id, shared) = match caller::session_of(caller, &self.roots) {
            Ok(id) => (id.to_owned(), false),
            Err(Refusal::OtherCodex) if harness == Harness::Codex => {
                match self.tied_to(event, payload)? {
                    Some(id) => (id, true),
                    None => {
                        self.refuse(harness, event, "no tab is tied to its conversation");
                        return nothing;
                    }
                }
            }
            Err(refusal) => {
                let found = match harness {
                    Harness::Claude => self.in_background(caller, event, payload)?,
                    _ => None,
                };
                let Some((id, found)) = found else {
                    let reason = match refusal {
                        Refusal::Unidentified => "its process is unknown",
                        Refusal::NoTab => "it runs in no tab of a session",
                        Refusal::OtherCodex => "a Codex that is no tab's own sent it",
                        Refusal::Nested => "another agent in the tab sent it",
                    };
                    let pid = caller.map_or(0, |c| c.pid);
                    self.refuse(harness, event, &format!("{reason} (pid {pid})"));
                    return Ok(HookAnswer {
                        is_early: self.is_early(refusal),
                        ..HookAnswer::default()
                    });
                };
                sender = found;
                (id, false)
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
        // A subagent's hook has the conversation's ID, but nothing else of it for sure.
        let is_own = !matches!(
            parsed.moment,
            Moment::SubagentStarted { .. } | Moment::SubagentStopped { .. }
        );
        // Before anything else, since the harness goes on writing once it has an answer.
        let sighting = is_own
            .then(|| {
                let native = parsed.hook.native();
                Sighting::new(harness, &parsed.conversation, &parsed.moment, native)
            })
            .flatten();
        // The prompt first: it may confirm a delivery that is about to run out.
        let mut typed = false;
        let is_caught_up = self.catch_up(&id, CATCH_UP_MS)?;
        if let Some(reason) = sender.refusal(self.log.session(&id)?, &parsed.moment) {
            self.refuse(harness, event, reason);
            return nothing;
        }
        if parsed.asks_approval {
            // Without the worker nobody else may answer, so the agent asks in its tab.
            self.note(&format!("session {id} asks for an approval in its tab"));
        }
        if is_caught_up {
            typed = self.pass_on(&id, &parsed, sighting.as_ref())?;
        } else {
            self.without_rex(|engine| {
                typed = engine.pass_on(&id, &parsed, sighting.as_ref())?;
                Ok(())
            })?;
        }
        if self.log.session(&id)?.ended() {
            return nothing;
        }
        if shared && typed {
            self.tie(&parsed.conversation.id, &id)?;
        }
        if let Some(agent) = sender.settle(&mut self.log, &id, &parsed.moment, typed)? {
            let pid = agent.pid;
            self.note(&format!(
                "session {id} goes on in the background (pid {pid})"
            ));
        }
        if is_own {
            self.log
                .converse(&id, parsed.conversation, &parsed.moment, typed)?;
        }
        let session = self.log.session(&id)?;
        let Some(assignment) = session.context(&parsed.moment, typed) else {
            return nothing;
        };
        let added = self
            .adapters
            .get(harness)
            .context(&parsed.hook, assignment)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let injection = session.injection(assignment);
        match added {
            Ok(output) => Ok(HookAnswer {
                output: Some(output),
                injected: Some(injection),
                ..HookAnswer::default()
            }),
            Err(error) => {
                self.note(&format!("no assignment for session {id}: {error}"));
                nothing
            }
        }
    }

    /// The session of a hook that no tab's own Claude Code sent, if there is one.
    fn in_background(
        &mut self,
        caller: Option<ProcessIdentity>,
        event: &str,
        payload: &[u8],
    ) -> io::Result<Option<(String, Sender)>> {
        let Ok(parsed) = self.adapters.claude.parse(event, payload) else {
            return Ok(None);
        };
        let heard = Heard {
            caller,
            origin: parsed.hook.origin(),
            conversation: &parsed.conversation.id,
            prompt: parsed.prompt.as_deref(),
            at: self.clock.awake_ms(),
        };
        let found = self.background.find(&mut self.log, &heard)?;
        if let Some(id) = found.moved {
            self.note(&format!("session {id} was moved to the background"));
        }
        Ok(found.sender)
    }

    /// The session that a hook of Codex's shared daemon is about. Only a marker says
    /// so, or an earlier one in the same conversation. Neither the words of a prompt
    /// nor the folder do, since two tabs can share both.
    fn tied_to(&mut self, event: &str, payload: &[u8]) -> io::Result<Option<String>> {
        let Ok(parsed) = self.adapters.codex.parse(event, payload) else {
            return Ok(None);
        };
        let conversation = &parsed.conversation.id;
        if parsed.hook.resumed() {
            // Perhaps in another tab. It belongs to none until a marker decides.
            if let Some(id) = self.ties.remove(conversation) {
                self.log.untie(&id)?;
            }
        }
        let prompt = parsed.prompt.as_deref();
        let sent = prompt.map(|p| self.log.sent_by_hand_to(Harness::Codex, p));
        let id = match sent.unwrap_or_default()[..] {
            [] => self.ties.get(conversation).map(String::as_str),
            [id] => Some(id),
            // Any of them could have it, whatever this conversation was tied to.
            _ => None,
        };
        Ok(id.map(str::to_owned))
    }

    /// A conversation has one tab, and a tab one conversation.
    fn tie(&mut self, conversation: &str, id: &str) -> io::Result<()> {
        self.ties.retain(|_, session| session != id);
        match self.ties.insert(conversation.into(), id.into()) {
            Some(other) => self.log.untie(&other),
            None => Ok(()),
        }
    }

    fn pass_on(
        &mut self,
        id: &str,
        parsed: &Parsed,
        sighting: Option<&Sighting>,
    ) -> io::Result<bool> {
        let (moment, prompt) = (parsed.moment.clone(), parsed.prompt.as_deref());
        self.log.see(id, sighting)?;
        match (&moment, parsed.hook.native()) {
            (Moment::Prompt | Moment::Start, Some(native)) => self.log.prompted(id, native)?,
            (Moment::Prompt, None) => self.log.unprompted(id, None)?,
            (Moment::AgentPrompt, native) => self.log.unprompted(id, native)?,
            _ => {}
        }
        let begins = matches!(moment, Moment::Prompt | Moment::Start | Moment::AgentPrompt);
        if begins {
            self.log.begins(id)?;
        }
        let failure = parsed.hook.failure(self.clock.unix_ms() / 1000);
        if failure.is_some() || matches!(moment, Moment::Stopped { .. }) {
            self.log.stopped(id, failure)?;
        }
        self.with_tab(id, Purpose::Look, |log, tab, clock| {
            log.hook(id, moment, prompt, tab, clock)
        })
    }

    fn refuse(&mut self, harness: Harness, event: &str, reason: &str) {
        self.note(&format!("refused a {event} hook of {harness:?}: {reason}"));
    }

    /// The harness has its answer, so the conversation holds what it added.
    pub fn answered(&mut self, answer: &HookAnswer) -> io::Result<()> {
        match &answer.injected {
            Some(added) if self.known(added.session()) => self.log.injected(added),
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
        let opens = self.opens.opening();
        // One that still runs is about to be answered.
        let unanswered = opens.filter(|(request, _)| !self.running.contains_key(*request));
        let unanswered = unanswered.filter_map(|(request, session)| {
            let plan = self.opens.plan(request)?;
            Some(SessionView {
                id: session.into(),
                harness: plan.harness,
                tab: None,
                cwd: Some(plan.cwd.clone()),
                conversation: None,
                resumed_from: plan.resumed_from.clone(),
                turn: None,
                hold: None,
                waiting_for: Some(BusyState::Starting),
                ended: false,
                unanswered: true,
                by_hand: false,
                adopted: false,
            })
        });
        self.log.sessions().map(view).chain(unanswered).collect()
    }

    /// The request of an open that only a person can settle, and Rex to look for
    /// its tab.
    fn left_to_a_person(&self, id: &str) -> Result<(String, &Link), String> {
        let mut opening = self.opens.opening();
        let found = opening.find(|(_, session)| *session == id);
        let (request, _) =
            found.ok_or_else(|| format!("no open for a session {id} is unanswered"))?;
        let link = self.link.as_ref().ok_or(NOT_CONNECTED)?;
        let now = self.clock.since_boot_ms();
        match self.opens.refuses_a_person(request, now, link.instance()) {
            Some(reason) => Err(reason.into()),
            None => Ok((request.to_owned(), link)),
        }
    }

    /// What `Strays::list` needs, to be called without the engine's lock.
    pub fn strays(&self, id: &str) -> Result<Strays, String> {
        let (_, link) = self.left_to_a_person(id)?;
        Ok(Strays {
            driver: Arc::clone(link.driver()),
            tabs: self.tabs.keys().cloned().collect(),
        })
    }

    /// A person says that this session has no tab. onod cannot check that.
    pub fn settle_without_tab(&mut self, id: &str) -> io::Result<Result<(), String>> {
        let request = match self.left_to_a_person(id) {
            Ok((request, _)) => request,
            Err(reason) => return Ok(Err(reason)),
        };
        self.note(&format!("a person says that session {id} has no tab"));
        let result = HostResult::Failed {
            reason: "Rex did not answer, and a person found no tab".into(),
        };
        self.opens.finish(&request, id, &result)?;
        Ok(Ok(()))
    }

    pub fn status(&self) -> DaemonStatus {
        DaemonStatus {
            version: env!("CARGO_PKG_VERSION").into(),
            pid: std::process::id(),
            rex: self.settings.rex.clone(),
            rex_error: self.rex_error.clone(),
            sessions: self.tabs.len(),
            worker: self.worker.clone(),
        }
    }
}

/// Tabs that belong to no session.
pub struct Strays {
    driver: Arc<RexDriver>,
    /// The blocks of those that do.
    tabs: BTreeSet<String>,
}
impl Strays {
    pub fn list(&self) -> io::Result<Vec<StrayTab>> {
        // Any tab that opens meanwhile interrupts it.
        let mut listed = self.driver.tabs();
        for _ in 0..5 {
            match &listed {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => listed = self.driver.tabs(),
                _ => break,
            }
        }
        let tabs = listed?.labels.into_iter();
        tabs.filter(|(tab, _)| !self.tabs.contains(tab.block()))
            .map(|(tab, label)| {
                let (program, cwd) = match self.driver.program(&tab) {
                    Ok(Some(Program { name, cwd })) => (Some(name), cwd),
                    Ok(None) => (None, None),
                    // It closed just now, perhaps only for a while.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (None, None),
                    Err(e) => return Err(e),
                };
                Ok(StrayTab {
                    tab: tab.0,
                    label,
                    program,
                    cwd,
                })
            })
            .collect()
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
        unanswered: false,
        by_hand: session.by_hand().is_some(),
        adopted: session.adoption() == Some(Adoption::Adopted),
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
mod adopting;
#[cfg(test)]
mod backgrounding;
#[cfg(test)]
mod labels;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::support::Server;
    use ono_rex::{Change, Exit, RecordId, Report, Status, TabRead};
    use std::time::Instant;

    pub(super) fn until(engine: &mut Engine, what: &str, done: impl Fn(&Engine) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(engine) {
            assert!(Instant::now() < deadline, "waited too long for {what}");
            engine.step().unwrap();
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub(super) fn command(session: &str, request: &str, action: Action) -> HostCommand {
        HostCommand {
            request: request.into(),
            session: session.into(),
            action,
        }
    }

    pub(super) fn sleeper(state: &std::path::Path) -> Action {
        Action::Open(Box::new(OpenTab {
            harness: Harness::Claude,
            cwd: state.to_owned(),
            config_dir: state.to_owned(),
            placement: Placement::Group("tests".into()),
            prompt: None,
            model: None,
            effort: None,
            resumed_from: None,
            label: None,
            // It takes any arguments, and stays.
            program: Some(state.join("agent")),
            env: BTreeMap::new(),
        }))
    }

    pub(super) fn settings(state: &Path, rex: &Path) -> Settings {
        let test = std::env::current_exe().unwrap();
        let args = ["--exact", "placeholder::tests::as_a_placeholder"];
        let args = args.map(OsString::from);
        Settings {
            state: state.to_owned(),
            rex: rex.to_owned(),
            placeholder: std::iter::once(test.into()).chain(args).collect(),
            approvals: Approvals::at(state.join("approval.json"), u32::MAX),
            decisions: Decisions::at(state.join("settle.json"), u32::MAX),
            restarts: Restarts::at(state.join("restart.json"), u32::MAX),
        }
    }

    /// An engine on a Rex server of its own.
    pub(super) fn connected() -> (Engine, Server, PathBuf) {
        connected_to(Server::start())
    }

    pub(super) fn connected_to(server: Server) -> (Engine, Server, PathBuf) {
        let state = server.socket.with_file_name("onod");
        std::fs::create_dir(&state).unwrap();
        let agent = state.join("agent");
        std::fs::write(&agent, "#!/bin/sh\nwhile :; do sleep 1; done\n").unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&agent, mode).unwrap();
        let mut engine = Engine::open(settings(&state, &server.socket)).unwrap();
        until(&mut engine, "Rex", |e| e.link.is_some());
        (engine, server, state)
    }

    pub(super) fn work(engine: &mut Engine, command: &HostCommand) -> Work {
        match engine.begin(command).unwrap() {
            Next::Rex(work) => *work,
            Next::Done(report) => panic!("{report:?}"),
            Next::Wait => panic!("another command runs"),
            Next::Unknown => panic!("Rex did not answer an earlier one"),
        }
    }

    pub(super) fn linked_as(host: &str) -> WorkerLink {
        let text = |text: &str| text.to_owned();
        WorkerLink {
            worker: text("https://ono.test").try_into().unwrap(),
            host: text(host).try_into().unwrap(),
            token: text("token-of-the-first-link-0123456789")
                .try_into()
                .unwrap(),
        }
    }

    /// The worker sends it again, but the agent can start before that arrives.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_tab_that_opens_during_a_reconnect_still_gets_its_assignment() {
        let assignment = Assignment {
            role: Role::Worker,
            project_id: None,
            project_name: None,
            instructions: "Keep builds green.".into(),
            revision: 1,
        };
        for (host, expected) in [("mac", Some(&assignment)), ("another", None)] {
            let (mut engine, _server, state) = connected();
            engine.replay(&linked_as("mac"));
            for session in ["s", "not opening"] {
                engine.assign(session, assignment.clone()).unwrap();
            }
            let open = work(&mut engine, &command("s", "r", sleeper(&state)));
            engine.replay(&linked_as(host));
            assert!(!engine.early.contains_key("not opening"));
            engine.complete(open.run()).unwrap();
            let session = engine.log.session("s").unwrap();
            assert_eq!(session.context(&Moment::Start, false), expected);
            assert!(engine.early.is_empty());
        }

        let (mut engine, _server, _state) = connected();
        engine.replay(&linked_as("mac"));
        engine.assign("failed", assignment).unwrap();
        engine.answered_command("failed");
        assert!(engine.early.is_empty());
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn only_a_launch_in_a_trusted_folder_is_marked_and_a_failure_stops_none() {
        let (mut engine, _server, state) = connected();
        let state = state.canonicalize().unwrap();
        let [trusted, other] = ["trusted", "other"].map(|name| state.join(name));
        let settings = state.join(".claude.json");
        for folder in [&trusted, &other] {
            std::fs::create_dir(folder).unwrap();
        }
        let config = Config {
            trusted_roots: vec![trusted.clone()],
            ..Config::default()
        };
        // onod reads it anew for each launch.
        config.save(&state).unwrap();
        let mut open = |session: &str, folder: &Path| {
            let Action::Open(mut open) = sleeper(&state) else {
                unreachable!();
            };
            open.cwd = folder.to_owned();
            let command = command(session, session, Action::Open(open));
            let finished = work(&mut engine, &command).run();
            let report = engine.complete(finished).unwrap();
            assert!(matches!(
                report,
                Some(HostReport::HostResult {
                    result: HostResult::Ok,
                    ..
                })
            ));
            std::fs::read_to_string(state.join("onod.log")).unwrap()
        };
        let log = open("other", &other);
        assert!(!settings.exists() && !log.contains("trusted"), "{log}");

        let log = open("trusted", &trusted);
        assert!(log.contains("trusted as trusted in "), "{log}");
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
        let folder = trusted.to_str().unwrap();
        assert_eq!(
            written,
            serde_json::json!({"projects": {folder: {"hasTrustDialogAccepted": true}}})
        );

        std::fs::write(&settings, "{ not json").unwrap();
        let log = open("broken", &trusted);
        assert!(log.contains("trusted as trusted: "), "{log}");
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{ not json");
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_deleted_session_is_not_opened_by_a_command_that_comes_again() {
        let (mut engine, _server, state) = connected();
        // Rex was away for the open, which nobody has heard of yet.
        let link = engine.link.take();
        let open = command("s", "open", sleeper(&state));
        let Next::Done(HostReport::HostResult { result, .. }) = engine.begin(&open).unwrap() else {
            panic!("it needs Rex");
        };
        assert!(matches!(result, HostResult::Failed { .. }));
        engine.link = link;
        for erase in [false, true] {
            let delete = command("s", &format!("delete {erase}"), Action::Delete { erase });
            assert!(matches!(engine.begin(&delete).unwrap(), Next::Done(_)));
        }
        match engine.begin(&open).unwrap() {
            Next::Done(HostReport::HostResult {
                result: HostResult::Failed { reason },
                ..
            }) => assert!(reason.contains("was deleted"), "{reason}"),
            _ => panic!("it opens a tab"),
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

    /// Its tab is only unknown until Rex has listed it. The revision is on file, so if the
    /// hook were refused meanwhile, nothing would tell that the assignment is gone.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_compaction_right_after_a_restart_waits_for_rex_and_is_heard() {
        let (mut engine, server, state) = connected();
        let mut finished = work(&mut engine, &command("s", "r", sleeper(&state))).run();
        let Answer::Open(Ok((_, root))) = &mut finished.answer else {
            panic!("the tab did not open");
        };
        let agent = *root;
        engine.complete(finished).unwrap();
        until(&mut engine, "the root", |e| e.roots.contains_key("s"));
        let assignment = Assignment {
            role: Role::Worker,
            project_id: None,
            project_name: None,
            instructions: "rules".into(),
            revision: 1,
        };
        engine.assign("s", assignment).unwrap();
        let hook = |engine: &mut Engine, event: &str, detail: (&str, &str)| {
            let payload = serde_json::json!({
                "hook_event_name": event,
                "session_id": "conversation",
                detail.0: detail.1,
            });
            let payload = serde_json::to_vec(&payload).unwrap();
            // As the daemon does it.
            until(engine, "the tab", |e| !e.may_know_soon(agent));
            let answer = engine.hook(agent, Harness::Claude, event, &payload);
            let answer = answer.unwrap();
            engine.answered(&answer).unwrap();
            answer.output.is_some()
        };
        let prompt = ("prompt", "typed by a person");
        assert!(hook(&mut engine, "UserPromptSubmit", prompt));
        assert!(!hook(&mut engine, "UserPromptSubmit", prompt), "it has it");

        engine.close().unwrap();
        let mut engine = Engine::open(settings(&state, &server.socket)).unwrap();
        assert!(hook(&mut engine, "SessionStart", ("source", "compact")));

        // Nobody waits for a tab that is hidden, or for a stranger's.
        let stranger = ProcessIdentity::of(std::process::id());
        assert!(!engine.may_know_soon(stranger));
        engine.roots.clear();
        engine.log.gap("s").unwrap();
        assert!(!engine.may_know_soon(stranger));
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
        let idle = "printf '\\033]7501;state=idle\\007'\nwhile :; do sleep 1; done";
        let script = format!("#!/bin/sh\n{COMPOSER}{idle}\n");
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
            seen: None,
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
        assert!(!prompt("[ono 5db0040dce52]\nfirst\n[/ono 5db0040dce52]"));
        assert!(!prompt("second"));
        assert_eq!(
            engine.deliver(&delivery).unwrap(),
            DeliveryResult::Delivered
        );
    }

    /// A shell has ended just before the Enter. The prompt has the ID of what Claude Code runs.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_prompt_that_claude_code_keeps_is_not_linked_to_the_turn_that_it_waits_for() {
        for (native, links) in [("n1", 0), ("p1", 1)] {
            let (mut engine, _server, state) = connected();
            let script = format!(
                "#!/bin/sh\n{COMPOSER}printf '\\033]7501;state=idle\\007'\n\
                 while [ ! -e {}/work ]; do sleep 0.05; done\n\
                 printf '\\033]7501;state=working\\007'\nwhile :; do sleep 1; done\n",
                state.display()
            );
            std::fs::write(state.join("agent"), script).unwrap();
            let mut finished = work(&mut engine, &command("s", "r", sleeper(&state))).run();
            // The test process stands in for the agent.
            if let Answer::Open(Ok((_, root))) = &mut finished.answer {
                *root = ProcessIdentity::of(std::process::id());
            }
            engine.complete(finished).unwrap();
            until(&mut engine, "idle", |e| {
                e.log.session("s").unwrap().gate_open()
            });
            let delivery = Delivery {
                message: "m".into(),
                session: "s".into(),
                attempt: "a".into(),
                text: "first".into(),
                seen: None,
            };
            let typing = DeliveryResult::Busy {
                state: BusyState::Typing,
            };
            assert_eq!(engine.deliver(&delivery).unwrap(), typing);
            let caller = ProcessIdentity::of(std::process::id());
            let hook = |engine: &mut Engine, prompt: &str, native: &str| {
                let payload = serde_json::json!({
                    "hook_event_name": "UserPromptSubmit", "session_id": "conversation",
                    "prompt": prompt, "prompt_id": native,
                });
                let payload = serde_json::to_vec(&payload).unwrap();
                engine
                    .hook(caller, Harness::Claude, "UserPromptSubmit", &payload)
                    .unwrap();
            };
            let notice = "<task-notification>done</task-notification>";
            hook(&mut engine, notice, "n1");
            std::fs::write(state.join("work"), "").unwrap();
            until(&mut engine, "the turn", |e| {
                e.log.session("s").unwrap().turn().is_some()
            });
            let text = "[ono 5db0040dce52]\nfirst\n[/ono 5db0040dce52]";
            hook(&mut engine, text, native);
            let delivered = engine.deliver(&delivery).unwrap();
            assert_eq!(delivered, DeliveryResult::Delivered);
            assert_eq!(engine.log.session("s").unwrap().links().count(), links);
        }
    }

    /// Claude Code's hook names the turn that its transcript speaks of, and agy's says it.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn hooks_lead_to_the_cause_of_a_failure() {
        let agy = include_str!("../../ono-harnesses/tests/fixtures/failures-agy.jsonl");
        let agy = agy
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
        let agy = agy
            .into_iter()
            .find(|v| v["case"] == "usage limit")
            .unwrap()["payload"]
            .clone();
        // A turn that a background job begins after a prompt that led to none.
        for (harness, by_itself) in [
            (Harness::Claude, false),
            (Harness::Claude, true),
            (Harness::Agy, false),
        ] {
            let (mut engine, _server, state) = connected();
            let report = |status| format!("printf '\\033]7501;state={status}\\007'\n");
            let wait = |file| {
                format!(
                    "while [ ! -e {}/{file} ]; do sleep 0.05; done\n",
                    state.display()
                )
            };
            let script = [
                "#!/bin/sh\n".into(),
                report("idle"),
                wait("work"),
                report("working"),
                wait("fail"),
                report("error"),
                "while :; do sleep 1; done\n".into(),
            ];
            std::fs::write(state.join("agent"), script.concat()).unwrap();
            let Action::Open(mut open) = sleeper(&state) else {
                panic!("no open");
            };
            open.harness = harness;
            let mut finished = work(&mut engine, &command("s", "r", Action::Open(open))).run();
            // The test process stands in for the agent.
            if let Answer::Open(Ok((_, root))) = &mut finished.answer {
                *root = ProcessIdentity::of(std::process::id());
            }
            engine.complete(finished).unwrap();
            until(&mut engine, "idle", |e| {
                e.log.session("s").unwrap().gate_open()
            });
            let caller = ProcessIdentity::of(std::process::id());
            let transcript = state.join("transcript.jsonl");
            let (event, payload) = if harness == Harness::Claude {
                let lines = "{\"type\":\"user\",\"promptId\":\"p1\"}\n\
                    {\"type\":\"assistant\",\"isApiErrorMessage\":true,\"apiError\":\"usage_limit_reached\"}\n";
                std::fs::write(&transcript, lines).unwrap();
                let payload = serde_json::json!({
                    "hook_event_name": "UserPromptSubmit", "session_id": "conversation",
                    "transcript_path": transcript, "prompt": "go", "prompt_id": "p1",
                });
                ("UserPromptSubmit", payload)
            } else {
                ("Stop", agy.clone())
            };
            if by_itself {
                let mut next = payload.clone();
                next["prompt"] = "<task-notification>done</task-notification>".into();
                next["prompt_id"] = "p2".into();
                for payload in [&payload, &next] {
                    let payload = serde_json::to_vec(payload).unwrap();
                    engine.hook(caller, harness, event, &payload).unwrap();
                }
            }
            std::fs::write(state.join("work"), "").unwrap();
            until(&mut engine, "the turn", |e| {
                e.log.session("s").unwrap().turn().is_some()
            });
            if !by_itself {
                let payload = serde_json::to_vec(&payload).unwrap();
                engine.hook(caller, harness, event, &payload).unwrap();
            }
            std::fs::write(state.join("fail"), "").unwrap();
            let cause = |e: &Engine| {
                let session = e.log.session("s").unwrap();
                session.events().iter().find_map(|e| match e.event {
                    Lifecycle::TurnEnded { cause, .. } => Some(cause),
                    _ => None,
                })
            };
            until(&mut engine, "the failure", |e| cause(e).is_some());
            let expected = (!by_itself).then_some(FailureCause::UsageLimit { resets_at: None });
            assert_eq!(cause(&engine), Some(expected), "{harness:?}, {by_itself}");
        }
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_subagent_does_not_replace_the_transcript_of_the_conversation() {
        let (mut engine, _server, state) = connected();
        let Action::Open(mut open) = sleeper(&state) else {
            panic!("no open");
        };
        open.harness = Harness::Codex;
        let mut finished = work(&mut engine, &command("s", "r", Action::Open(open))).run();
        // The test process stands in for the agent.
        if let Answer::Open(Ok((_, root))) = &mut finished.answer {
            *root = ProcessIdentity::of(std::process::id());
        }
        engine.complete(finished).unwrap();
        let caller = ProcessIdentity::of(std::process::id());
        for (event, transcript, agent) in [
            ("SessionStart", "/parent.jsonl", None),
            ("SubagentStart", "/child.jsonl", Some("child")),
            ("SubagentStop", "/parent.jsonl", Some("child")),
        ] {
            let mut payload = serde_json::json!({
                "hook_event_name": event,
                "session_id": "parent",
                "transcript_path": transcript,
                "source": "startup",
            });
            if let Some(agent) = agent {
                payload["agent_id"] = agent.into();
            }
            let payload = serde_json::to_vec(&payload).unwrap();
            engine
                .hook(caller, Harness::Codex, event, &payload)
                .unwrap();
            let session = engine.log.session("s").unwrap();
            let conversation = session.conversation().unwrap();
            assert_eq!(conversation.id, "parent", "{event}");
            let expected = Some(Path::new("/parent.jsonl"));
            assert_eq!(conversation.transcript.as_deref(), expected, "{event}");
        }
    }

    /// Rex carried the open out, but its answer never came.
    pub(super) fn unanswered(engine: &mut Engine, open: &HostCommand) {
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

    pub(super) fn tab_count(engine: &Engine) -> usize {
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
                engine = Engine::open(settings(&state, &server.socket)).unwrap();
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

    /// Rex can list the tab before onod has the answer.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn an_agent_that_onod_is_opening_is_not_taken_for_a_persons() {
        for answered in [true, false] {
            let (mut engine, _server, state) = connected();
            reporting(&state, "idle:app=claude-code", "while :; do sleep 1; done");
            let open = command("s", "r", sleeper(&state));
            let mut finished = work(&mut engine, &open).run();
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(2) {
                engine.step().unwrap();
                thread::sleep(Duration::from_millis(10));
            }
            if !answered {
                let error = OpenError::Unanswered(io::ErrorKind::TimedOut.into());
                finished.answer = Answer::Open(Err(error));
            }
            engine.complete(finished).unwrap();
            until(&mut engine, "the tab", |e| e.log.session("s").is_ok());
            until(&mut engine, "the root", |e| e.roots.contains_key("s"));
            assert_eq!(engine.log.sessions().count(), 1, "answered: {answered}");
            assert_eq!(engine.log.session("s").unwrap().by_hand(), None);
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
            env_remove: Default::default(),
            key: "other".into(),
        };
        let driver = Arc::clone(engine.link.as_ref().unwrap().driver());
        driver.open("tests", None, &other).unwrap();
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
        let mut engine = Engine::open(settings(&state, &server.socket)).unwrap();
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
        assert!(engine.opens.questions().unwrap().is_empty());
        let files = std::fs::read_dir(&engine.settings.state).unwrap();
        let mut names = files.map(|f| f.unwrap().file_name().into_string().unwrap());
        assert!(!names.any(|name| name.ends_with(".placeholders")));
        until(&mut engine, "the placeholder to go", |e| tab_count(e) == 1);
    }

    /// What a person does with a Rex app, on the test's own server.
    pub(super) fn person(
        server: &Server,
        method: &str,
        args: serde_json::Value,
    ) -> serde_json::Value {
        let output = std::process::Command::new("rex")
            .env("HOME", server.socket.parent().unwrap())
            .arg("--autostart=false")
            .arg("-S")
            .arg(format!("unix://{}", server.socket.display()))
            .args(["api", "call", method, &args.to_string()])
            .output()
            .unwrap();
        assert!(output.status.success(), "{method}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap_or_default()
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn an_unanswered_tab_is_found_whatever_a_person_did_to_it() {
        use serde_json::json;
        for (split, change) in [
            (false, "rename"),
            (true, "rename"),
            (false, "move"),
            (true, "move"),
            (false, "detach"),
            (true, "detach"),
        ] {
            let what = format!("{change}, split: {split}");
            let (mut engine, server, state) = connected();
            let first = work(&mut engine, &command("first", "q", sleeper(&state))).run();
            engine.complete(first).unwrap();
            let mut action = sleeper(&state);
            if let (true, Action::Open(open)) = (split, &mut action) {
                open.placement = Placement::SplitWith("first".into());
            }
            let open = command("s", "r", action);
            let mut finished = work(&mut engine, &open).run();
            let Answer::Open(Ok((opened, _))) = finished.answer else {
                panic!("the tab did not open");
            };
            let error = OpenError::Unanswered(io::ErrorKind::TimedOut.into());
            finished.answer = Answer::Open(Err(error));
            let (session, block) = opened.tab.0.split_once('/').unwrap();
            let at = json!({"session_id":session,"block_id":block});
            match change {
                "rename" => {
                    let label = "ono placeholder";
                    let args = json!({"session_id":session,"block_id":block,"label":label});
                    person(&server, "session.set_block_label", args);
                }
                "detach" => drop(person(&server, "session.detach_block", at)),
                _ => drop(move_away(&server, session, block)),
            }
            assert_eq!(engine.complete(finished).unwrap(), None);
            until(&mut engine, &what, |e| e.opens.outcome("r").is_some());
            assert_eq!(answer(&mut engine, &open), HostResult::Ok, "{what}");
            assert_eq!(engine.tabs.get(block).unwrap(), "s", "{what}");
            let tab = engine.tab("s").unwrap().unwrap();
            assert_eq!(tab.block(), block, "{what}");
            assert_eq!(tab == opened.tab, change != "move", "{what}");
            assert!(!engine.log.session("s").unwrap().ended(), "{what}");
        }
    }

    /// An open that was carried out, whose block onod knows but has not found yet.
    fn heard(engine: &mut Engine, state: &Path) -> TabId {
        let mut finished = work(engine, &command("s", "r", sleeper(state))).run();
        let Answer::Open(Ok((opened, _))) = &finished.answer else {
            panic!("the tab did not open");
        };
        let tab = opened.tab.clone();
        let error = OpenError::Unanswered(io::ErrorKind::TimedOut.into());
        finished.answer = Answer::Open(Err(error));
        engine.complete(finished).unwrap();
        until(engine, "the block", |e| e.opens.answer("r").is_some());
        tab
    }

    /// Lets onod ask where the tab is, and holds back the answer. Setting `looking`
    /// to it hands it over.
    fn found_but_not_followed(engine: &mut Engine) -> Look {
        loop {
            engine.looking = None;
            engine.look_at = 0;
            until(engine, "a look", |e| e.looking.is_some());
            let Look { driver, answer } = engine.looking.take().unwrap();
            let found = answer.recv_timeout(Duration::from_secs(10)).unwrap();
            let agent = found
                .as_ref()
                .is_ok_and(|f| f.replies.iter().any(|(_, _, opened)| opened.is_some()));
            // At first the tab runs a copy of Rex.
            if agent {
                // No other look until this one is taken in.
                engine.look_at = u64::MAX;
                let (done, answer) = mpsc::channel();
                assert!(done.send(found).is_ok());
                return Look { driver, answer };
            }
        }
    }

    /// Handles every event that Rex has sent.
    fn catch_up(engine: &mut Engine) {
        let seq = engine.link.as_ref().unwrap().driver().tabs().unwrap().seq;
        until(engine, "the events", |e| {
            e.link.as_ref().is_some_and(|l| l.taken() >= seq)
        });
    }

    /// Nothing that comes later ends the session either.
    fn followed_at(engine: &mut Engine, tab: &TabId, what: &str) {
        until(engine, what, |e| e.opens.outcome("r").is_some());
        let result = engine.opens.outcome("r").unwrap().1;
        assert_eq!(result, HostResult::Ok, "{what}");
        let later = Instant::now() + Duration::from_secs(1);
        while Instant::now() < later {
            engine.step().unwrap();
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(engine.tab("s").unwrap().as_ref(), Some(tab), "{what}");
        let session = engine.log.session("s").unwrap();
        assert!(!session.ended() && !session.closing(), "{what}");
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_tab_that_moves_while_it_is_looked_for_does_not_end() {
        for (found_first, back) in [(false, false), (false, true), (true, false), (true, true)] {
            let what = format!("found first: {found_first}, moved back: {back}");
            let (mut engine, server, state) = connected();
            let tab = heard(&mut engine, &state);
            let held = found_first.then(|| found_but_not_followed(&mut engine));
            // Forget a look that has begun.
            engine.looking = None;
            let (from, block) = tab.0.split_once('/').unwrap();
            // Rex would drop the old session with its last tab.
            let stays = Launch {
                program: state.join("agent").into(),
                args: vec![],
                cwd: state.clone(),
                env: BTreeMap::new(),
                env_remove: Default::default(),
                key: "stays".into(),
            };
            let driver = Arc::clone(engine.link.as_ref().unwrap().driver());
            driver.open(from, None, &stays).unwrap();
            let to = move_away(&server, from, block);
            let mut at = TabId(format!("{to}/{block}"));
            if back {
                move_to(&server, &to, block, from);
                at = tab;
            }
            if held.is_some() {
                catch_up(&mut engine);
                assert!(engine.opens.outcome("r").is_none());
                engine.looking = held;
            }
            followed_at(&mut engine, &at, &what);
        }
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn an_agent_that_ends_right_after_it_was_found_has_ended_with_its_reason() {
        let (mut engine, _server, state) = connected();
        // Rex keeps the tab of a program that fails within a moment of its start.
        let script = format!(
            "#!/bin/sh\nwhile [ ! -e '{}' ]; do sleep 0.05; done\nsleep 1\nexit 7\n",
            state.join("stop").display()
        );
        std::fs::write(state.join("agent"), script).unwrap();
        let tab = heard(&mut engine, &state);
        let held = found_but_not_followed(&mut engine);
        std::fs::write(state.join("stop"), "").unwrap();
        let driver = Arc::clone(engine.link.as_ref().unwrap().driver());
        until(&mut engine, "the tab to close", |_| {
            let read = driver.program_status_records(&tab).unwrap();
            matches!(read, TabRead::NotFound { .. })
        });
        catch_up(&mut engine);
        engine.looking = Some(held);
        until(&mut engine, "the end", |e| {
            e.log.session("s").is_ok_and(Session::ended)
        });
        let events = engine.log.session("s").unwrap().events();
        let mut events = events.iter().map(|e| &e.event);
        assert!(events.any(|e| matches!(
            e,
            Lifecycle::Ended {
                reason: EndReason::Crashed,
                ..
            }
        )));
    }

    /// An empty one, as Claude Code draws it.
    pub(super) const COMPOSER: &str = "\
        rule=────────────────────────────────────────\n\
        printf '\\033[2J\\033[H%s\\n❯\\n%s\\033[2;3H' $rule $rule\n";

    /// An agent that reports whatever is written to `say`, and fails once `stop` is there.
    /// It takes the file away first, or it could remove the next one unread.
    fn talker(engine: &mut Engine, state: &Path) -> TabId {
        let script = format!(
            "#!/bin/sh\ncd '{}'\n{COMPOSER}while [ ! -e stop ]; do\n\
             if [ -e say ]; then mv say said; printf '\\033]7501;state=%s\\007' \"$(cat said)\"; fi\n\
             sleep 0.05\ndone\nexit 7\n",
            state.display()
        );
        std::fs::write(state.join("agent"), script).unwrap();
        let open = work(engine, &command("s", "r", sleeper(state))).run();
        engine.complete(open).unwrap();
        say(engine, state, "idle", |s| s.gate_open());
        engine.tab("s").unwrap().unwrap()
    }

    fn say(engine: &mut Engine, state: &Path, status: &str, heard: fn(&Session) -> bool) {
        // In one step, or the agent could read half of it.
        std::fs::write(state.join("saying"), status).unwrap();
        std::fs::rename(state.join("saying"), state.join("say")).unwrap();
        until(engine, status, |e| heard(e.log.session("s").unwrap()));
    }

    fn end(engine: &Engine) -> Option<(EndReason, bool, Option<ExitEvidence>)> {
        let events = engine.log.session("s").unwrap().events();
        events.iter().find_map(|e| match &e.event {
            Lifecycle::Ended {
                reason,
                stranded,
                evidence,
            } => Some((*reason, *stranded, evidence.clone())),
            _ => None,
        })
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_followed_tab_goes_on_in_the_session_it_was_moved_to() {
        for unseen in [false, true] {
            let (mut engine, server, state) = connected();
            let old = talker(&mut engine, &state);
            say(&mut engine, &state, "working", |s| s.turn().is_some());
            let turn = engine.log.session("s").unwrap().turn().map(str::to_owned);
            let to = if unseen {
                drop(engine);
                let to = move_away(&server, old.session(), old.block());
                engine = Engine::open(settings(&state, &server.socket)).unwrap();
                until(&mut engine, "Rex", |e| e.link.is_some());
                to
            } else {
                move_away(&server, old.session(), old.block())
            };
            let new = TabId(format!("{to}/{}", old.block()));
            catch_up(&mut engine);
            until(&mut engine, "the tab", |e| {
                !e.log.session("s").unwrap().closing()
            });
            assert_eq!(engine.tab("s").unwrap().as_ref(), Some(&new));
            let session = engine.log.session("s").unwrap();
            assert_eq!(session.turn(), turn.as_deref(), "unseen: {unseen}");
            say(&mut engine, &state, "done", |s| s.gate_open());
            let delivery = Delivery {
                message: "m".into(),
                session: "s".into(),
                attempt: "a".into(),
                text: "text".into(),
                seen: None,
            };
            let typing = DeliveryResult::Busy {
                state: BusyState::Typing,
            };
            assert_eq!(engine.deliver(&delivery).unwrap(), typing);
            let args = serde_json::json!({"session_id":to,"block_id":new.block(),"args":{}});
            until(&mut engine, "the prompt on its screen", |_| {
                let screen = person(&server, "com.superlogical.terminal.format", args.clone());
                screen.to_string().contains("[ono ")
            });
            std::fs::write(state.join("stop"), "").unwrap();
            until(&mut engine, "the end", |e| end(e).is_some());
            let crash = (EndReason::Crashed, false, Some(ExitEvidence::ExitCode(7)));
            assert_eq!(end(&engine), Some(crash));
        }
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_crash_after_a_move_is_told_however_late_its_events_come() {
        let (mut engine, server, state) = connected();
        let tab = talker(&mut engine, &state);
        let driver = Arc::clone(engine.link.as_ref().unwrap().driver());
        let queue = engine.link.as_ref().unwrap().queue();
        // onod handles nothing meanwhile.
        move_away(&server, tab.session(), tab.block());
        std::fs::write(state.join("stop"), "").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let gone = loop {
            if let TabRead::NotFound { seq } = driver.program_status_records(&tab).unwrap() {
                break seq;
            }
            assert!(Instant::now() < deadline, "the agent never exited");
        };
        let left =
            |(at, change): &(TabId, Change)| *at == tab && matches!(change, Change::BlockClosed);
        let stalled = queue.stall(gone, left);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(13) {
            engine.step().unwrap();
            assert_eq!(end(&engine), None, "after {:?}", start.elapsed());
            thread::sleep(Duration::from_millis(10));
        }
        assert!(engine.log.session("s").unwrap().block_closed());
        queue.go_on(stalled);
        until(&mut engine, "the end", |e| end(e).is_some());
        let crash = (EndReason::Crashed, false, Some(ExitEvidence::ExitCode(7)));
        assert_eq!(end(&engine), Some(crash));
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_tab_closed_for_good_ends_after_ten_seconds() {
        let (mut engine, _server, state) = connected();
        let tab = talker(&mut engine, &state);
        let driver = Arc::clone(engine.link.as_ref().unwrap().driver());
        driver.close(&tab).unwrap();
        let start = Instant::now();
        until(&mut engine, "block_closed", |e| {
            e.log.session("s").unwrap().block_closed()
        });
        // It may still be moving, so nobody is told that it is gone.
        let delete = command("s", "d", Action::Delete { erase: false });
        let asked = work(&mut engine, &delete).run();
        assert_eq!(engine.complete(asked).unwrap(), None);
        until(&mut engine, "the end", |e| end(e).is_some());
        let waited = start.elapsed();
        assert!(waited >= Duration::from_secs(10), "{waited:?}");
        assert!(waited < Duration::from_secs(20), "{waited:?}");
        assert_eq!(end(&engine), Some((EndReason::Normal, false, None)));
        assert_eq!(answer(&mut engine, &delete), HostResult::Ok);
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn deleting_a_session_closes_its_tab_even_if_that_has_just_moved() {
        let (mut engine, server, state) = connected();
        let tab = talker(&mut engine, &state);
        let delete = command("s", "d", Action::Delete { erase: false });
        let closing = work(&mut engine, &delete);
        move_away(&server, tab.session(), tab.block());
        let report = engine.complete(closing.run()).unwrap();
        assert_eq!(report, Some(super::report("d", "s", HostResult::Ok)));
        assert_eq!(tab_count(&engine), 0);
        until(&mut engine, "the end", |e| end(e).is_some());
        assert_eq!(end(&engine), Some((EndReason::Normal, false, None)));
    }

    /// Rex answers a close only once the program has ended, and that can take seconds.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_slow_close_does_not_hold_up_a_delivery_to_another_tab() {
        let (mut engine, _server, state) = connected();
        let slow = state.join("slow");
        std::fs::create_dir(&slow).unwrap();
        let script = format!(
            "#!/bin/sh\ncd '{}'\ntrap 'touch asked; sleep 2; exit 0' HUP TERM\n\
             printf '\\033]7501;state=idle\\007'\nwhile :; do sleep 0.1; done\n",
            slow.display()
        );
        std::fs::write(state.join("agent"), script).unwrap();
        let open = work(&mut engine, &command("slow", "o", sleeper(&state))).run();
        engine.complete(open).unwrap();
        until(&mut engine, "the slow one", |e| {
            e.log.session("slow").unwrap().gate_open()
        });
        talker(&mut engine, &state);
        say(&mut engine, &state, "idle", Session::gate_open);

        let delete = command("slow", "d", Action::Delete { erase: false });
        let closing = work(&mut engine, &delete);
        let began = Instant::now();
        let closing = thread::spawn(move || (closing.run(), Instant::now()));
        until(&mut engine, "the close", |_| slow.join("asked").exists());
        let delivery = Delivery {
            message: "m".into(),
            session: "s".into(),
            attempt: "a".into(),
            text: "first".into(),
            seen: None,
        };
        let result = engine.deliver(&delivery).unwrap();
        let answered = Instant::now();
        let (finished, closed) = closing.join().unwrap();
        assert!(closed > answered, "the tab closed before the delivery");
        assert!(closed - began > Duration::from_secs(1), "it closed at once");
        let typing = DeliveryResult::Busy {
            state: BusyState::Typing,
        };
        assert_eq!(result, typing);
        let report = engine.complete(finished).unwrap();
        assert_eq!(report, Some(super::report("d", "slow", HostResult::Ok)));
    }

    /// Rex may hear of the close at any moment, so a look at the tab proves nothing.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn nothing_is_typed_into_a_tab_that_is_being_closed() {
        let (mut engine, _server, state) = connected();
        talker(&mut engine, &state);
        let delete = command("s", "d", Action::Delete { erase: false });
        let closing = work(&mut engine, &delete);
        let delivery = Delivery {
            message: "m".into(),
            session: "s".into(),
            attempt: "a".into(),
            text: "first".into(),
            seen: None,
        };
        let unavailable = DeliveryResult::Busy {
            state: BusyState::RexUnavailable,
        };
        assert_eq!(engine.deliver(&delivery).unwrap(), unavailable);
        let log = std::fs::read_to_string(state.join("onod.log")).unwrap();
        let why = "session s: typing nothing: its tab is being closed";
        assert!(log.contains(why), "{log}");
        // Rex refuses. The tab stays, and the worker hears that it takes prompts again.
        let Work {
            request,
            session,
            driver,
            ..
        } = closing;
        let answer = Answer::Close {
            erase: false,
            closed: Err(io::Error::other("no")),
        };
        let finished = Finished {
            request,
            session,
            driver,
            answer,
        };
        assert!(matches!(
            engine.complete(finished).unwrap(),
            Some(HostReport::HostResult {
                result: HostResult::Failed { .. },
                ..
            })
        ));
        until(&mut engine, "the gate", |e| {
            e.log.session("s").unwrap().gate_open()
        });
        let last = engine.log.session("s").unwrap().events().back().unwrap();
        assert_eq!(last.event, Lifecycle::Ready);
        let typing = DeliveryResult::Busy {
            state: BusyState::Typing,
        };
        assert_eq!(engine.deliver(&delivery).unwrap(), typing);
    }

    /// Closes wait for each other, and until then Rex still shows the tab as open.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_tab_that_waits_for_its_close_does_not_say_ready() {
        let (mut engine, _server, state) = connected();
        talker(&mut engine, &state);
        let _waits = work(
            &mut engine,
            &command("s", "d", Action::Delete { erase: false }),
        );
        let delivery = Delivery {
            message: "m".into(),
            session: "s".into(),
            attempt: "a".into(),
            text: "first".into(),
            seen: None,
        };
        let unavailable = DeliveryResult::Busy {
            state: BusyState::RexUnavailable,
        };
        assert_eq!(engine.deliver(&delivery).unwrap(), unavailable);
        let before = engine.log.session("s").unwrap().events().len();
        let end = Instant::now() + Duration::from_millis(4 * RETRY_MS);
        while Instant::now() < end {
            engine.step().unwrap();
            thread::sleep(Duration::from_millis(10));
        }
        let session = engine.log.session("s").unwrap();
        assert_eq!(session.events().len(), before);
        assert!(!session.gate_open());
    }

    /// What onod has heard of the move by then does not matter.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_delete_that_finds_no_tab_during_a_move_is_not_done() {
        for heard_all in [true, false] {
            let what = format!("heard all: {heard_all}");
            let (mut engine, server, state) = connected();
            let tab = talker(&mut engine, &state);
            let delete = command("s", "d", Action::Delete { erase: false });
            let Work {
                request, session, ..
            } = work(&mut engine, &delete);
            let driver = Arc::clone(engine.link.as_ref().unwrap().driver());
            move_away(&server, tab.session(), tab.block());
            // As if Rex had been asked between the two halves of the move.
            let closed = Err(io::ErrorKind::NotFound.into());
            let finished = Finished {
                request,
                session,
                driver: Arc::clone(&driver),
                answer: Answer::Close {
                    erase: false,
                    closed,
                },
            };
            let queue = engine.link.as_ref().unwrap().queue();
            let last = |(at, change): &(TabId, Change)| match change {
                Change::Returned => heard_all && at.block() == tab.block(),
                Change::Hidden => !heard_all && *at == tab,
                _ => false,
            };
            let stalled = queue.stall(driver.tabs().unwrap().seq, last);
            assert_eq!(engine.complete(finished).unwrap(), None, "{what}");
            queue.go_on(stalled);
            assert_eq!(tab_count(&engine), 1, "{what}");
            catch_up(&mut engine);
            until(&mut engine, "the tab", |e| {
                !e.log.session("s").unwrap().closing()
            });
            let again = work(&mut engine, &delete).run();
            let report = engine.complete(again).unwrap();
            let done = super::report("d", "s", HostResult::Ok);
            assert_eq!(report, Some(done), "{what}");
            assert_eq!(tab_count(&engine), 0, "{what}");
        }
    }

    /// Moves the window of `block` to a new session, whose id it gives back.
    pub(super) fn move_away(server: &Server, session: &str, block: &str) -> String {
        let label = serde_json::json!({"label":"elsewhere"});
        let to = person(server, "session.create", label);
        let to = to["session_id"].as_str().unwrap().to_owned();
        move_to(server, session, block, &to);
        to
    }

    pub(super) fn move_to(server: &Server, session: &str, block: &str, to: &str) {
        use serde_json::json;
        let blocks = person(server, "session.list_blocks", json!({"session_id":session}));
        let blocks = blocks["blocks"].as_array().unwrap();
        let ours = blocks.iter().find(|b| b["block_id"] == block).unwrap();
        let args = json!({"session_id":session,"window_id":ours["window_id"],"to_session_id":to});
        person(server, "session.transfer_window", args);
    }

    /// Rex lets go of a tab that Undo could bring back after one minute.
    #[test]
    #[ignore = "takes two minutes, and needs rex"]
    fn a_missing_tab_counts_as_gone_only_after_two_minutes() {
        use serde_json::json;
        let case = |moved: bool, undoable: bool| {
            let what = format!("moved {moved}, undoable {undoable}");
            let (mut engine, server, state) = connected();
            let open = command("s", "r", sleeper(&state));
            let mut finished = work(&mut engine, &open).run();
            let Answer::Open(Ok((opened, _))) = &finished.answer else {
                panic!("the tab did not open");
            };
            let (session, block) = opened.tab.0.split_once('/').unwrap();
            let (mut session, block) = (session.to_owned(), block.to_owned());
            if moved {
                session = move_away(&server, &session, &block);
            }
            let args = json!({"session_id":session,"block_id":block,"undoable":undoable});
            person(&server, "block.close", args);
            let error = OpenError::Unanswered(io::ErrorKind::TimedOut.into());
            finished.answer = Answer::Open(Err(error));
            engine.complete(finished).unwrap();
            let start = Instant::now();
            while engine.opens.outcome("r").is_none() {
                engine.step().unwrap();
                thread::sleep(Duration::from_millis(10));
                assert!(start.elapsed() < Duration::from_secs(200), "{what}");
            }
            let result = answer(&mut engine, &open);
            assert!(matches!(result, HostResult::Failed { .. }), "{what}");
            let waited = start.elapsed().as_secs();
            assert!(waited >= 119, "{what}: after {waited} s");
        };
        let cases = [(false, false), (false, true), (true, true)];
        thread::scope(|scope| {
            for (moved, undoable) in cases {
                scope.spawn(move || case(moved, undoable));
            }
        });
    }

    /// Rex has brought the tab back but forgotten its key.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn after_rex_restarts_only_a_person_can_settle_an_open() {
        let (mut engine, mut server, state) = connected_to(Server::start_to_restore());
        let open = command("s", "r", sleeper(&state));
        unanswered(&mut engine, &open);
        assert!(engine.strays("s").is_err(), "onod can still find out");
        server.restart();
        until(&mut engine, "the other Rex", |e| {
            let answer = e.opens.answer("r");
            answer.is_some_and(|(_, trusted)| !trusted)
        });
        // Its placeholder signs, but proves nothing.
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            engine.step().unwrap();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(engine.begin(&open).unwrap(), Next::Unknown));
        let views = engine.sessions();
        let view = views.iter().find(|view| view.id == "s").unwrap();
        assert!(view.unanswered && view.tab.is_none());
        let strays = engine.strays("s").unwrap();
        let tabs = strays.list().unwrap();
        assert!(tabs.iter().any(|t| t.label != "ono placeholder"));
        assert!(engine.settle_without_tab("other").unwrap().is_err());
        engine.settle_without_tab("s").unwrap().unwrap();
        let result = answer(&mut engine, &open);
        assert!(matches!(result, HostResult::Failed { .. }), "{result:?}");
        assert!(engine.sessions().is_empty());
        assert!(engine.settle_without_tab("s").unwrap().is_err());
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
        let tab = engine.tab("s").unwrap().unwrap();
        let link = engine.link.as_mut().unwrap();
        let tabs = link.driver().reconcile().unwrap().tabs;
        let (record, working) = tabs[&tab].records.first_key_value().unwrap();
        let report = Report {
            status: Status::Idle,
            updated_at: working.updated_at + 1,
        };
        let record = record.clone();
        let change = Change::Reported {
            record,
            report,
            reporter: None,
        };
        let seq = link.inject(tab.clone(), change);
        let exit = Exit {
            exit_code: 7,
            error: None,
        };
        link.exited(tab.block().into(), seq, exit);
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
        {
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
                        match link::list(driver).unwrap().remove(opened.tab.block()) {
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
            engine.complete(finished).unwrap();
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
