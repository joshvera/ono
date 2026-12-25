//! Brings the news to the orchestrator. See specs/host-watch.spock.

use crate::book::{Book, Moment, News, Next, PROMPTS_PER_HOUR};
use crate::lock;
use crate::notice::Facts;
use crate::ono::{Ono, Receipt};
use crate::record::Backlog;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// After a try that failed, and while the role is vacant or the hour is full.
pub const TRY_EVERY: Duration = Duration::from_secs(30);
/// In a row. One can be a short trouble of the network, and is nothing to show to a person.
const CUT_OFF_AFTER: u32 = 3;

/// The book on disk.
pub struct Store {
    path: PathBuf,
    saved: Option<Book>,
}

#[derive(Deserialize, Serialize)]
struct Saved<B> {
    version: u32,
    book: B,
}

impl Store {
    /// A file that cannot be read is set aside: to be silent from then on is worse than to tell something again.
    pub fn open(path: PathBuf) -> (Store, Book) {
        let found = match fs::read(&path) {
            Ok(source) => serde_json::from_slice::<Saved<Book>>(&source).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return (Store { path, saved: None }, Book::default());
            }
            Err(error) => Err(error),
        };
        match found {
            Ok(Saved { version: 1, book }) => (
                Store {
                    path,
                    saved: Some(book.clone()),
                },
                book,
            ),
            other => {
                let why = other.err().map_or_else(
                    || "of another version".to_owned(),
                    |error| error.to_string(),
                );
                eprintln!("host-watch: {} is set aside: {why}", path.display());
                let _ = fs::rename(&path, path.with_extension("json.unreadable"));
                (Store { path, saved: None }, Book::default())
            }
        }
    }

    /// Whole or not at all.
    pub fn save(&mut self, book: &Book) -> io::Result<()> {
        if self.saved.as_ref() == Some(book) {
            return Ok(());
        }
        let new = self.path.with_extension("json.new");
        write_through(&new, &serde_json::to_vec(&Saved { version: 1, book })?)?;
        fs::rename(&new, &self.path)?;
        self.saved = Some(book.clone());
        Ok(())
    }
}

fn write_through(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Takes the next news, and saves that before anything is sent. If it cannot be saved, for example because the disk is
/// full, the news goes out all the same, and the next step says so. Only a crash right then can lead to a second prompt.
pub fn take(book: &Mutex<Book>, store: &mut Store, now: Moment, per_hour: usize) -> Next {
    let (next, copy) = {
        let mut book = lock(book);
        (book.take(now, per_hour), book.clone())
    };
    if matches!(next, Next::Tell(_)) {
        let _ = store.save(&copy);
    }
    next
}

/// An answer that did not come changes nothing: the same news goes out again, with the same request ID.
pub fn conclude(book: &Mutex<Book>, news: &News, is_taken: bool) {
    if is_taken {
        lock(book).settle(news);
    }
}

/// A line of the record.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Line<'a> {
    at: Moment,
    event: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt: Option<Receipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
}

pub struct Teller<O> {
    pub book: Arc<Mutex<Book>>,
    pub store: Store,
    pub ono: O,
    pub facts: Arc<Mutex<Facts>>,
    pub record: Arc<Backlog>,
    pub roots: Vec<PathBuf>,
    /// Whether the last few tries failed, for the notifications of macOS.
    pub is_cut_off: Arc<AtomicBool>,
    pub try_every: Duration,
    pub next_try: Duration,
    /// In a row.
    pub failures: u32,
    /// So that an hour without ono is one line.
    pub trouble: Option<String>,
    /// The same for a state that cannot be saved.
    pub is_unsaved: bool,
}

impl<O: Ono> Teller<O> {
    /// `awake` is on a clock that stands still while the Mac sleeps.
    pub fn step(&mut self, now: Moment, awake: Duration) {
        let silent = lock(&self.book).take_silent();
        for news in silent {
            let text = self.text(&news);
            self.write("would-tell", Some(&news), None, Some(&text));
        }
        let mut book = lock(&self.book).clone();
        let saved = self.store.save(&book);
        match saved {
            Ok(()) => self.is_unsaved = false,
            Err(error) if !self.is_unsaved => {
                self.is_unsaved = true;
                self.say(&format!("the state cannot be saved: {error}"));
            }
            Err(_) => {}
        }
        if awake < self.next_try {
            return;
        }
        // Only the copy, so that ono-worker is not asked in vain.
        let result = match book.take(now, PROMPTS_PER_HOUR) {
            Next::Nothing => return,
            Next::Capped => Ok(self.is_capped()),
            Next::Tell(_) => self.tell(now),
        };
        self.failures = if result.is_err() {
            self.failures + 1
        } else {
            0
        };
        let is_cut_off = self.failures >= CUT_OFF_AFTER;
        self.is_cut_off.store(is_cut_off, Ordering::Relaxed);
        self.next_try = awake + self.try_every;
        match result {
            Ok(true) => {
                self.next_try = Duration::ZERO;
                self.trouble = None;
            }
            Ok(false) => {}
            Err(why) => self.is_troubled(why),
        }
    }

    fn is_capped(&mut self) -> bool {
        self.is_troubled(format!(
            "{PROMPTS_PER_HOUR} prompts were sent in the last hour"
        ));
        false
    }

    /// False if there is nobody to tell, or no more prompt for this hour.
    fn tell(&mut self, now: Moment) -> Result<bool, String> {
        // First, because it can take a while, and the news is to be of now.
        let Some(agent) = self
            .ono
            .orchestrator()
            .map_err(|trouble| trouble.to_string())?
        else {
            self.is_troubled("the project has no orchestrator".to_owned());
            return Ok(false);
        };
        let news = match take(&self.book, &mut self.store, now, PROMPTS_PER_HOUR) {
            Next::Tell(news) => news,
            Next::Nothing => return Ok(true),
            Next::Capped => return Ok(self.is_capped()),
        };
        let text = self.text(&news);
        let result = self.ono.prompt(&agent, &news.request_id(), &text);
        conclude(&self.book, &news, result.is_ok());
        let receipt = result.map_err(|trouble| trouble.to_string())?;
        self.write("told", Some(&news), Some(receipt), Some(&text));
        Ok(true)
    }

    fn text(&self, news: &News) -> String {
        let facts = lock(&self.facts).clone();
        facts.text(news, &self.roots)
    }

    fn is_troubled(&mut self, why: String) {
        if self.trouble.as_ref() != Some(&why) {
            self.say(&why);
        }
        self.trouble = Some(why);
    }

    fn say(&self, why: &str) {
        eprintln!("host-watch: {why}");
        self.write("trouble", None, None, Some(why));
    }

    fn write(
        &self,
        event: &str,
        news: Option<&News>,
        receipt: Option<Receipt>,
        text: Option<&str>,
    ) {
        let at = lock(&self.facts).now;
        self.record.add(&Line {
            at,
            event,
            request_id: news.map(News::request_id),
            receipt,
            text,
        });
    }
}
