//! A transaction replaces one session image (outbox and checkpoint together).
//! Only the directory lock owner writes. A failed publish poisons that owner:
//! after a rename followed by a failed sync only reopening can resolve the commit.
use crate::delivery::{Place, Session};
use ono_harnesses::event::*;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub struct Log {
    directory: File,
    path: PathBuf,
    sessions: BTreeMap<String, Session>,
    poisoned: bool,
    reports: Vec<HostReport>,
}

impl Log {
    /// Use an existing private directory on a local filesystem.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().canonicalize()?;
        let directory = File::open(&path)?;
        directory.try_lock().map_err(io::Error::from)?;
        let mut log = Self {
            directory,
            path,
            sessions: BTreeMap::new(),
            poisoned: false,
            reports: vec![],
        };
        for entry in fs::read_dir(&log.path)? {
            let file = entry?.path();
            if file.extension().is_some_and(|x| x == "session") {
                let state: Session = serde_json::from_reader(File::open(&file)?)?;
                if file != log.file(state.id())? {
                    return Err(io::Error::other("misplaced checkpoint"));
                }
                log.sessions.insert(state.id().to_owned(), state);
            }
        }
        for id in log.sessions.keys().cloned().collect::<Vec<_>>() {
            if !log.session(&id)?.ended() {
                log.update(&id, |s| s.disconnect())?;
            }
        }
        log.reports.clear();
        Ok(log)
    }
    fn file(&self, id: &str) -> io::Result<PathBuf> {
        if id.is_empty() || id.contains(['/', '\0']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid session id",
            ));
        }
        // Rex session IDs are opaque. Preserve byte identity on case-folding
        // and Unicode-normalizing filesystems as well as on Linux.
        let name: String = id.bytes().map(|b| format!("{b:02x}")).collect();
        Ok(self.path.join(format!("{name}.session")))
    }
    pub fn register(&mut self, id: &str, harness: Harness, boot: &str) -> io::Result<()> {
        if self.sessions.contains_key(id) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.publish(Session::new(id, harness, boot))
    }
    /// The first commit of a session whose tab has just opened.
    pub fn place(
        &mut self,
        id: &str,
        harness: Harness,
        boot: &str,
        place: Place,
    ) -> io::Result<()> {
        if self.sessions.contains_key(id) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.publish(Session::new(id, harness, boot).placed(place))
    }
    /// Keep the session until it has ended and the worker has all its events.
    pub fn erase(&mut self, id: &str) -> io::Result<()> {
        self.update(id, |s| {
            s.erase();
            Ok(())
        })?;
        self.sweep(id)
    }
    fn sweep(&mut self, id: &str) -> io::Result<()> {
        if self.session(id)?.erasable() {
            fs::remove_file(self.file(id)?)?;
            self.directory.sync_all()?;
            self.sessions.remove(id);
        }
        Ok(())
    }
    fn publish(&mut self, state: Session) -> io::Result<()> {
        if self.poisoned {
            return Err(io::Error::other("reopen log after sync failure"));
        }
        let file = self.file(state.id())?;
        self.poisoned = true;
        replace(&self.directory, &file, &serde_json::to_vec(&state)?)?;
        self.poisoned = false;
        if let Some(old) = self.sessions.get(state.id()) {
            self.reports.extend(state.changes_since(old));
        }
        self.sessions.insert(state.id().to_owned(), state);
        Ok(())
    }
    pub(crate) fn update<T>(
        &mut self,
        id: &str,
        f: impl FnOnce(&mut Session) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut state = self.session(id)?.clone();
        let result = f(&mut state)?;
        self.publish(state)?;
        Ok(result)
    }
    pub fn session(&self, id: &str) -> io::Result<&Session> {
        if self.poisoned {
            return Err(io::Error::other("reopen log after sync failure"));
        }
        self.sessions.get(id).ok_or(io::ErrorKind::NotFound.into())
    }
    pub fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.sessions.values()
    }
    /// Deliver from the head. Duplicate and out-of-order acks consume nothing.
    pub fn acknowledge(&mut self, id: &str, event: &str) -> io::Result<bool> {
        let taken = self.update(id, |s| Ok(s.ack(event)))?;
        self.sweep(id)?;
        Ok(taken)
    }
    pub fn drain_reports(&mut self) -> Vec<HostReport> {
        std::mem::take(&mut self.reports)
    }
    /// Worker reconnection replaces all live hold deltas, even with an empty list.
    pub fn replay(&mut self, host: String) -> Vec<HostReport> {
        self.reports.clear();
        let mut reports = vec![HostReport::TabHolds {
            host,
            holds: self.sessions().flat_map(Session::holds).collect(),
        }];
        reports.extend(self.sessions().flat_map(Session::links));
        reports
    }
    pub fn unresolved(&self) -> impl Iterator<Item = &Unresolved> {
        self.sessions().flat_map(Session::unresolved)
    }
}

/// Replaces a file in one step. The directory's lock holder is the only writer.
/// After an error only reading the file again tells which version it holds.
pub(crate) fn replace(directory: &File, file: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = file.with_extension("pending");
    match fs::remove_file(&temp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    writer.write_all(bytes)?;
    writer.sync_all()?;
    fs::rename(temp, file)?;
    directory.sync_all()
}
