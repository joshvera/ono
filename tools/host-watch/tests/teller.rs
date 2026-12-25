//! When the teller asks ono-worker, and when it takes itself for cut off. What it sends is in specs/host-watch.spock.

use host_watch::book::{Book, PROMPTS_PER_HOUR};
use host_watch::notice::Facts;
use host_watch::ono::{Ono, Receipt, Trouble};
use host_watch::record::Backlog;
use host_watch::rule::{Rule, Sign};
use host_watch::teller::{Store, TRY_EVERY, Teller};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const START: u64 = 1_800_000_000;

/// An ono-worker that is there or is not, and counts how often it is asked who the orchestrator is.
#[derive(Clone, Default)]
struct MadeUp {
    is_broken: Arc<AtomicBool>,
    lookups: Arc<AtomicU32>,
}

impl Ono for MadeUp {
    fn orchestrator(&self) -> Result<Option<String>, Trouble> {
        self.lookups.fetch_add(1, Ordering::Relaxed);
        if self.is_broken.load(Ordering::Relaxed) {
            return Err(Trouble::Status(503));
        }
        Ok(Some("agent-1".to_owned()))
    }
    fn prompt(&self, _: &str, _: &str, _: &str) -> Result<Receipt, Trouble> {
        Ok(Receipt::Delivered)
    }
}

struct Run {
    folder: PathBuf,
    ono: MadeUp,
    book: Arc<Mutex<Book>>,
    is_cut_off: Arc<AtomicBool>,
    teller: Teller<MadeUp>,
    second: u64,
}

impl Run {
    fn new(name: &str) -> Run {
        let folder =
            std::env::temp_dir().join(format!("host-watch-teller-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (store, mut book) = Store::open(folder.join("state.json"));
        book.set_told(&[Rule::DiskLow]);
        let (ono, book) = (MadeUp::default(), Arc::new(Mutex::new(book)));
        let is_cut_off = Arc::new(AtomicBool::new(false));
        let teller = Teller {
            book: Arc::clone(&book),
            store,
            ono: ono.clone(),
            facts: Arc::new(Mutex::new(Facts::default())),
            record: Arc::new(Backlog::new(100_000)),
            roots: vec![],
            is_cut_off: Arc::clone(&is_cut_off),
            try_every: TRY_EVERY,
            next_try: Duration::ZERO,
            failures: 0,
            trouble: None,
            is_unsaved: false,
        };
        Run {
            folder,
            ono,
            book,
            is_cut_off,
            teller,
            second: 0,
        }
    }

    fn look(&self, sign: Sign) {
        let mut book = self.book.lock().unwrap();
        book.look(Rule::DiskLow, sign, START + self.second);
    }

    fn pass(&mut self, seconds: u64) {
        for _ in 0..seconds {
            let awake = Duration::from_secs(self.second);
            self.teller.step(START + self.second, awake);
            self.second += 1;
        }
    }

    fn lookups(&self) -> u32 {
        self.ono.lookups.load(Ordering::Relaxed)
    }

    fn is_cut_off(&self) -> bool {
        self.is_cut_off.load(Ordering::Relaxed)
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn it_is_cut_off_after_three_failures_in_a_row_and_not_after_one() {
    let mut run = Run::new("cut-off");
    let breaks = |run: &Run, is_broken| run.ono.is_broken.store(is_broken, Ordering::Relaxed);
    breaks(&run, true);
    run.look(Sign::Begins);
    // It tries at 0, 30 and 60 seconds.
    run.pass(60);
    assert_eq!((run.lookups(), run.is_cut_off()), (2, false));
    run.pass(1);
    assert_eq!((run.lookups(), run.is_cut_off()), (3, true));
    breaks(&run, false);
    run.pass(30);
    assert!(!run.is_cut_off());
    // What came before does not count any more.
    breaks(&run, true);
    run.look(Sign::Ends);
    run.pass(31);
    assert_eq!((run.lookups(), run.is_cut_off()), (6, false));
}

#[test]
fn while_the_hour_is_full_nobody_is_asked() {
    let mut run = Run::new("full");
    for _ in 0..PROMPTS_PER_HOUR / 2 {
        run.look(Sign::Begins);
        run.pass(2);
        run.look(Sign::Ends);
        run.pass(2);
    }
    let asked = run.lookups();
    assert_eq!(asked as usize, PROMPTS_PER_HOUR);
    run.look(Sign::Begins);
    run.pass(3_500);
    assert_eq!(run.lookups(), asked);
    assert!(!run.is_cut_off());
    run.pass(130);
    assert_eq!(run.lookups(), asked + 1, "in the next hour it is told");
}
