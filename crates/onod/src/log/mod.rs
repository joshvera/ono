//! A transaction replaces one session image (outbox and checkpoint together).
//! Only the directory lock owner writes. A failed publish poisons that owner:
//! after a rename followed by a failed sync only reopening can resolve the commit.
use crate::{
    delivery::{Note, Place, Session},
    names::Names,
};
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
    notes: Vec<Note>,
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
            notes: vec![],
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
                log.update(&id, Session::restarted)?;
            }
        }
        log.reports.clear();
        Ok(log)
    }
    /// Lets another process open the log. Nothing can be written here any more.
    pub(crate) fn close(&mut self) -> io::Result<()> {
        self.poisoned = true;
        self.directory.unlock()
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
        names: Names,
    ) -> io::Result<()> {
        if self.sessions.contains_key(id) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.publish(Session::new(id, harness, boot).placed(place, names))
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
            self.forget(id)?;
        }
        Ok(())
    }
    /// Removes the session, whatever it still has to say.
    pub(crate) fn forget(&mut self, id: &str) -> io::Result<()> {
        fs::remove_file(self.file(id)?)?;
        self.directory.sync_all()?;
        self.sessions.remove(id);
        Ok(())
    }
    /// Those that the worker has.
    fn managed(&self) -> impl Iterator<Item = &Session> {
        self.sessions().filter(|s| s.is_managed())
    }
    fn publish(&mut self, mut state: Session) -> io::Result<()> {
        if self.poisoned {
            return Err(io::Error::other("reopen log after sync failure"));
        }
        let file = self.file(state.id())?;
        self.poisoned = true;
        replace(&self.directory, &file, &serde_json::to_vec(&state)?)?;
        self.poisoned = false;
        self.notes.append(&mut state.notes);
        let renames = state.take_renames();
        if let Some(old) = self.sessions.get(state.id()) {
            // At an adoption there is no before. The connection tells of the holds then.
            if state.is_managed() && old.is_managed() {
                self.reports.extend(state.changes_since(old));
                self.reports.extend(renames);
            }
        }
        // Nobody waits for an answer about an agent that the worker does not have.
        let answers = std::mem::take(&mut state.answers);
        if state.is_managed() {
            self.reports.extend(answers);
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
    /// Changes only what a restart may forget, without a write.
    pub(crate) fn remember(&mut self, id: &str, f: impl FnOnce(&mut Session)) -> io::Result<()> {
        self.session(id)?;
        self.sessions.get_mut(id).map(f);
        Ok(())
    }
    /// Takes in something about the tab's name. Most of it changes nothing in the file.
    pub fn names<T>(&mut self, id: &str, f: impl FnOnce(&mut Names) -> T) -> io::Result<T> {
        let mut state = self.session(id)?.clone();
        let old = state.names_mut().stored().clone();
        let result = f(state.names_mut());
        if *state.names_mut().stored() != old {
            self.publish(state)?;
        } else {
            self.sessions.insert(id.into(), state);
        }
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
    pub(crate) fn note(&mut self, notes: Vec<Note>) {
        self.notes.extend(notes);
    }
    /// Nothing was pasted after all, so the attempt starts over.
    pub(crate) fn forget_notes_of(&mut self, attempt: &Unresolved) {
        self.notes
            .retain(|n| !matches!(n, Note::Abandoned { key, .. } if key == attempt));
    }
    /// What onod's own log has to say about deliveries since the last call.
    pub fn drain_notes(&mut self) -> Vec<Note> {
        std::mem::take(&mut self.notes)
    }
    /// Worker reconnection replaces all live hold deltas, even with an empty list.
    pub fn replay(&mut self, host: String) -> Vec<HostReport> {
        self.reports.clear();
        let mut reports = vec![HostReport::TabHolds {
            host,
            holds: self.managed().flat_map(Session::holds).collect(),
        }];
        reports.extend(self.managed().flat_map(Session::links));
        reports
    }
    /// Replaces every refusal that the worker has from this host, even with an empty list.
    pub fn refusals(&self, host: String) -> HostReport {
        let refused = self.managed().filter(|s| s.is_refused());
        HostReport::ComposerRefusals {
            host,
            sessions: refused.map(|s| s.id().to_owned()).collect(),
        }
    }
    pub fn unresolved(&self) -> impl Iterator<Item = &Unresolved> {
        self.managed().flat_map(Session::unresolved)
    }
    pub fn taken_late(&self) -> impl Iterator<Item = &Unresolved> {
        self.managed().flat_map(Session::taken_late)
    }
}

impl Drop for Log {
    /// Closing the file is not enough while a child process that is just being
    /// started still has a copy of it.
    fn drop(&mut self) {
        let _ = self.close();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_ends_with_the_log_even_if_a_child_process_has_a_copy() {
        let dir = std::env::temp_dir().join(format!("onod-lock-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let log = Log::open(&dir).unwrap();
        // What a child holds between its fork and its exec.
        let copy = log.directory.try_clone().unwrap();
        assert!(Log::open(&dir).is_err());
        drop(log);
        assert!(Log::open(&dir).is_ok());
        drop(copy);
        fs::remove_dir_all(dir).unwrap();
    }
}
