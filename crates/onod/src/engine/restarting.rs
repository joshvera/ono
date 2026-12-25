//! What the engine tells `ono restart` about its sessions (RFD 0010). The sequence itself
//! is in `daemon/restart.rs`.
use super::*;
use crate::{
    config::Config,
    restarted::{Closing, Successor},
};
use crate::{
    decision::RestartApproval,
    delivery::Unrest,
    ipc::{Candidate, Targets},
};
use ono_harnesses::event::Role;

/// The ID of the last approval that has started a restart, in the state directory.
const SPENT: &str = "restart-approval";

impl Engine {
    /// The orchestrators that `targets` names, as far as this machine knows.
    pub(crate) fn restart_candidates(&self, targets: &Targets) -> Vec<Candidate> {
        let open = self.log.sessions().filter(|s| !s.ended());
        open.filter_map(|session| {
            let assignment = session.assignment()?;
            if assignment.role != Role::Orchestrator {
                return None;
            }
            let project_id = assignment.project_id.clone()?;
            let project_name = assignment.project_name.clone().unwrap_or_default();
            let is_meant = match targets {
                Targets::AllOrchestrators => true,
                Targets::Project(named) => {
                    *named == project_id || named.to_lowercase() == project_name.to_lowercase()
                }
            };
            is_meant.then(|| Candidate {
                session: session.id().to_owned(),
                project_id,
                project_name,
                refusal: None,
            })
        })
        .collect()
    }

    /// Why this machine cannot restart the session for this caller.
    pub(crate) fn restart_refusal(
        &self,
        id: &str,
        caller: Option<ProcessIdentity>,
    ) -> Option<String> {
        let Ok(session) = self.log.session(id) else {
            return Some("there is no such session".into());
        };
        if session.ended() {
            return Some("it has ended".into());
        }
        if session.by_hand().is_some() {
            return Some("it was started by hand, so ono does not know how to resume it".into());
        }
        if session.conversation().is_none() {
            return Some("it has no conversation to resume".into());
        }
        let Some(place) = session.place() else {
            return Some("it has no tab".into());
        };
        if !place.cwd.is_dir() {
            let cwd = place.cwd.display();
            return Some(format!("{cwd} is not a directory any more"));
        }
        if let Some(why) = self.reopen_refusal_of(session) {
            return Some(why);
        }
        // A guard against closing the tab that one types in. The password is the gate.
        let inside = match self.roots.get(id) {
            Some(root) => caller::is_inside(caller, *root),
            None => true,
        };
        inside.then(|| "run this from outside the session".into())
    }

    fn reopen_refusal_of(&self, session: &Session) -> Option<String> {
        match Config::load(&self.settings.state) {
            Ok(config) => session.reopen_refusal(&config),
            Err(why) => Some(why),
        }
    }

    /// Why closing the tab now could lose something.
    pub(crate) fn unrest(&mut self, id: &str) -> io::Result<Option<Unrest>> {
        if !self.known(id) || self.log.session(id)?.ended() {
            return Ok(Some(Unrest::Ended));
        }
        if !self.catch_up(id, CATCH_UP_MS)? {
            return Ok(Some(Unrest::Unread));
        }
        let mut unrest = None;
        self.with_tab(id, Purpose::Type, |log, tab, clock| {
            unrest = log.unrest(id, tab, clock)?;
            Ok(())
        })?;
        Ok(unrest)
    }

    pub(crate) fn hold_for_restart(&mut self, id: &str, held: bool) -> io::Result<()> {
        if !self.known(id) {
            return Ok(());
        }
        self.log.hold_for_restart(id, held)
    }

    /// Whether the session has ended and the worker has heard of it.
    pub(crate) fn end_is_told(&self, id: &str) -> bool {
        let session = self.log.session(id);
        session.is_err() || session.is_ok_and(|s| s.ended() && s.events().is_empty())
    }

    /// How far the tab of a session that the worker has just made has come.
    pub(crate) fn successor(&self, id: &str) -> Successor {
        if let Ok(session) = self.log.session(id) {
            if session.ended() {
                return Successor::Gone;
            }
            // Claude Code's hooks name the conversation as it starts. Without them onod
            // would neither see the agent work nor be able to resume it.
            let is_claude = session.harness() == Harness::Claude;
            if is_claude && session.conversation().is_none() {
                return Successor::Unheard;
            }
            return match session.waiting_for() {
                Some(
                    why @ (BusyState::Starting
                    | BusyState::Blocked
                    | BusyState::Closing
                    | BusyState::RexUnavailable),
                ) => Successor::Waits(why),
                _ => Successor::Up,
            };
        }
        if self.opens.opening().any(|(_, session)| session == id) {
            Successor::Opening
        } else if self.opens.has_been(id) {
            Successor::Gone
        } else {
            Successor::NotYet
        }
    }

    /// Takes the approval with this ID, once. Only one restart runs at a time.
    pub(crate) fn start_restart(
        &mut self,
        id: &str,
    ) -> io::Result<Result<RestartApproval, Refused>> {
        let now = self.clock.unix_ms();
        let approval = self.settings.restarts.current(now);
        let Some(approval) = approval.filter(|a| a.id == id) else {
            return Ok(Err(Refused::NotApproved));
        };
        // In memory too, since the file is in a directory of the person's own.
        if self.restart_spent.as_deref() == Some(id) {
            return Ok(Err(Refused::NotApproved));
        }
        let file = self.settings.state.join(SPENT);
        match std::fs::read_to_string(&file) {
            Ok(spent) if spent == id => return Ok(Err(Refused::NotApproved)),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        if self.restarting {
            return Ok(Err(Refused::Busy));
        }
        // On disk before anything is done with it.
        let next = self.settings.state.join(format!("{SPENT}.next"));
        let mut written = File::create(&next)?;
        written.write_all(id.as_bytes())?;
        written.sync_all()?;
        std::fs::rename(next, file)?;
        File::open(&self.settings.state)?.sync_all()?;
        self.restarting = true;
        self.restart_spent = Some(approval.id.clone());
        Ok(Ok(approval))
    }

    pub(crate) fn end_restart(&mut self) {
        self.restarting = false;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    NotApproved,
    /// Another restart is under way.
    Busy,
}

/// The engine's part of a restart's close.
pub(crate) struct CloseOf<'a> {
    pub engine: &'a mut Engine,
    pub command: &'a HostCommand,
}

impl Closing for CloseOf<'_> {
    type Done = Next;

    fn look(&mut self) -> io::Result<Option<Unrest>> {
        self.engine.unrest(&self.command.session)
    }

    fn hear(&mut self) -> io::Result<()> {
        self.engine.pump()
    }

    fn known(&mut self) -> io::Result<Option<Unrest>> {
        let (log, clock) = (&self.engine.log, &self.engine.clock);
        log.unrest_known(&self.command.session, clock)
    }

    fn close(&mut self) -> io::Result<Next> {
        self.engine.begin_heard(self.command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decision::Restarts, engine::tests::settings};
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn one_restart_runs_at_a_time_and_an_approval_starts_one() {
        let state = std::env::temp_dir().join(format!("onod-restarting-{}", std::process::id()));
        std::fs::create_dir(&state).unwrap();
        let file = state.join("approved.json");
        let mut given = settings(&state, &state.join("no-rex.sock"));
        given.restarts = Restarts::at(file.clone(), std::fs::metadata(&state).unwrap().uid());
        let mut engine = Engine::open(given.clone()).unwrap();
        let approve = |engine: &Engine, id: &str| {
            let approval = RestartApproval {
                id: id.into(),
                sessions: vec!["s".into()],
                until: engine.clock.unix_ms() + 60_000,
                wait_s: 1,
            };
            std::fs::write(&file, serde_json::to_string(&approval).unwrap()).unwrap();
        };
        approve(&engine, "one");
        assert_eq!(
            engine.start_restart("one").unwrap().unwrap().sessions,
            ["s"]
        );
        approve(&engine, "two");
        assert_eq!(engine.start_restart("two").unwrap(), Err(Refused::Busy));
        engine.end_restart();
        approve(&engine, "one");
        assert_eq!(
            engine.start_restart("one").unwrap(),
            Err(Refused::NotApproved)
        );
        std::fs::remove_file(state.join(SPENT)).unwrap();
        assert_eq!(
            engine.start_restart("one").unwrap(),
            Err(Refused::NotApproved)
        );
        drop(engine);
        std::fs::remove_dir_all(state).unwrap();
    }
}
