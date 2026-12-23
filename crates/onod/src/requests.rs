//! Answers to the worker's host commands, kept so that a repeated request gets
//! the stored one instead of a second tab.
//!
//! They outlive their session. The worker repeats an `erase` when the session has
//! ended, which can be after onod has already forgotten it.
use crate::log::{Log, replace};
use ono_harnesses::event::HostResult;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Request {
    session: String,
    /// None while the tab opens. Only an open is written down before it is done.
    result: Option<HostResult>,
}

pub struct Requests {
    directory: File,
    file: PathBuf,
    known: BTreeMap<String, Request>,
}

impl Requests {
    /// Open the log first: its lock makes this the only writer.
    pub fn open(state: &Path, log: &Log) -> io::Result<Self> {
        let file = state.join("requests.json");
        let known: BTreeMap<String, Request> = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e),
        };
        let mut requests = Self {
            directory: File::open(state)?,
            file,
            known,
        };
        // onod stopped while it opened these. A session is stored right after its tab
        // opens. Without one, a tab may have opened, but nothing would follow it.
        let interrupted: Vec<_> = requests
            .known
            .iter()
            .filter(|(_, r)| r.result.is_none())
            .map(|(id, r)| (id.clone(), r.session.clone()))
            .collect();
        for (request, session) in interrupted {
            let result = match log.session(&session) {
                Ok(_) => HostResult::Ok,
                Err(_) => HostResult::Failed {
                    reason: "onod stopped while it opened the tab".into(),
                },
            };
            requests.finish(&request, &session, &result)?;
        }
        Ok(requests)
    }

    /// The stored answer, with the session that the first request named.
    pub fn answer(&self, request: &str) -> Option<(String, HostResult)> {
        let known = self.known.get(request)?;
        Some((known.session.clone(), known.result.clone()?))
    }

    /// Writes an open down before anything happens for it.
    pub fn start(&mut self, request: &str, session: &str) -> io::Result<()> {
        self.store(request, session, None)
    }

    pub fn finish(&mut self, request: &str, session: &str, result: &HostResult) -> io::Result<()> {
        self.store(request, session, Some(result.clone()))
    }

    fn store(&mut self, id: &str, session: &str, result: Option<HostResult>) -> io::Result<()> {
        let session = session.to_owned();
        self.known.insert(id.into(), Request { session, result });
        replace(
            &self.directory,
            &self.file,
            &serde_json::to_vec(&self.known)?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ono_harnesses::event::Harness;

    #[test]
    fn an_interrupted_open_succeeded_if_its_session_was_stored() {
        let state = std::env::temp_dir().join(format!("onod-requests-{}", std::process::id()));
        let sessions = state.join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        let mut log = Log::open(&sessions).unwrap();
        let mut requests = Requests::open(&state, &log).unwrap();
        requests.start("stored", "s").unwrap();
        requests.start("lost", "t").unwrap();
        assert_eq!(requests.answer("stored"), None);
        log.register("s", Harness::Pi, "boot").unwrap();

        for _ in 0..2 {
            let requests = Requests::open(&state, &log).unwrap();
            assert_eq!(
                requests.answer("stored"),
                Some(("s".into(), HostResult::Ok))
            );
            let lost = requests.answer("lost");
            assert!(
                matches!(lost, Some((_, HostResult::Failed { .. }))),
                "{lost:?}"
            );
        }
        fs::remove_dir_all(state).unwrap();
    }
}
