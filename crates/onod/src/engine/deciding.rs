//! `ono settle` for a prompt that nobody could confirm. The worker has these prompts, so onod
//! only passes on what is asked and answered. Nothing is kept for another connection: the
//! approval is still there when the person asks again.
use super::*;
use crate::{
    decision::{Decision, Undecided},
    ipc::Holder,
};
use serde::Deserialize;

/// What onod asks the worker for `ono`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Question {
    Prompts { session: String },
    Decide(Decision),
    Restart { session: String, apply: bool },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Told {
    Prompts(Vec<Undecided>),
    Settled,
    Restart(Restarted),
}

/// What the worker says of a restart.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Restarted {
    /// The session that resumes the conversation, once there is one.
    #[serde(default)]
    pub successor: Option<String>,
    pub role: Holder,
    /// Why it is not done, or cannot be.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug)]
struct Posed {
    question: Question,
    is_sent: bool,
    told: Option<Result<Told, String>>,
}

#[derive(Debug, Default)]
pub(super) struct Questions {
    /// The worker of this connection has said that it knows them. An older one would close
    /// the connection.
    is_known: bool,
    /// The same for restarts.
    takes_restarts: bool,
    posed: BTreeMap<String, Posed>,
}

impl Engine {
    /// The worker's `hello`.
    pub(crate) fn worker_takes_decisions(&mut self, does: bool) {
        self.questions.is_known = does;
    }

    pub(crate) fn worker_takes_restarts(&mut self, does: bool) {
        self.questions.takes_restarts = does;
    }

    /// The only way to a `Question::Decide`. None if no administrator has approved it.
    pub(crate) fn approved(&self, settle: &Settle) -> Option<Question> {
        let approved = self.settings.decisions.approved(settle);
        approved.map(Question::Decide)
    }

    /// Returns the request, to ask for the answer with.
    pub(crate) fn pose(&mut self, question: Question) -> io::Result<Result<String, String>> {
        if !self.has_connection() {
            let refusal = "onod is not connected to a worker, see `ono daemon status`";
            return Ok(Err(refusal.into()));
        }
        if matches!(question, Question::Restart { .. }) {
            if !self.questions.takes_restarts {
                return Ok(Err("the worker is too old to restart a session".into()));
            }
        } else if !self.questions.is_known {
            let refusal = "the worker is too old to settle a prompt from here: use ono-web";
            return Ok(Err(refusal.into()));
        }
        let request = new_id()?;
        let posed = Posed {
            question,
            is_sent: false,
            told: None,
        };
        self.questions.posed.insert(request.clone(), posed);
        Ok(Ok(request))
    }

    /// What the connection has to pass on. Nothing that another one has failed already.
    pub(crate) fn drain_questions(&mut self) -> Vec<(String, Question)> {
        let posed = self.questions.posed.iter_mut();
        posed
            .filter(|(_, posed)| !posed.is_sent && posed.told.is_none())
            .map(|(request, posed)| {
                posed.is_sent = true;
                (request.clone(), posed.question.clone())
            })
            .collect()
    }

    pub(crate) fn tell(&mut self, request: &str, told: Result<Told, String>) {
        if let Some(posed) = self.questions.posed.get_mut(request) {
            posed.told.get_or_insert(told);
        }
    }

    /// The answer, once there is one.
    pub(crate) fn told(&mut self, request: &str) -> Option<Result<Told, String>> {
        self.questions.posed.get(request)?.told.as_ref()?;
        self.questions.posed.remove(request)?.told
    }

    /// Nobody waits for it any more.
    pub(crate) fn forget_question(&mut self, request: &str) {
        self.questions.posed.remove(request);
    }

    /// The connection is over, and with it whatever had no answer.
    pub(super) fn end_questions(&mut self) {
        self.questions.is_known = false;
        self.questions.takes_restarts = false;
        for posed in self.questions.posed.values_mut() {
            posed.told.get_or_insert_with(|| {
                Err(match posed.question {
                    Question::Prompts { .. } | Question::Restart { .. } => {
                        "the connection to the worker broke"
                    }
                    Question::Decide(_) => {
                        "the connection to the worker broke, so it is not known whether the prompt was settled: run this again"
                    }
                }
                .into())
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::settings;

    #[test]
    fn a_question_that_a_lost_connection_did_not_send_is_not_sent_on_the_next() {
        let state = std::env::temp_dir().join(format!("onod-deciding-{}", std::process::id()));
        std::fs::create_dir(&state).unwrap();
        let mut engine = Engine::open(settings(&state, &state.join("no-rex.sock"))).unwrap();
        engine.worker_begins();
        engine.worker_takes_decisions(true);
        let session = "s".to_owned();
        let request = engine.pose(Question::Prompts { session }).unwrap().unwrap();
        engine.worker_gone();
        assert_eq!(engine.drain_questions(), []);
        assert!(matches!(engine.told(&request), Some(Err(_))));
        drop(engine);
        std::fs::remove_dir_all(state).unwrap();
    }

    /// `Engine::worker` still says that there is one, until the next connection is tried.
    #[test]
    fn a_lost_connection_is_not_called_an_older_worker() {
        let state = std::env::temp_dir().join(format!("onod-deciding-lost-{}", std::process::id()));
        std::fs::create_dir(&state).unwrap();
        let mut engine = Engine::open(settings(&state, &state.join("no-rex.sock"))).unwrap();
        engine.worker = WorkerStatus::Connected {
            worker: "https://ono.example".into(),
            host: "mac".into(),
        };
        engine.worker_begins();
        engine.worker_gone();
        let session = "s".to_owned();
        let refusal = engine.pose(Question::Prompts { session }).unwrap();
        assert!(
            refusal.as_ref().is_err_and(|e| e.contains("not connected")),
            "{refusal:?}"
        );
        drop(engine);
        std::fs::remove_dir_all(state).unwrap();
    }
}
