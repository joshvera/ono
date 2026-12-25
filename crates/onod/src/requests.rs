//! Answers to the worker's host commands, kept so that a repeated request gets
//! the stored one instead of a second tab.
//!
//! They outlive their session. The worker repeats an `erase` when the session has
//! ended, which can be after onod has already forgotten it.
use crate::log::{Log, replace};
use ono_harnesses::event::{Harness, HostResult};
use ono_rex::OpenedAs;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

/// What the session needs to know once its tab is there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub harness: Harness,
    pub cwd: PathBuf,
    pub config_dir: PathBuf,
    pub resumed_from: Option<String>,
    /// What the agent was called then.
    pub label: Option<String>,
    // The rest tells what became of the open if Rex does not answer.
    /// Rex's `idempotency_key`.
    pub key: String,
    pub opened_as: OpenedAs,
    /// When it was sent, on a clock that goes on while the machine sleeps.
    pub sent_ms: u64,
    /// The Rex server that it was sent to.
    pub instance: String,
    /// An effort and no model were asked for. See `Place::effort_only`.
    #[serde(default)]
    pub effort_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    /// Written down before Rex is asked. If the answer is lost, or onod stops,
    /// a tab may be there. `opens` finds out.
    Opening(Plan),
    Answered(HostResult),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Request {
    session: String,
    state: State,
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
        // onod stopped after it had stored the session, which it does once the tab
        // is there.
        let stored: Vec<_> = requests
            .opening()
            .filter(|(_, session)| log.session(session).is_ok())
            .map(|(request, session)| (request.to_owned(), session.to_owned()))
            .collect();
        for (request, session) in stored {
            requests.finish(&request, &session, &HostResult::Ok)?;
        }
        Ok(requests)
    }

    /// The stored answer, with the session that the first request named.
    pub fn answer(&self, request: &str) -> Option<(String, HostResult)> {
        let known = self.known.get(request)?;
        match &known.state {
            State::Opening(_) => None,
            State::Answered(result) => Some((known.session.clone(), result.clone())),
        }
    }

    /// Whether anything has succeeded for this session. If it is unknown all the same, it
    /// was deleted.
    pub fn has_been(&self, session: &str) -> bool {
        let ok = |r: &Request| matches!(r.state, State::Answered(HostResult::Ok));
        self.known.values().any(|r| r.session == session && ok(r))
    }

    /// The opens without an answer, and the session that each is for.
    pub fn opening(&self) -> impl Iterator<Item = (&str, &str)> {
        let known = self.known.iter();
        known.filter_map(|(request, r)| match r.state {
            State::Opening(_) => Some((request.as_str(), r.session.as_str())),
            State::Answered(_) => None,
        })
    }

    pub fn plan(&self, request: &str) -> Option<&Plan> {
        match &self.known.get(request)?.state {
            State::Opening(plan) => Some(plan),
            State::Answered(_) => None,
        }
    }

    /// Writes an open down before anything happens for it.
    pub fn start(&mut self, request: &str, session: &str, plan: Plan) -> io::Result<()> {
        self.store(request, session, State::Opening(plan))
    }

    pub fn finish(&mut self, request: &str, session: &str, result: &HostResult) -> io::Result<()> {
        self.store(request, session, State::Answered(result.clone()))
    }

    fn store(&mut self, id: &str, session: &str, state: State) -> io::Result<()> {
        let session = session.to_owned();
        self.known.insert(id.into(), Request { session, state });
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

    #[test]
    fn an_interrupted_open_has_an_answer_only_if_its_session_was_stored() {
        let state = std::env::temp_dir().join(format!("onod-requests-{}", std::process::id()));
        let sessions = state.join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        let mut log = Log::open(&sessions).unwrap();
        let mut requests = Requests::open(&state, &log).unwrap();
        let plan = Plan {
            harness: Harness::Pi,
            cwd: state.clone(),
            config_dir: state.clone(),
            resumed_from: Some("other".into()),
            label: Some("Fix login".into()),
            key: "key".into(),
            opened_as: OpenedAs::Split,
            sent_ms: 1,
            instance: "rex".into(),
            effort_only: false,
        };
        requests.start("stored", "s", plan.clone()).unwrap();
        requests.start("lost", "t", plan.clone()).unwrap();
        assert_eq!(requests.answer("stored"), None);
        log.register("s", Harness::Pi, "boot").unwrap();

        for _ in 0..2 {
            let requests = Requests::open(&state, &log).unwrap();
            assert_eq!(
                requests.answer("stored"),
                Some(("s".into(), HostResult::Ok))
            );
            assert_eq!(requests.answer("lost"), None);
            assert_eq!(requests.opening().collect::<Vec<_>>(), [("lost", "t")]);
            assert_eq!(requests.plan("lost"), Some(&plan));
        }
        fs::remove_dir_all(state).unwrap();
    }
}
