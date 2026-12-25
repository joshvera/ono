//! The parts of `ono restart` (RFD 0010) that decide: the order of a close, and what is said
//! afterwards. They are apart from the daemon so that the drive can replay them.
use crate::{
    delivery::Unrest,
    ipc::{Holder, Outcome},
};
use ono_harnesses::event::{BusyState, HostReport, HostResult};
use std::io;

/// How far the new tab has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Successor {
    /// No command to open it has come.
    NotYet,
    Opening,
    Waits(BusyState),
    /// The tab is open, and no hook of its agent has been heard.
    Unheard,
    Up,
    /// Its tab did not open, or it has ended.
    Gone,
}

/// What is left for a person to do about a closed session.
#[derive(Debug, PartialEq, Eq)]
pub enum Finish<'a> {
    Nothing,
    /// Open the conversation again.
    Wake,
    /// Give the role to the session that has the conversation.
    Assign(&'a str),
    /// Open it again, then give that session the role.
    WakeThenAssign,
}

impl Outcome {
    /// Says how the new session, which has the ID in `successor`, came out. `role` and
    /// `error` are what the worker last said.
    pub fn arrived(&mut self, how: Successor) {
        let successor = self.successor.clone().unwrap_or_default();
        let failed = match how {
            Successor::Up => without_the_role(self.role),
            Successor::Gone => {
                Some("the new tab did not open, or has ended: see onod's log".to_owned())
            }
            Successor::Opening => Some(format!(
                "Rex has not said that the new tab opened: see `ono ls`, or `ono settle \
                 --no-tab {successor}`"
            )),
            Successor::NotYet => Some("the worker's command to open it has not come".to_owned()),
            Successor::Waits(why) => {
                Some(format!("the new tab is open, but {}", Unrest::Busy(why)))
            }
            Successor::Unheard => Some(
                "the new tab is open, but onod has heard nothing from its agent: see that ono's \
                 hooks run there"
                    .to_owned(),
            ),
        };
        self.opened = matches!(
            how,
            Successor::Up | Successor::Waits(_) | Successor::Unheard
        );
        self.error = match (self.error.take(), failed) {
            // What the worker said, that it was reopened, is not so of a tab that is not open.
            (_, failed) if !self.opened => failed,
            (Some(said), Some(failed)) if how != Successor::Up => Some(format!("{failed}. {said}")),
            (said, failed) => said.or(failed),
        };
        // An ended session holds no role and has no conversation open, whatever the worker
        // has heard by now.
        if how == Successor::Gone {
            self.successor = None;
            if self.role == Holder::New {
                self.role = Holder::Unknown;
            }
        }
    }

    pub fn finish(&self) -> Finish<'_> {
        if !self.closed || self.error.is_none() {
            return Finish::Nothing;
        }
        let open = self.successor.as_deref().filter(|_| self.opened);
        match (self.role, open) {
            (Holder::Vacant | Holder::Unknown, Some(successor)) => Finish::Assign(successor),
            (Holder::Vacant | Holder::Unknown, None) => Finish::WakeThenAssign,
            (Holder::Other, None) => Finish::Wake,
            _ => Finish::Nothing,
        }
    }
}

/// What is wrong with a new tab that is up. A restart is done only if it has the role.
fn without_the_role(role: Holder) -> Option<String> {
    let why = match role {
        Holder::New => return None,
        Holder::Other => "another session has the role",
        Holder::Same => "the old session has the role",
        Holder::Vacant => "nobody has the role",
        Holder::Unknown => "the worker did not say who has the role",
    };
    Some(format!("the new tab is up, but {why}"))
}

/// Why a close that was answered at once closed nothing.
pub fn not_closed(report: &HostReport) -> String {
    match report {
        HostReport::HostResult {
            result: HostResult::Failed { reason },
            ..
        } => reason.clone(),
        _ => "it ended by itself".into(),
    }
}

/// The steps of a close. The daemon's are the engine's.
pub trait Closing {
    type Done;
    /// Looks at the session and its tab.
    fn look(&mut self) -> io::Result<Option<Unrest>>;
    /// Takes in what has come in during the look.
    fn hear(&mut self) -> io::Result<()>;
    /// What stands in the way of a close by what is known now, without reading the tab.
    fn known(&mut self) -> io::Result<Option<Unrest>>;
    /// Closes, and takes in nothing on the way.
    fn close(&mut self) -> io::Result<Self::Done>;
}

/// Closes a session that is at rest. The error says why it is not.
pub fn close_at_rest<C: Closing>(steps: &mut C) -> io::Result<Result<C::Done, Unrest>> {
    if let Some(why) = steps.look()? {
        return Ok(Err(why));
    }
    steps.hear()?;
    if let Some(why) = steps.known()? {
        return Ok(Err(why));
    }
    steps.close().map(Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(role: Holder, said: Option<&str>, how: Successor) -> Outcome {
        let mut outcome = Outcome {
            session: "old".into(),
            project_id: "p".into(),
            project_name: "star".into(),
            successor: Some("new".into()),
            closed: true,
            opened: false,
            role,
            error: said.map(str::to_owned),
        };
        outcome.arrived(how);
        outcome
    }

    const NOT_OPEN: [Successor; 3] = [Successor::Gone, Successor::Opening, Successor::NotYet];

    #[test]
    fn a_new_tab_without_the_role_is_no_success() {
        assert_eq!(after(Holder::New, None, Successor::Up).error, None);
        for role in [Holder::Same, Holder::Other, Holder::Vacant, Holder::Unknown] {
            assert!(after(role, None, Successor::Up).error.is_some(), "{role:?}");
        }
    }

    #[test]
    fn a_tab_that_is_not_open_is_not_said_to_be_reopened() {
        let worker = "Another session has the role now, so it was reopened as a worker.";
        for how in NOT_OPEN {
            let outcome = after(Holder::Other, Some(worker), how);
            let error = outcome.error.clone().unwrap_or_default();
            assert!(
                !error.contains("reopened") && error != worker,
                "{how:?}: {error}"
            );
            assert!(!outcome.opened, "{how:?}");
            assert_eq!(outcome.finish(), Finish::Wake, "{how:?}");
        }
    }

    #[test]
    fn the_role_is_not_offered_to_a_session_that_is_not_open() {
        for how in NOT_OPEN {
            for role in [Holder::Vacant, Holder::Unknown] {
                let outcome = after(role, None, how);
                assert_eq!(outcome.finish(), Finish::WakeThenAssign, "{how:?} {role:?}");
            }
        }
        // An ended one does not hold the role, whatever the worker still thinks.
        let ended = after(Holder::New, None, Successor::Gone);
        assert_eq!((ended.role, &ended.successor), (Holder::Unknown, &None));
        assert_eq!(ended.finish(), Finish::WakeThenAssign);
        // An open one is offered as it is.
        let open = after(Holder::Vacant, None, Successor::Up);
        assert_eq!(open.finish(), Finish::Assign("new"));
    }

    #[test]
    fn a_close_that_rex_could_not_take_says_so() {
        let report = HostReport::HostResult {
            request: "r".into(),
            session: "s".into(),
            result: HostResult::Failed {
                reason: "Rex is not connected".into(),
            },
        };
        assert_eq!(not_closed(&report), "Rex is not connected");
    }
}
