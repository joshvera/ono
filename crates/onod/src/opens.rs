//! Opens, from the request to an outcome that is stored (RFD 0001, "An open
//! without an answer"). Everything about an open that Rex never answered is
//! decided here, from facts that a `Mux` gives. `drive/open.spock` drives it.
use crate::{
    log::Log,
    placeholder,
    requests::{Plan, Requests},
};
use ono_harnesses::event::HostResult;
use ono_rex::{OpenError, OpenedAs, TabId};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// How long after sending an open its key is trusted. Rex remembers one for about
/// ten minutes and promises nothing.
const TRUST_MS: u64 = 4 * 60 * 1000;
/// Rex hides a closed tab for a minute, in case it is wanted back.
const ABSENCE_MS: u64 = 120_000;
const EXTENSION: &str = "placeholders";

/// What has to be known of Rex. Each call can wait for it. A label is not among
/// the facts, since anyone can change it.
pub trait Mux {
    /// The block that has this key. If none has, a placeholder gets it, which
    /// signs `file`.
    fn reopen(&self, key: &str, opened_as: OpenedAs, file: &Path) -> io::Result<String>;
    /// Every tab of every session, and the last event before that list.
    fn tabs(&self) -> io::Result<(u64, Vec<TabId>)>;
    /// The name of the program that a tab runs.
    fn program(&self, tab: &TabId) -> io::Result<Option<String>>;
}

/// Both clocks at one moment.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    /// Stands still while the machine sleeps.
    pub awake_ms: u64,
    /// The clock of `Plan::sent_ms`.
    pub since_boot_ms: u64,
}

/// What to find out about one open, without the engine's lock.
pub struct Question {
    pub request: String,
    key: String,
    opened_as: OpenedAs,
    file: PathBuf,
    /// Asked for only once: from then on the key belongs to this block.
    block: Option<String>,
    /// The name of onod's own program.
    own: String,
}

pub enum Reply {
    Heard {
        block: String,
        /// On the clock of `Plan::sent_ms`.
        at_ms: u64,
    },
    Seen {
        /// When onod began to ask, on the awake clock.
        asked_ms: u64,
        seq: u64,
        /// The block's tab, and whether an agent runs in it.
        tab: Option<(TabId, bool)>,
    },
}

impl Question {
    pub fn ask(&self, rex: &impl Mux, now: impl Fn() -> Moment) -> io::Result<Reply> {
        let Some(block) = &self.block else {
            let block = rex.reopen(&self.key, self.opened_as, &self.file)?;
            return Ok(Reply::Heard {
                block,
                at_ms: now().since_boot_ms,
            });
        };
        let asked_ms = now().awake_ms;
        let (seq, tabs) = rex.tabs()?;
        let Some(tab) = tabs.into_iter().find(|tab| tab.block() == block) else {
            return Ok(Reply::Seen {
                asked_ms,
                seq,
                tab: None,
            });
        };
        let agent = self.is_agent(rex.program(&tab)?.as_deref());
        Ok(Reply::Seen {
            asked_ms,
            seq,
            tab: Some((tab, agent)),
        })
    }

    /// Every tab starts out as a copy of Rex. A program that has ended has no name,
    /// so it stays unknown what it was.
    fn is_agent(&self, program: Option<&str>) -> bool {
        program.is_some_and(|name| !["rex", "ono", "onod", self.own.as_str()].contains(&name))
    }
}

/// What onod knows when it takes in a reply.
#[derive(Debug, Clone, Copy)]
pub struct Now<'a> {
    /// The Rex server that replied.
    pub instance: &'a str,
    /// Stands still while the machine sleeps.
    pub awake_ms: u64,
    /// Events up to here have been handled.
    pub handled: u64,
    /// The latest event about the block.
    pub news: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Ask again.
    Unknown,
    /// This is the tab that the request opened.
    Opened(TabId),
    /// It opened none, or that one is gone for good. It can open none any more.
    NoTab,
}

struct Answer {
    block: String,
    /// Whether the key could still prove anything when Rex gave the answer. If so
    /// it rules out another tab forever.
    trusted: bool,
}

struct Absence {
    since_ms: u64,
    news: Option<u64>,
}

#[derive(Default)]
struct Waiting {
    answer: Option<Answer>,
    absence: Option<Absence>,
}

pub struct Opens {
    requests: Requests,
    state: PathBuf,
    /// The name of onod's own program, which its placeholders run.
    own: String,
    /// The requests that Rex never answered.
    waiting: BTreeMap<String, Waiting>,
}

impl Opens {
    /// Open the log first: its lock makes this the only writer.
    pub fn open(state: &Path, own: &str, log: &Log) -> io::Result<Self> {
        let requests = Requests::open(state, log)?;
        // onod stopped before it knew what became of these.
        let opening = requests.opening();
        let waiting: BTreeMap<_, _> = opening
            .map(|(request, _)| (request.to_owned(), Waiting::default()))
            .collect();
        let opens = Self {
            requests,
            state: state.to_owned(),
            own: own.to_owned(),
            waiting,
        };
        // It may have stopped between storing an outcome and removing the file.
        let wanted: Vec<_> = opens
            .waiting
            .keys()
            .filter_map(|request| Some(opens.file(&opens.requests.plan(request)?.key)))
            .collect();
        for entry in fs::read_dir(state)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == EXTENSION) && !wanted.contains(&path) {
                fs::remove_file(path)?;
            }
        }
        Ok(opens)
    }

    fn file(&self, key: &str) -> PathBuf {
        self.state.join(key).with_extension(EXTENSION)
    }

    /// The stored outcome, with the session that the first request named.
    pub fn outcome(&self, request: &str) -> Option<(String, HostResult)> {
        self.requests.answer(request)
    }

    /// See `Requests::has_been`.
    pub fn has_been(&self, session: &str) -> bool {
        self.requests.has_been(session)
    }

    /// The opens without an outcome, and the session that each is for.
    pub fn opening(&self) -> impl Iterator<Item = (&str, &str)> {
        self.requests.opening()
    }

    pub fn plan(&self, request: &str) -> Option<&Plan> {
        self.requests.plan(request)
    }

    /// The block that Rex named for this open, and whether the key was trusted.
    pub fn answer(&self, request: &str) -> Option<(&str, bool)> {
        let answer = self.waiting.get(request)?.answer.as_ref()?;
        Some((&answer.block, answer.trusted))
    }

    /// Since when the block of the answer has been missing, on the awake clock.
    pub fn absent_since(&self, request: &str) -> Option<u64> {
        Some(self.waiting.get(request)?.absence.as_ref()?.since_ms)
    }

    /// Before the request is sent, or a restart would know nothing of it.
    pub fn start(&mut self, request: &str, session: &str, plan: Plan) -> io::Result<()> {
        self.requests.start(request, session, plan)
    }

    /// Rex gave no tab. The outcome, unless there may be one all the same.
    pub fn failed(
        &mut self,
        request: &str,
        session: &str,
        error: OpenError<io::Error>,
    ) -> io::Result<Option<HostResult>> {
        match error {
            OpenError::Refused(error) => {
                let reason = format!("Rex did not open the tab: {error}");
                let result = HostResult::Failed { reason };
                self.finish(request, session, &result)?;
                Ok(Some(result))
            }
            OpenError::Unanswered(_) => {
                self.waiting.insert(request.into(), Waiting::default());
                Ok(None)
            }
        }
    }

    pub fn finish(&mut self, request: &str, session: &str, result: &HostResult) -> io::Result<()> {
        let file = self.requests.plan(request).map(|plan| self.file(&plan.key));
        self.requests.finish(request, session, result)?;
        // Only now, since a restart would still need it. Most opens have none.
        if let Some(file) = file {
            match fs::remove_file(file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        self.waiting.remove(request);
        Ok(())
    }

    pub fn any_unanswered(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// What to ask Rex now.
    pub fn questions(&self) -> io::Result<Vec<Question>> {
        let mut questions = Vec::new();
        for (request, waiting) in &self.waiting {
            let Some(plan) = self.requests.plan(request) else {
                continue;
            };
            let file = self.file(&plan.key);
            OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&file)?;
            questions.push(Question {
                request: request.clone(),
                key: plan.key.clone(),
                opened_as: plan.opened_as,
                file,
                block: waiting.answer.as_ref().map(|a| a.block.clone()),
                own: self.own.clone(),
            });
        }
        Ok(questions)
    }

    /// The blocks whose events matter.
    pub fn watched(&self) -> Vec<String> {
        let answers = self.waiting.values().filter_map(|w| w.answer.as_ref());
        answers.map(|a| a.block.clone()).collect()
    }

    /// What happened meanwhile is not known, so a missing tab may have been back.
    pub fn gap(&mut self) {
        for waiting in self.waiting.values_mut() {
            waiting.absence = None;
        }
    }

    /// Takes in a reply. The outcome is final only once `finish` has stored it.
    pub fn take(&mut self, request: &str, reply: Reply, now: Now<'_>) -> Verdict {
        let Some(plan) = self.requests.plan(request) else {
            return Verdict::Unknown;
        };
        let file = self.file(&plan.key);
        let Some(waiting) = self.waiting.get_mut(request) else {
            return Verdict::Unknown;
        };
        let (asked_ms, seq, tab) = match reply {
            Reply::Heard { block, at_ms } => {
                let trusted = plan.can_be_trusted(at_ms, now.instance);
                waiting.answer = Some(Answer { block, trusted });
                return Verdict::Unknown;
            }
            Reply::Seen { asked_ms, seq, tab } => (asked_ms, seq, tab),
        };
        let Some(answer) = &waiting.answer else {
            return Verdict::Unknown;
        };
        let missing = tab.is_none();
        if let Some((tab, true)) = tab {
            return Verdict::Opened(tab);
        }
        if !answer.trusted {
            return Verdict::Unknown;
        }
        if placeholder::has_signed(&file, &answer.block) {
            return Verdict::NoTab;
        }
        if !missing {
            waiting.absence = None;
            return Verdict::Unknown;
        }
        // Not a word about a return can be on its way any more.
        if now.handled < seq {
            return Verdict::Unknown;
        }
        match &waiting.absence {
            Some(absence) if absence.news == now.news => {
                // A reply can be old when it is taken in, and the tab back since.
                if asked_ms.saturating_sub(absence.since_ms) >= ABSENCE_MS {
                    return Verdict::NoTab;
                }
            }
            _ => {
                waiting.absence = Some(Absence {
                    since_ms: now.awake_ms,
                    news: now.news,
                });
            }
        }
        Verdict::Unknown
    }

    /// Why a person cannot settle this open. As long as the key can be trusted,
    /// onod finds out by itself. Without a Rex nobody can look for the tab.
    pub fn refuses_a_person(&self, request: &str, now_ms: u64, instance: &str) -> Option<&str> {
        let Some(plan) = self.requests.plan(request) else {
            return Some("this open is settled already");
        };
        if !self.waiting.contains_key(request) {
            return Some("Rex can still answer this open");
        }
        plan.can_be_trusted(now_ms, instance)
            .then_some("onod is still finding out what became of this open")
    }
}

impl Plan {
    /// A younger key is certainly known, and a request that old is not carried out
    /// any more. A new Rex has forgotten every key, and may have the tab.
    fn can_be_trusted(&self, now_ms: u64, instance: &str) -> bool {
        let age = now_ms.checked_sub(self.sent_ms);
        age.is_some_and(|age| age < TRUST_MS) && self.instance == instance
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_from_before_the_end_of_the_wait_does_not_end_it() {
        let name = format!("onod-opens-{}", std::process::id());
        let state = std::env::temp_dir().join(name);
        fs::create_dir_all(state.join("sessions")).unwrap();
        let log = Log::open(state.join("sessions")).unwrap();
        let mut opens = Opens::open(&state, "ono", &log).unwrap();
        let plan = Plan {
            harness: ono_harnesses::event::Harness::Claude,
            cwd: state.clone(),
            config_dir: state.clone(),
            resumed_from: None,
            label: None,
            key: "key".into(),
            opened_as: OpenedAs::Tab,
            sent_ms: 0,
            instance: "rex".into(),
            effort_only: false,
        };
        opens.start("r", "s", plan).unwrap();
        let lost = OpenError::Unanswered(io::ErrorKind::TimedOut.into());
        assert_eq!(opens.failed("r", "s", lost).unwrap(), None);
        // The stream stalls, so nothing says that the tab came back meanwhile.
        let mut take = |reply, awake_ms| {
            let now = Now {
                instance: "rex",
                awake_ms,
                handled: 21,
                news: None,
            };
            opens.take("r", reply, now)
        };
        let block = "block:1".into();
        take(Reply::Heard { block, at_ms: 0 }, 0);
        let missing = |asked_ms| Reply::Seen {
            asked_ms,
            seq: 21,
            tab: None,
        };
        assert_eq!(take(missing(0), 1), Verdict::Unknown);
        assert_eq!(take(missing(2), 1 + ABSENCE_MS), Verdict::Unknown);
        let after = 1 + ABSENCE_MS;
        assert_eq!(take(missing(after - 1), after), Verdict::Unknown);
        assert_eq!(take(missing(after), after), Verdict::NoTab);
        drop(log);
        fs::remove_dir_all(state).unwrap();
    }
}
