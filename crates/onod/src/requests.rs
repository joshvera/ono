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
    /// None while the command runs.
    result: Option<HostResult>,
}

pub struct Requests {
    directory: File,
    file: PathBuf,
    known: BTreeMap<String, Request>,
}

pub enum Start {
    New,
    Answered { session: String, result: HostResult },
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
        // onod stopped while these ran. A session is stored right after its tab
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
            requests.finish(&request, &result)?;
        }
        Ok(requests)
    }

    /// Writes the request down before anything happens for it.
    pub fn start(&mut self, request: &str, session: &str) -> io::Result<Start> {
        if let Some(Request {
            session,
            result: Some(result),
        }) = self.known.get(request)
        {
            return Ok(Start::Answered {
                session: session.clone(),
                result: result.clone(),
            });
        }
        self.store(
            request,
            Request {
                session: session.into(),
                result: None,
            },
        )?;
        Ok(Start::New)
    }

    pub fn finish(&mut self, request: &str, result: &HostResult) -> io::Result<()> {
        let mut known = self
            .known
            .get(request)
            .cloned()
            .ok_or(io::ErrorKind::NotFound)?;
        known.result = Some(result.clone());
        self.store(request, known)
    }

    fn store(&mut self, id: &str, request: Request) -> io::Result<()> {
        self.known.insert(id.into(), request);
        replace(
            &self.directory,
            &self.file,
            &serde_json::to_vec(&self.known)?,
        )
    }
}
