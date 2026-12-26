//! One live connection to Rex, and the view of a tab that a delivery works with.
//!
//! Reads and events share a connection, because only its `seq` tells what a read
//! includes. Keys go over a second one, so that a slow reply to a key does not
//! hold up the read with which a hook confirms the prompt. Tabs are closed over a
//! third: Rex answers a close only once the program has ended, and a connection has
//! one call at a time (`specs/slow-close.spock`).
use crate::delivery::{Clock, Tab};
use crate::names::Write;
use crate::process::ProcessIdentity;
use ono_harnesses::{Screen, event::Harness};
use ono_rex::{
    Change, Exit, LabelError, Launch, MuxDriver, MuxEvent, OpenError, Records, Removal, Reporters,
    RexDriver, TabId, TabRead, WindowChange, WindowLabel,
};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// A key or a read normally takes a few milliseconds.
const KEY_WAIT: Duration = Duration::from_millis(500);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Rex's events, in order, until the first error.
#[derive(Default)]
pub struct Queue {
    events: Mutex<VecDeque<io::Result<MuxEvent>>>,
    arrived: Condvar,
}
impl Queue {
    fn push(&self, event: io::Result<MuxEvent>) {
        lock(&self.events).push_back(event);
        self.arrived.notify_all();
    }
    fn pop(&self, wait: Duration) -> Option<io::Result<MuxEvent>> {
        let events = lock(&self.events);
        let (mut events, _) = self
            .arrived
            .wait_timeout_while(events, wait, |events| events.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        events.pop_front()
    }
    /// As if the events after `last` were still on their way. Waits until those up
    /// to `seq` are here, and they do not come by themselves any more.
    #[cfg(test)]
    pub fn stall(&self, seq: u64, last: impl Fn(&(TabId, Change)) -> bool) -> Stalled {
        let lacks = |events: &mut VecDeque<io::Result<MuxEvent>>| {
            let newest = events.back().map(|e| e.as_ref().unwrap().seq);
            newest.is_none_or(|newest| newest < seq)
        };
        let (mut events, waited) = self
            .arrived
            .wait_timeout_while(lock(&self.events), Duration::from_secs(10), lacks)
            .unwrap();
        assert!(!waited.timed_out(), "the events never arrived");
        let is_last = |e: &io::Result<MuxEvent>| e.as_ref().unwrap().changes.iter().any(&last);
        let at = events.iter().position(is_last).unwrap();
        Stalled(events.split_off(at + 1))
    }
    #[cfg(test)]
    pub fn go_on(&self, stalled: Stalled) {
        for event in stalled.0 {
            self.push(event);
        }
    }
    /// Returns once there is something to pop, or after `wait`.
    pub fn wait(&self, wait: Duration) {
        let events = lock(&self.events);
        let _ = self
            .arrived
            .wait_timeout_while(events, wait, |events| events.is_empty());
    }
}

#[cfg(test)]
pub struct Stalled(VecDeque<io::Result<MuxEvent>>);

/// Calls Rex. What it returns hands over the answer.
type Job = Box<dyn FnOnce(&RexDriver) -> Box<dyn FnOnce()> + Send>;

/// Runs one call at a time on its own thread, since the driver's calls can take
/// five seconds and nothing here may wait that long.
struct Lane {
    jobs: mpsc::Sender<Job>,
    busy: Arc<(Mutex<bool>, Condvar)>,
}
impl Lane {
    fn new(driver: Arc<RexDriver>) -> Self {
        let (jobs, queue) = mpsc::channel::<Job>();
        let busy = Arc::new((Mutex::new(false), Condvar::new()));
        let done = Arc::clone(&busy);
        thread::spawn(move || {
            for job in queue {
                let answer = job(&driver);
                // First, or whoever gets the answer could find the lane still busy.
                *lock(&done.0) = false;
                done.1.notify_all();
                answer();
            }
        });
        Self { jobs, busy }
    }
    fn idle(&self) -> bool {
        self.idle_within(Duration::ZERO)
    }
    fn idle_within(&self, wait: Duration) -> bool {
        let busy = lock(&self.busy.0);
        let (busy, _) = self
            .busy
            .1
            .wait_timeout_while(busy, wait, |busy| *busy)
            .unwrap_or_else(PoisonError::into_inner);
        !*busy
    }
    /// The answer, or None if an earlier call or this one takes too long.
    fn call<T: Send + 'static>(
        &self,
        wait: Duration,
        f: impl FnOnce(&RexDriver) -> T + Send + 'static,
    ) -> Option<T> {
        let deadline = Instant::now() + wait;
        let busy = lock(&self.busy.0);
        let (mut busy, _) = self
            .busy
            .1
            .wait_timeout_while(busy, wait, |busy| *busy)
            .unwrap_or_else(PoisonError::into_inner);
        if *busy {
            return None;
        }
        *busy = true;
        drop(busy);
        let (reply, answer) = mpsc::channel();
        self.jobs
            .send(Box::new(move |driver| {
                let answer = f(driver);
                Box::new(move || {
                    // Nobody listens any more after a timeout.
                    let _ = reply.send(answer);
                })
            }))
            .ok()?;
        answer
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()
    }
}

/// What to ask Rex about a window's label.
pub enum Ask {
    Read(TabId),
    Write(Write),
}
pub enum Said {
    Read(io::Result<Option<WindowLabel>>),
    Written(Result<u64, LabelError<io::Error>>),
}

/// Asks about labels, one after another. Nobody waits for an answer.
struct Labels {
    asks: mpsc::Sender<(String, Ask)>,
    answers: mpsc::Receiver<(String, Said)>,
    /// The sessions with an answer to come, and whether their tab has moved since.
    asked: BTreeMap<String, bool>,
}
impl Labels {
    fn new(driver: Arc<RexDriver>) -> Self {
        let (asks, queue) = mpsc::channel::<(String, Ask)>();
        let (done, answers) = mpsc::channel();
        thread::spawn(move || {
            for (session, ask) in queue {
                let said = match ask {
                    Ask::Read(tab) => Said::Read(driver.window(&tab)),
                    Ask::Write(Write {
                        session,
                        window,
                        label,
                    }) => Said::Written(driver.label(&session, &window, label.as_deref())),
                };
                if done.send((session, said)).is_err() {
                    break;
                }
            }
        });
        Self {
            asks,
            answers,
            asked: BTreeMap::new(),
        }
    }
}

struct Item {
    seq: u64,
    tab: TabId,
    change: Change,
}

pub struct Link {
    driver: Arc<RexDriver>,
    closer: Arc<RexDriver>,
    /// The Rex server at the other end.
    instance: String,
    reads: Lane,
    keys: Lane,
    labels: Labels,
    queue: Arc<Queue>,
    _following: Following,
    /// Changes taken off the queue and not handled yet.
    items: VecDeque<Item>,
    /// The same of windows.
    windows: VecDeque<WindowChange>,
    /// The last event taken off the queue.
    taken: u64,
    /// What a read after a gap already included, by block. Older events only repeat it.
    included: BTreeMap<String, u64>,
    /// The first read of each block. Some events up to there add nothing to it.
    opened: BTreeMap<String, FirstRead>,
    /// Programs that a listing found ended, to be told once the events up to it
    /// have been handled. Rex sent the event itself before this connection.
    exited: Vec<(u64, String, Exit)>,
    broken: Option<io::Error>,
}

/// Without it, the threads that read events end at the next one. A link that was only half
/// made drops it too.
#[derive(Default)]
struct Following {
    closed: Arc<AtomicBool>,
}

impl Drop for Following {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

impl Link {
    pub fn connect(socket: &Path, tabs: &[TabId]) -> io::Result<Self> {
        let queue = Arc::new(Queue::default());
        let following = Following::default();
        let subscribe = |keep: bool| -> io::Result<Arc<RexDriver>> {
            let driver = RexDriver::new(socket).with_known_tabs(tabs.iter().cloned());
            let events = driver.events()?;
            let (queue, closed) = (Arc::clone(&queue), Arc::clone(&following.closed));
            thread::spawn(move || {
                for event in events {
                    if closed.load(Ordering::Relaxed) {
                        break;
                    }
                    if keep || event.is_err() {
                        queue.push(event);
                    }
                }
            });
            Ok(Arc::new(driver))
        };
        let driver = subscribe(true)?;
        let instance = driver.instance()?;
        // The events of the others are the same ones. They have to be read all the same.
        let input = subscribe(false)?;
        let closer = subscribe(false)?;
        Ok(Self {
            reads: Lane::new(Arc::clone(&driver)),
            keys: Lane::new(Arc::clone(&input)),
            labels: Labels::new(input),
            driver,
            closer,
            instance,
            queue,
            _following: following,
            items: VecDeque::new(),
            windows: VecDeque::new(),
            taken: 0,
            included: BTreeMap::new(),
            opened: BTreeMap::new(),
            exited: Vec::new(),
            broken: None,
        })
    }

    pub fn queue(&self) -> Arc<Queue> {
        Arc::clone(&self.queue)
    }

    pub fn broken(&mut self) -> Option<io::Error> {
        self.broken.take()
    }

    pub fn driver(&self) -> &Arc<RexDriver> {
        &self.driver
    }

    /// Only to close tabs. Its events are not followed, so the `seq` of what it reads
    /// means nothing to anybody else.
    pub fn closer(&self) -> &Arc<RexDriver> {
        &self.closer
    }

    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// Every event up to here has been handled, or left by `next`.
    pub fn taken(&self) -> u64 {
        self.taken
    }

    /// The last event about this block that `next` has left.
    pub fn news(&self, block: &str) -> Option<u64> {
        let about = self.items.iter().rev().find(|i| i.tab.block() == block);
        about.map(|item| item.seq)
    }

    /// As if Rex had just sent this.
    #[cfg(test)]
    pub fn inject(&mut self, tab: TabId, change: Change) -> u64 {
        self.taken += 1;
        let seq = self.taken;
        self.items.push_back(Item { seq, tab, change });
        seq
    }

    /// Everything up to here has been handled for this tab.
    pub fn processed(&self, block: &str) -> u64 {
        let waiting = self.items.iter().find(|item| item.tab.block() == block);
        waiting.map_or(self.taken, |item| item.seq - 1)
    }

    /// Moves one event from the queue to the items.
    fn take(&mut self, wait: Duration) -> bool {
        if self.broken.is_some() {
            return false;
        }
        match self.queue.pop(wait) {
            Some(Ok(event)) => {
                self.taken = event.seq;
                self.windows.extend(event.windows);
                for (tab, change) in event.changes {
                    let first = self.opened.get(tab.block());
                    if !first.is_some_and(|first| first.supersedes(event.seq, &change)) {
                        self.items.push_back(Item {
                            seq: event.seq,
                            tab,
                            change,
                        });
                    }
                }
                true
            }
            Some(Err(error)) => {
                self.broken = Some(error);
                false
            }
            None => false,
        }
    }

    /// The next change, and whether a read after a gap already included it. The
    /// changes of tabs that `leave` picks stay where they are.
    pub fn next(&mut self, leave: impl Fn(&str) -> bool) -> Option<(String, Change, bool)> {
        let at = loop {
            match self.items.iter().position(|item| !leave(item.tab.block())) {
                Some(at) => break at,
                None if self.take(Duration::ZERO) => {}
                None => return self.next_exit(leave),
            }
        };
        let item = self.items.remove(at)?;
        let held = self
            .included
            .get(item.tab.block())
            .is_some_and(|at| item.seq <= *at);
        Some((item.tab.block().into(), item.change, held))
    }

    /// The next change of a window, of all events that `next` has seen.
    pub fn next_window(&mut self) -> Option<WindowChange> {
        self.windows.pop_front()
    }

    /// Asks about the label of a session's window. One question at a time each.
    pub fn ask(&mut self, session: &str, ask: Ask) {
        // The thread ends with this link only.
        if self.labels.asks.send((session.into(), ask)).is_ok() {
            self.labels.asked.insert(session.into(), false);
        }
    }

    pub fn asks(&self, session: &str) -> bool {
        self.labels.asked.contains_key(session)
    }

    pub fn asks_any(&self) -> bool {
        !self.labels.asked.is_empty()
    }

    /// A read that is on its way can tell of the old window.
    pub fn moved(&mut self, session: &str) {
        if let Some(moved) = self.labels.asked.get_mut(session) {
            *moved = true;
        }
    }

    /// The next answer. A read from before a move does not count.
    pub fn said(&mut self) -> Option<(String, Said)> {
        loop {
            let (session, said) = self.labels.answers.try_recv().ok()?;
            let moved = self.labels.asked.remove(&session).unwrap_or_default();
            if !moved || matches!(said, Said::Written(_)) {
                return Some((session, said));
            }
        }
    }

    fn next_exit(&mut self, leave: impl Fn(&str) -> bool) -> Option<(String, Change, bool)> {
        let ready =
            |(seq, block, _): &(u64, String, Exit)| !leave(block) && self.processed(block) >= *seq;
        let at = self.exited.iter().position(ready)?;
        let (_, block, Exit { exit_code, error }) = self.exited.remove(at);
        Some((block, Change::ChildExited { exit_code, error }, false))
    }

    /// The program of a tab had ended when event `seq` was the last one.
    pub fn exited(&mut self, block: String, seq: u64, exit: Exit) {
        self.exited.push((seq, block, exit));
    }

    /// Follows a tab that onod has opened. If that was over an earlier connection,
    /// the agent's reports may only be in the read. They take their place among
    /// the events.
    pub fn adopt(&mut self, opened: Opened) {
        let Opened {
            tab,
            first,
            records,
            reporters,
        } = opened;
        let seq = first.seq;
        // It may have been in another session in between, under another id.
        let ours = |item: &Item| item.tab.block() == tab.block();
        self.items
            .retain(|item| !ours(item) || !first.supersedes(item.seq, &item.change));
        let later = self.items.iter().position(|item| item.seq > seq);
        let at = later.unwrap_or(self.items.len());
        for (record, report) in records {
            let reporter = reporters.get(&record).copied().flatten();
            let change = Change::Reported {
                record,
                report,
                reporter,
            };
            let tab = tab.clone();
            self.items.insert(at, Item { seq, tab, change });
        }
        self.opened.insert(tab.block().into(), first);
    }

    /// Whether a tab that was there at its first read is there still, as far as the
    /// events tell that have come. If its program has ended, it may go.
    pub fn stays(&self, opened: &Opened) -> bool {
        let FirstRead { seq, found } = opened.first;
        let about = self.items.iter();
        let mut about = about.filter(|item| item.tab.block() == opened.tab.block());
        let ended = |item: &Item| matches!(item.change, Change::ChildExited { .. });
        let next = about.find(|item| ended(item) || item.seq > seq && is_about_place(&item.change));
        found && self.taken >= seq && next.is_none_or(ended)
    }

    /// Whether every event that the last read after a gap included has been handled.
    pub fn caught_up(&self, tab: &TabId) -> bool {
        self.included
            .get(tab.block())
            .is_none_or(|at| self.processed(tab.block()) >= *at)
    }
}

/// Where a new tab goes.
pub enum Target {
    /// In a window of its own, with this label.
    Group {
        group: String,
        label: Option<String>,
    },
    Beside(TabId),
}

pub struct Opened {
    pub tab: TabId,
    first: FirstRead,
    /// What it found, and who had reported it.
    records: Records,
    reporters: Reporters,
}

#[derive(Debug, Clone, Copy)]
struct FirstRead {
    seq: u64,
    /// Whether the tab was there.
    found: bool,
}
impl FirstRead {
    /// Whether the read already tells what came of this. An exit is never told by it.
    fn supersedes(&self, seq: u64, change: &Change) -> bool {
        seq <= self.seq && (only_opening(change) || self.found && is_about_place(change))
    }
}

/// Such changes come when a tab is closed, brought back or moved.
fn is_about_place(change: &Change) -> bool {
    matches!(
        change,
        Change::Hidden | Change::Returned | Change::BlockClosed
    )
}

/// Whether a change from before a new tab's first read adds nothing to it. A
/// removal without a time would even undo what the read found.
fn only_opening(change: &Change) -> bool {
    matches!(
        change,
        Change::Returned
            | Change::Removed {
                why: Removal::Cleared | Removal::ByRex,
                ..
            }
    )
}

// These wait for Rex, up to five seconds each. Never call them under the engine's lock.

/// What Rex knows of a tab, whoever opened it.
pub struct Listed {
    pub tab: TabId,
    /// Who reports its status, if that is an agent that onod knows and it runs.
    pub agent: Option<(Harness, ProcessIdentity)>,
    /// Where the program in the foreground works.
    pub cwd: Option<PathBuf>,
    /// Whatever it says about the status includes the events up to here.
    pub seq: u64,
    pub root: Option<ProcessIdentity>,
    /// Set once the program has ended, with the last event before the listing.
    pub exit: Option<(u64, Exit)>,
}
/// By block.
pub type Listing = BTreeMap<String, Listed>;

/// Every tab there is.
pub fn list(driver: &RexDriver) -> io::Result<Listing> {
    // It fails if a tab closes while it runs.
    let mut result = driver.reconcile();
    for _ in 0..2 {
        if result.is_ok() {
            break;
        }
        result = driver.reconcile();
    }
    let tabs = result?.tabs.into_iter().map(|(tab, found)| {
        let agent = found.agent.and_then(|agent| {
            let harness = ono_harnesses::reports_as(&agent.app)?;
            Some((harness, ProcessIdentity::of(agent.pid)?))
        });
        let listed = Listed {
            tab: tab.clone(),
            agent,
            cwd: found.cwd,
            seq: found.seq,
            root: found.root_pid.and_then(ProcessIdentity::of),
            exit: found.exit.map(|exit| (found.seq, exit)),
        };
        (tab.block().into(), listed)
    });
    Ok(tabs.collect())
}

/// Opens a tab and reads it, so that the events of its opening are known.
/// Without that they look like an Undo.
pub fn open(
    driver: &RexDriver,
    target: &Target,
    launch: &Launch,
) -> Result<Opened, OpenError<io::Error>> {
    let tab = match target {
        Target::Group { group, label } => driver.open(group, label.as_deref(), launch)?,
        Target::Beside(tab) => driver.split(tab, launch)?,
    };
    // The tab is there, so it has to be followed even if the read fails.
    Ok(read(driver, tab.clone()).unwrap_or(Opened {
        tab,
        first: FirstRead {
            seq: 0,
            found: false,
        },
        records: Records::new(),
        reporters: Reporters::new(),
    }))
}

/// Reads a tab that was opened before.
pub fn read(driver: &RexDriver, tab: TabId) -> io::Result<Opened> {
    let (tab, seq, found, records, reporters) = match driver.program_status_records(&tab)? {
        TabRead::Found {
            tab,
            seq,
            records,
            reporters,
        } => (tab, seq, true, records, reporters),
        TabRead::NotFound { seq } => (tab, seq, false, Records::new(), Reporters::new()),
    };
    Ok(Opened {
        tab,
        first: FirstRead { seq, found },
        records,
        reporters,
    })
}

/// Closes a tab, also if it has just moved. `NotFound` if it is in no session. Rex takes the
/// tab out of its session at once, and refuses keys and reads from then on. It answers when
/// the program has ended, which it gives a second.
pub fn close(driver: &RexDriver, tab: &TabId) -> io::Result<()> {
    match driver.close(tab) {
        Err(gone) if gone.kind() == io::ErrorKind::NotFound => {
            match driver.program_status_records(tab)? {
                TabRead::Found { tab, .. } => driver.close(&tab),
                TabRead::NotFound { .. } => Err(gone),
            }
        }
        result => result,
    }
}

/// What a read is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Something is typed next, so a key still on its way has to arrive first.
    Type,
    /// A hook, for which even a late answer counts. A key that has not returned
    /// does not matter.
    Look,
    /// Repeats a read that Rex did not answer.
    Retry,
    /// Looks after a gap. What the read includes is not replayed.
    Recover,
}

/// A tab as `Log`'s operations see it. Without a link nothing is read or typed.
pub struct View<'a, C> {
    pub link: Option<&'a mut Link>,
    pub tab: TabId,
    pub purpose: Purpose,
    /// Nothing is typed unless this process would get it. After an agent that a
    /// person started, that is a shell, which would run a prompt as a command. Rex
    /// says `idle` all the same if the agent was killed or stopped with Ctrl+Z.
    pub only_to: Option<ProcessIdentity>,
    pub clock: &'a C,
}

impl<C: Clock> View<'_, C> {
    fn left(&self, deadline_ms: u64) -> Duration {
        Duration::from_millis(deadline_ms.saturating_sub(self.clock.awake_ms()))
    }
    fn key(
        &mut self,
        wait: Duration,
        press: impl FnOnce(&RexDriver, &TabId) -> io::Result<()> + Send + 'static,
    ) -> bool {
        let tab = self.tab.clone();
        self.link.as_ref().is_some_and(|link| {
            link.keys
                .call(wait, move |driver| press(driver, &tab).is_ok())
                .unwrap_or(false)
        })
    }
}

impl<C: Clock> Tab for View<'_, C> {
    fn read(&mut self, deadline_ms: u64) -> Option<TabRead> {
        let wait = self.left(deadline_ms);
        // Writing the log can take all the time there was. A read that nobody waits
        // for would only stand in the way of the next one.
        if wait.is_zero() {
            return None;
        }
        // It can be the Enter of another tab, which takes some 20 ms.
        if self.purpose == Purpose::Type && !self.link.as_ref()?.keys.idle_within(wait) {
            return None;
        }
        let wait = self.left(deadline_ms);
        let link = self.link.as_deref_mut()?;
        // With a hung Rex, only a hook is worth the wait. The others come back.
        if self.purpose != Purpose::Look && !link.reads.idle() {
            return None;
        }
        let tab = self.tab.clone();
        let typing = matches!(self.purpose, Purpose::Type | Purpose::Retry);
        let only_to = self.only_to.filter(|_| typing);
        let read = link
            .reads
            .call(wait, move |driver| {
                let read = driver.program_status_records(&tab)?;
                if let (Some(agent), TabRead::Found { tab, .. }) = (only_to, &read) {
                    let gets_it = driver.foreground(tab)? == Some(agent.pid) && agent.is_running();
                    if !gets_it {
                        return Err(io::Error::other("the agent is not in the foreground"));
                    }
                }
                Ok(read)
            })?
            .ok()?;
        if self.purpose == Purpose::Recover
            && let TabRead::Found { seq, .. } = &read
        {
            link.included.insert(self.tab.block().into(), *seq);
        }
        Some(read)
    }
    fn pending(&mut self, deadline_ms: u64) -> Option<Change> {
        loop {
            let wait = self.left(deadline_ms);
            let link = self.link.as_deref_mut()?;
            // Other tabs' changes stay where they are, in order.
            if let Some(at) = link
                .items
                .iter()
                .position(|i| i.tab.block() == self.tab.block())
            {
                return link.items.remove(at).map(|item| item.change);
            }
            if wait.is_zero() || !link.take(wait) {
                return None;
            }
        }
    }
    fn processed_seq(&self) -> u64 {
        self.link
            .as_ref()
            .map_or(0, |link| link.processed(self.tab.block()))
    }
    fn screen(&mut self, deadline_ms: u64) -> Option<Screen> {
        let wait = self.left(deadline_ms);
        let link = self.link.as_deref()?;
        // Keys that are still on their way would change what it shows.
        if wait.is_zero() || !link.keys.idle() || !link.reads.idle() {
            return None;
        }
        let tab = self.tab.clone();
        let screen = link.reads.call(wait, move |driver| driver.screen(&tab))?;
        Some(Screen::parse(&screen.ok()?))
    }
    /// Like the next two it does not wait: the hook can arrive before the reply, and what
    /// the reply says does not matter.
    fn send(&mut self, text: &str) {
        let text = text.to_owned();
        self.key(Duration::ZERO, move |driver, tab| driver.send(tab, &text));
    }
    fn enter(&mut self) {
        self.key(Duration::ZERO, |driver, tab| driver.enter(tab));
    }
    fn delete_text(&mut self) {
        self.key(Duration::ZERO, |driver, tab| driver.delete_text(tab));
    }
    fn escape(&mut self) -> bool {
        self.key(KEY_WAIT, |driver, tab| driver.escape(tab))
    }
    fn ctrl_c(&mut self) -> bool {
        self.key(KEY_WAIT, |driver, tab| driver.ctrl_c(tab))
    }
}

#[cfg(test)]
#[path = "../../ono-rex/src/isolated/support.rs"]
pub(crate) mod support;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write as _};
    use std::os::unix::net::{UnixListener, UnixStream};

    /// Passes on what comes, and says when there is nothing more.
    fn pass(mut from: UnixStream, mut to: UnixStream) -> mpsc::Receiver<()> {
        let (ended, end) = mpsc::channel();
        thread::spawn(move || {
            let mut part = [0; 4096];
            while let Ok(size @ 1..) = from.read(&mut part) {
                if to.write_all(&part[..size]).is_err() {
                    break;
                }
            }
            let _ = ended.send(());
        });
        end
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_link_that_was_only_half_made_leaves_no_connection_behind() {
        let server = support::Server::start();
        let between = server.socket.with_file_name("between");
        let listener = UnixListener::bind(&between).unwrap();
        let rex = server.socket.clone();
        // Two get through, and the third is refused.
        let connections = thread::spawn(move || {
            let through = [(); 2].map(|()| {
                let (ours, _) = listener.accept().unwrap();
                let theirs = UnixStream::connect(&rex).unwrap();
                pass(theirs.try_clone().unwrap(), ours.try_clone().unwrap());
                pass(ours, theirs)
            });
            drop(listener.accept().unwrap());
            through
        });
        assert!(Link::connect(&between, &[]).is_err());
        let through = connections.join().unwrap();
        // Its threads look only when Rex says something.
        let other = Link::connect(&server.socket, &[]).unwrap();
        let launch = Launch {
            program: "/bin/sleep".into(),
            args: vec!["60".into()],
            cwd: "/tmp".into(),
            env: BTreeMap::new(),
            env_remove: Default::default(),
            key: "test".into(),
        };
        let target = Target::Group {
            group: "tests".into(),
            label: None,
        };
        open(other.driver(), &target, &launch).unwrap();
        for end in through {
            let ended = end.recv_timeout(Duration::from_secs(5));
            assert_eq!(ended, Ok(()), "a connection stays open");
        }
    }

    /// Read as an Undo, it would make the harness's first `idle` look like the
    /// end of a turn that onod missed, and hold the tab.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn opening_a_tab_does_not_look_like_an_undo() {
        let server = support::Server::start();
        let mut link = Link::connect(&server.socket, &[]).unwrap();
        let driver = Arc::clone(link.driver());
        let launch = Launch {
            program: "/bin/sleep".into(),
            args: vec!["60".into()],
            cwd: "/tmp".into(),
            env: BTreeMap::new(),
            env_remove: Default::default(),
            key: "test".into(),
        };
        let first = open(
            &driver,
            &Target::Group {
                group: "tests".into(),
                label: None,
            },
            &launch,
        )
        .unwrap();
        let second = open(&driver, &Target::Beside(first.tab.clone()), &launch).unwrap();
        let ours = [first.tab.block(), second.tab.block()];
        // The events can be there before the tab is known to be ours.
        let deadline = Instant::now() + Duration::from_secs(5);
        while link.taken < second.first.seq {
            assert!(Instant::now() < deadline, "the events never arrived");
            assert!(link.next(|block| ours.contains(&block)).is_none());
            link.queue().wait(Duration::from_millis(20));
        }
        let returned = |link: &Link| {
            let mut changes = link.items.iter().map(|item| &item.change);
            changes.any(|change| matches!(change, Change::Returned))
        };
        assert!(returned(&link), "Rex tells of an opening as of an Undo");
        link.adopt(first);
        link.adopt(second);
        assert!(!returned(&link));
    }

    /// Enter does not wait for its reply. Two tabs can be due at the same moment, and the
    /// check of the second one then finds the key of the first one still on its way.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_check_waits_for_another_tabs_key_but_not_longer_than_it_may_take() {
        let server = support::Server::start();
        let mut link = Link::connect(&server.socket, &[]).unwrap();
        let launch = Launch {
            program: "/bin/sleep".into(),
            args: vec!["60".into()],
            cwd: "/tmp".into(),
            env: BTreeMap::new(),
            env_remove: Default::default(),
            key: "test".into(),
        };
        let target = Target::Group {
            group: "tests".into(),
            label: None,
        };
        let tab = open(&Arc::clone(link.driver()), &target, &launch)
            .unwrap()
            .tab;
        let clock = crate::clock::SystemClock;
        let mut read = |key: Duration, within: u64| {
            link.keys.call(Duration::ZERO, move |_| thread::sleep(key));
            assert!(!link.keys.idle(), "the key has arrived already");
            let mut view = View {
                link: Some(&mut link),
                tab: tab.clone(),
                purpose: Purpose::Type,
                only_to: None,
                clock: &clock,
            };
            view.read(clock.awake_ms() + within)
        };
        let found = read(Duration::from_millis(100), 5000);
        assert!(matches!(found, Some(TabRead::Found { .. })), "{found:?}");
        assert_eq!(read(Duration::from_secs(2), 100), None);
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_report_that_only_the_first_read_shows_comes_between_older_and_newer_events() {
        use ono_rex::{RecordId, Report, Status};
        let server = support::Server::start();
        let mut link = Link::connect(&server.socket, &[]).unwrap();
        let tab = TabId("session:s/block:b".into());
        let other = TabId("session:s/block:c".into());
        let report = |status: Status, updated_at| Report { status, updated_at };
        let reported = |status, at| Change::Reported {
            reporter: None,
            record: RecordId::Main,
            report: report(status, at),
        };
        let removed = Change::Removed {
            record: RecordId::Main,
            why: Removal::Cleared,
        };
        for (seq, tab, change) in [
            (1, &tab, Change::Returned),
            (2, &tab, removed),
            (3, &other, Change::Returned),
            (5, &tab, reported(Status::Working, 50)),
        ] {
            let tab = tab.clone();
            link.items.push_back(Item { seq, tab, change });
        }
        link.adopt(Opened {
            reporters: Reporters::new(),
            tab: tab.clone(),
            first: FirstRead {
                seq: 4,
                found: true,
            },
            records: Records::from([(RecordId::Main, report(Status::Idle, 40))]),
        });
        let left: Vec<_> = link.items.drain(..).map(|i| (i.tab, i.change)).collect();
        let expected = [
            (other, Change::Returned),
            (tab.clone(), reported(Status::Idle, 40)),
            (tab, reported(Status::Working, 50)),
        ];
        assert_eq!(format!("{left:?}"), format!("{expected:?}"));
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_first_read_that_found_the_tab_supersedes_moves_but_no_exit() {
        let server = support::Server::start();
        let mut link = Link::connect(&server.socket, &[]).unwrap();
        let home = TabId("session:a/block:b".into());
        let away = TabId("session:c/block:b".into());
        let exit = || Change::ChildExited {
            exit_code: 7,
            error: None,
        };
        let read = |found| Opened {
            reporters: Reporters::new(),
            tab: home.clone(),
            first: FirstRead { seq: 5, found },
            records: Records::new(),
        };
        let mut check = |changes: Vec<(u64, &TabId, Change)>, stays, left: &[Change]| {
            link.items.clear();
            link.taken = 9;
            for (seq, tab, change) in changes {
                let tab = tab.clone();
                link.items.push_back(Item { seq, tab, change });
            }
            assert_eq!(link.stays(&read(true)), stays);
            assert!(!link.stays(&read(false)), "nothing was found");
            link.adopt(read(true));
            let changes: Vec<_> = link.items.iter().map(|item| &item.change).collect();
            assert_eq!(format!("{changes:?}"), format!("{left:?}"));
        };
        // Away and back before the read.
        let moved = vec![
            (1, &home, Change::Hidden),
            (2, &home, Change::BlockClosed),
            (3, &away, Change::Returned),
            (4, &away, Change::BlockClosed),
            (5, &home, Change::Returned),
        ];
        check(moved, true, &[]);
        // Moved, hidden or closed after it.
        for change in [Change::Hidden, Change::BlockClosed, Change::Returned] {
            let later = vec![(6, &home, change.clone())];
            check(later, false, &[change]);
        }
        // Its program ended, seen by the read or not, and then it closed.
        for at in [3, 6] {
            let ended = vec![(at, &away, exit()), (7, &home, Change::BlockClosed)];
            check(ended, true, &[exit(), Change::BlockClosed]);
        }
        // Events up to the read are still on their way.
        link.items.clear();
        link.taken = 4;
        assert!(!link.stays(&read(true)));
        // One that found nothing leaves a close to be told.
        let (seq, tab) = (2, home.clone());
        let change = Change::BlockClosed;
        link.items.push_back(Item { seq, tab, change });
        link.adopt(read(false));
        assert_eq!(link.items.len(), 1);
    }

    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn a_read_with_no_time_left_does_not_hold_up_the_next() {
        let server = support::Server::start();
        let mut link = Link::connect(&server.socket, &[]).unwrap();
        let launch = Launch {
            program: "/bin/sleep".into(),
            args: vec!["60".into()],
            cwd: "/tmp".into(),
            env: BTreeMap::new(),
            env_remove: Default::default(),
            key: "test".into(),
        };
        let opened = open(
            link.driver(),
            &Target::Group {
                group: "tests".into(),
                label: None,
            },
            &launch,
        )
        .unwrap();
        let clock = crate::clock::SystemClock;
        let mut read = |purpose, deadline| {
            let mut view = View {
                link: Some(&mut link),
                tab: opened.tab.clone(),
                purpose,
                only_to: None,
                clock: &clock,
            };
            view.read(deadline)
        };
        for _ in 0..20 {
            assert!(read(Purpose::Look, clock.awake_ms()).is_none());
            let answer = read(Purpose::Retry, clock.awake_ms() + 5000);
            assert!(matches!(answer, Some(TabRead::Found { .. })));
        }
    }
}
