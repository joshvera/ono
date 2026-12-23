//! One live connection to Rex, and the view of a tab that a delivery works with.
//!
//! Reads and events share a connection, because only its `seq` tells what a read
//! includes. Keys go over a second one, so that a slow reply to a key does not
//! hold up the read with which a hook confirms the prompt.
use crate::delivery::{Clock, Tab};
use ono_rex::{Change, Launch, MuxDriver, MuxEvent, RexDriver, Snapshot, TabId, TabRead};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::Path,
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
    /// Returns once there is something to pop, or after `wait`.
    pub fn wait(&self, wait: Duration) {
        let events = lock(&self.events);
        let _ = self
            .arrived
            .wait_timeout_while(events, wait, |events| events.is_empty());
    }
}

type Job = Box<dyn FnOnce(&RexDriver) + Send>;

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
                job(&driver);
                *lock(&done.0) = false;
                done.1.notify_all();
            }
        });
        Self { jobs, busy }
    }
    fn idle(&self) -> bool {
        !*lock(&self.busy.0)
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
                // Nobody listens any more after a timeout.
                let _ = reply.send(f(driver));
            }))
            .ok()?;
        answer
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()
    }
}

struct Item {
    seq: u64,
    tab: TabId,
    change: Change,
}

pub struct Link {
    driver: Arc<RexDriver>,
    reads: Lane,
    keys: Lane,
    queue: Arc<Queue>,
    closed: Arc<AtomicBool>,
    /// Changes taken off the queue and not handled yet.
    items: VecDeque<Item>,
    /// The last event taken off the queue.
    taken: u64,
    /// What a read after a gap already included. Older events only repeat it.
    included: BTreeMap<TabId, u64>,
    /// Up to here, `Returned` only tells of onod's own opening of the tab.
    opened: BTreeMap<TabId, u64>,
    broken: Option<io::Error>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

impl Link {
    pub fn connect(socket: &Path, tabs: &[TabId]) -> io::Result<Self> {
        let queue = Arc::new(Queue::default());
        let closed = Arc::new(AtomicBool::new(false));
        let subscribe = |keep: bool| -> io::Result<Arc<RexDriver>> {
            let driver = RexDriver::new(socket).with_known_tabs(tabs.iter().cloned());
            let events = driver.events()?;
            let (queue, closed) = (Arc::clone(&queue), Arc::clone(&closed));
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
        // Its events are the same ones. They have to be read all the same.
        let input = subscribe(false)?;
        Ok(Self {
            reads: Lane::new(Arc::clone(&driver)),
            keys: Lane::new(input),
            driver,
            queue,
            closed,
            items: VecDeque::new(),
            taken: 0,
            included: BTreeMap::new(),
            opened: BTreeMap::new(),
            broken: None,
        })
    }

    pub fn queue(&self) -> Arc<Queue> {
        Arc::clone(&self.queue)
    }

    pub fn broken(&mut self) -> Option<io::Error> {
        self.broken.take()
    }

    /// Everything up to here has been handled for every tab.
    fn processed(&self) -> u64 {
        self.items.front().map_or(self.taken, |item| item.seq - 1)
    }

    /// Moves one event from the queue to the items.
    fn take(&mut self, wait: Duration) -> bool {
        if self.broken.is_some() {
            return false;
        }
        match self.queue.pop(wait) {
            Some(Ok(event)) => {
                self.taken = event.seq;
                for (tab, change) in event.changes {
                    let own = matches!(change, Change::Returned)
                        && self.opened.get(&tab).is_some_and(|at| event.seq <= *at);
                    if !own {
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

    /// The next change, and whether a read after a gap already included it.
    pub fn next(&mut self) -> Option<(TabId, Change, bool)> {
        while self.items.is_empty() {
            if !self.take(Duration::ZERO) {
                return None;
            }
        }
        let item = self.items.pop_front()?;
        let held = self
            .included
            .get(&item.tab)
            .is_some_and(|at| item.seq <= *at);
        Some((item.tab, item.change, held))
    }

    /// Whether every event that the last read after a gap included has been handled.
    pub fn caught_up(&self, tab: &TabId) -> bool {
        self.included
            .get(tab)
            .is_none_or(|at| self.processed() >= *at)
    }

    pub fn snapshot(&self) -> io::Result<Snapshot> {
        // It fails if a tab closes while it runs.
        let mut result = self.driver.reconcile();
        for _ in 0..2 {
            if result.is_ok() {
                break;
            }
            result = self.driver.reconcile();
        }
        result
    }

    /// Opens a tab and reads it, so that the events of its opening are known.
    pub fn open(&mut self, place: Target<'_>, launch: &Launch) -> io::Result<TabId> {
        let tab = match place {
            Target::Group(group) => self.driver.open(group, launch)?,
            Target::Beside(tab) => self.driver.split(tab, launch)?,
        };
        // Without this read the opening looks like an Undo.
        if let Ok(TabRead::Found { seq, .. } | TabRead::NotFound { seq }) =
            self.driver.program_status_records(&tab)
        {
            self.opened.insert(tab.clone(), seq);
        }
        Ok(tab)
    }

    pub fn focus(&self, tab: &TabId) -> io::Result<()> {
        self.driver.focus(tab)
    }

    pub fn close(&self, tab: &TabId) -> io::Result<()> {
        self.driver.close(tab)
    }
}

pub enum Target<'a> {
    Group(&'a str),
    Beside(&'a TabId),
}

/// What a read is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Something is typed next, so a key still on its way rules it out.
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
        let link = self.link.as_deref_mut()?;
        if self.purpose == Purpose::Type && !link.keys.idle() {
            return None;
        }
        // With a hung Rex, only a hook is worth the wait. The others come back.
        if self.purpose != Purpose::Look && !link.reads.idle() {
            return None;
        }
        let tab = self.tab.clone();
        let read = link
            .reads
            .call(wait, move |driver| driver.program_status_records(&tab))?
            .ok()?;
        if self.purpose == Purpose::Recover
            && let TabRead::Found { seq, .. } = &read
        {
            link.included.insert(self.tab.clone(), *seq);
        }
        Some(read)
    }
    fn pending(&mut self, deadline_ms: u64) -> Option<Change> {
        loop {
            let wait = self.left(deadline_ms);
            let link = self.link.as_deref_mut()?;
            // Other tabs' changes stay where they are, in order.
            if let Some(at) = link.items.iter().position(|item| item.tab == self.tab) {
                return link.items.remove(at).map(|item| item.change);
            }
            if wait.is_zero() || !link.take(wait) {
                return None;
            }
        }
    }
    fn processed_seq(&self) -> u64 {
        self.link.as_ref().map_or(0, |link| link.processed())
    }
    /// Waits for the reply so that Enter keeps its distance from the text. What
    /// the reply says does not matter.
    fn paste(&mut self, text: &str) {
        let text = text.to_owned();
        self.key(KEY_WAIT, move |driver, tab| driver.paste(tab, &text));
    }
    /// Does not wait: the hook can arrive before the reply.
    fn enter(&mut self) {
        self.key(Duration::ZERO, |driver, tab| driver.enter(tab));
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
mod support;

#[cfg(test)]
mod tests {
    use super::*;

    /// Read as an Undo, it would make the harness's first `idle` look like the
    /// end of a turn that onod missed, and hold the tab.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
    fn opening_a_tab_does_not_look_like_an_undo() {
        let server = support::Server::start();
        let mut link = Link::connect(&server.socket, &[]).unwrap();
        let launch = Launch {
            program: "/bin/sleep".into(),
            args: vec!["60".into()],
            cwd: "/tmp".into(),
            env: BTreeMap::new(),
        };
        let first = link.open(Target::Group("tests"), &launch).unwrap();
        let second = link.open(Target::Beside(&first), &launch).unwrap();
        let read = link.snapshot().unwrap().seq;
        let deadline = Instant::now() + Duration::from_secs(5);
        while link.processed() < read {
            assert!(Instant::now() < deadline, "the events never arrived");
            if let Some((tab, change, _)) = link.next() {
                let ours = tab == first || tab == second;
                assert!(!ours || !matches!(change, Change::Returned), "{tab:?}");
            } else {
                link.queue().wait(Duration::from_millis(20));
            }
        }
    }
}
