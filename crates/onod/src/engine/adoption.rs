//! Agents that a person started: which the worker hears of, and what happens once
//! somebody adopts one (RFD 0003, section 1).
use super::*;
use crate::delivery::Adoption;

/// How long there is a file of one that has ended. `ono ls --all` shows it until then,
/// and a repeated `agents_adopt` still finds that it was adopted.
const FORGET_MS: u64 = 60_000;
pub(super) const QUIT: &str = "the agent has quit";

/// What the worker has said in its `hello` of an agent that a person started.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Adopted {
    pub session: String,
    /// Its `agents_adopt` has no answer yet, and follows.
    pub pending: bool,
}

/// One call of `ono adopt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ask {
    pub request: String,
    pub session: String,
    pub name: Option<String>,
    pub emoji: Option<String>,
}

/// The two halves can come in either order: that the worker has registered the agent,
/// and that onod has drawn the line.
#[derive(Debug)]
struct Asked {
    ask: Ask,
    is_sent: bool,
    is_registered: bool,
    is_drawn: bool,
    failed: Option<String>,
}

/// Whether `ono adopt` can reach a worker.
#[derive(Debug, Default)]
enum Reach {
    #[default]
    NotConnected,
    /// It has not said that it knows of adoptions. If it does, that comes first.
    Silent {
        since: u64,
    },
    Knows,
}
/// How long a worker may take for its first message.
const HELLO_MS: u64 = 2_000;

#[derive(Debug, Default)]
pub(super) struct Asks {
    worker: Reach,
    asked: BTreeMap<String, Asked>,
}
impl Asks {
    fn of(&mut self, session: &str) -> impl Iterator<Item = &mut Asked> {
        let of = move |asked: &&mut Asked| asked.ask.session == session;
        self.asked.values_mut().filter(of)
    }
}

impl Engine {
    pub(super) fn is_managed(&self, id: &str) -> bool {
        self.log.session(id).is_ok_and(Session::is_managed)
    }

    /// Reads the tab's label for the list, and never writes it.
    pub(super) fn watch_label(&mut self, id: &str) {
        self.seen.insert(id.to_owned(), Seen::default());
    }

    /// Those that nobody has adopted. A tab that may be closing is not among them until
    /// it has been read, nor is a new one before its label is known.
    pub(crate) fn found(&self, host: &str) -> Vec<FoundAgent> {
        let sessions = self.log.sessions();
        let found = sessions.filter(|s| !s.is_managed() && !s.ended() && !s.closing());
        let found = found.filter(|s| !self.gone.contains_key(s.id()));
        let agents = found.filter_map(|session| {
            let label = self.seen.get(session.id())?.label()?;
            let cwd = session.place().and_then(|place| place.cwd.to_str());
            Some(FoundAgent {
                session: session.id().into(),
                harness: session.harness(),
                workspace: cwd
                    .filter(|cwd| cwd.starts_with('/'))
                    .map(|cwd| format!("file://{host}{cwd}")),
                label,
            })
        });
        agents.collect()
    }

    /// The worker has said which agents it has. It knows better than the file: an older
    /// onod may have dropped the mark, or the machine is linked to another account.
    pub(crate) fn follow_hello(&mut self, adopted: &[Adopted]) -> io::Result<()> {
        self.asks.worker = Reach::Knows;
        let by_hand = self.log.sessions().filter_map(|s| {
            let listed = adopted.iter().find(|a| a.session == s.id());
            Some((s.id().to_owned(), s.adoption()?, s.ended(), listed))
        });
        let by_hand: Vec<_> = by_hand.collect();
        for (id, adoption, ended, listed) in by_hand {
            match (listed, adoption) {
                (Some(Adopted { pending: false, .. }), Adoption::Adopted) => {}
                (Some(Adopted { pending: false, .. }), _) => {
                    self.log.rejoin(&id)?;
                    self.seen.remove(&id);
                    let now = self.clock.awake_ms();
                    self.log.names(&id, |names| names.gap(now))?;
                    self.note(&format!("the worker has session {id} already"));
                }
                // The command follows.
                (Some(_), _) => {}
                (None, Adoption::Adopted) if !ended => {
                    self.log.let_go(&id)?;
                    self.log.names(&id, |names| *names = Names::default())?;
                    self.ties.retain(|_, session| *session != id);
                    self.watch_label(&id);
                    self.note(&format!("the worker does not have session {id}"));
                }
                (None, Adoption::Unsaid) => self.log.let_go(&id)?,
                (None, _) => {}
            }
        }
        Ok(())
    }

    /// The first `agents_adopt` of a session. A repeat finds it adopted.
    pub(super) fn adopt(&mut self, id: &str, label: &Label) -> io::Result<Option<HostResult>> {
        let result = match self.log.session(id) {
            Err(_) => HostResult::Failed {
                reason: QUIT.into(),
            },
            Ok(session) if session.is_managed() => HostResult::Ok,
            Ok(session) if session.ended() => HostResult::Failed {
                reason: QUIT.into(),
            },
            // It may have ended, or be another one by now. onod is finding out.
            Ok(session)
                if session.closing()
                    || self.gone.contains_key(id)
                    || session.by_hand().is_some_and(|agent| !agent.is_running()) =>
            {
                return Ok(None);
            }
            Ok(_) => {
                let early = self.early_names.remove(id).map(|(name, _)| name);
                let names = Names::adopted(label.clone(), early);
                self.log.adopt(id, names)?;
                // If onod stops here, the worker says it again.
                if let Some(assignment) = self.early.remove(id) {
                    self.log.assign(id, assignment)?;
                }
                self.note_bad(id, false)?;
                self.seen.remove(id);
                self.note(&format!("adopted session {id}"));
                HostResult::Ok
            }
        };
        for asked in self.asks.of(id) {
            match &result {
                HostResult::Ok => asked.is_drawn = true,
                HostResult::Failed { reason } => asked.failed = Some(reason.clone()),
            }
        }
        Ok(Some(result))
    }

    /// Nobody asks for these any more: `ono` cannot resume what a person started.
    pub(super) fn forget_the_ended(&mut self, now: u64) -> io::Result<()> {
        let over = self.log.sessions().filter(|s| s.is_over());
        let over: BTreeSet<_> = over.map(|s| s.id().to_owned()).collect();
        self.forget_at.retain(|id, _| over.contains(id));
        for id in over {
            let at = *self.forget_at.entry(id.clone()).or_insert(now + FORGET_MS);
            if at <= now {
                self.forget_at.remove(&id);
                self.log.forget(&id)?;
            }
        }
        Ok(())
    }

    /// The worker refused an event of a session that it does not have. Of one that
    /// has ended nothing more can come.
    pub(crate) fn refused_ended(&mut self, id: &str) -> io::Result<()> {
        let session = self.log.session(id).ok();
        if session.is_some_and(|s| s.ended() && s.adoption() == Some(Adoption::Adopted)) {
            self.log.forget(id)?;
        }
        Ok(())
    }

    // ─── ono adopt ───────────────────────────────────────────────────────────

    /// The agent in whose tab `caller` runs.
    pub(crate) fn agent_of(&self, caller: Option<ProcessIdentity>) -> Result<String, String> {
        caller::session_of(caller, &self.roots)
            .map(str::to_owned)
            .map_err(|refusal| {
                match refusal {
                    Refusal::NoTab => "this runs in no agent's tab",
                    Refusal::OtherCodex => {
                        "Codex runs this from a daemon that all its tabs share, so onod cannot tell which one is meant"
                    }
                    Refusal::Nested => "an agent runs this that another agent has started",
                    Refusal::Unidentified => "onod cannot tell which process runs this",
                }
                .to_owned()
            })
    }

    /// `Engine::worker` hears of a loss later than whoever waits for this connection.
    pub(super) fn has_connection(&self) -> bool {
        !matches!(self.asks.worker, Reach::NotConnected)
    }

    /// Whether the worker may still say what it knows.
    pub(crate) fn awaits_hello(&self) -> bool {
        let now = self.clock.awake_ms();
        matches!(self.asks.worker, Reach::Silent { since } if now < since + HELLO_MS)
    }

    /// Asks the worker to register the agent. Returns the request.
    pub(crate) fn ask_to_adopt(
        &mut self,
        session: &str,
        name: Option<String>,
        emoji: Option<String>,
    ) -> io::Result<Result<String, String>> {
        match self.log.session(session) {
            Err(_) => return Ok(Err(format!("there is no agent {session}"))),
            Ok(session) if session.ended() => return Ok(Err(QUIT.into())),
            Ok(_) => {}
        }
        let refusal = match self.asks.worker {
            Reach::Knows => None,
            Reach::Silent { .. } => Some("the worker is too old to adopt an agent"),
            Reach::NotConnected => {
                Some("onod is not connected to a worker, see `ono daemon status`")
            }
        };
        if let Some(refusal) = refusal {
            return Ok(Err(refusal.into()));
        }
        let ask = Ask {
            request: new_id()?,
            session: session.into(),
            name,
            emoji,
        };
        let request = ask.request.clone();
        let asked = Asked {
            ask,
            is_sent: false,
            is_registered: false,
            is_drawn: false,
            failed: None,
        };
        self.asks.asked.insert(request.clone(), asked);
        Ok(Ok(request))
    }

    /// What the connection has to pass on.
    pub(crate) fn drain_asks(&mut self) -> Vec<Ask> {
        let unsent = self.asks.asked.values_mut().filter(|a| !a.is_sent);
        unsent
            .map(|asked| {
                asked.is_sent = true;
                asked.ask.clone()
            })
            .collect()
    }

    pub(crate) fn adopt_result(&mut self, request: &str, error: Option<String>) {
        let Some(asked) = self.asks.asked.get_mut(request) else {
            return;
        };
        match error {
            Some(error) => asked.failed = Some(error),
            None => {
                asked.is_registered = true;
                let session = self.log.session(&asked.ask.session);
                // Then no line follows.
                asked.is_drawn |= session.is_ok_and(Session::is_managed);
            }
        }
    }

    /// How the call went, once that is known.
    pub(crate) fn asked(&mut self, request: &str) -> Option<Result<(), String>> {
        let asked = self.asks.asked.get(request)?;
        let result = match &asked.failed {
            Some(reason) => Err(reason.clone()),
            None if asked.is_registered && asked.is_drawn => Ok(()),
            None => return None,
        };
        self.asks.asked.remove(request);
        Some(result)
    }

    /// Whoever asked has gone.
    pub(crate) fn forget_ask(&mut self, request: &str) {
        self.asks.asked.remove(request);
    }

    /// A connection to the worker begins, which has not said what it knows.
    pub(super) fn worker_begins(&mut self) {
        let since = self.clock.awake_ms();
        self.asks.worker = Reach::Silent { since };
        self.end_questions();
    }

    /// The connection is over. Nothing is kept for the next one.
    pub(crate) fn worker_gone(&mut self) {
        self.asks.worker = Reach::NotConnected;
        self.end_questions();
        for asked in self.asks.asked.values_mut() {
            asked.failed.get_or_insert_with(|| {
                "the connection to the worker broke, so it is not known whether the agent was adopted: see `ono ls`".into()
            });
        }
    }
}
