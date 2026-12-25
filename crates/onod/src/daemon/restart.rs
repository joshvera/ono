//! `ono restart` (RFD 0010). For each session: look, close, wait for the end, ask the worker
//! to restore it, wait for the new one. Once a tab is closed this goes on by itself, whether
//! or not `ono` is still there.
use crate::process::ProcessIdentity;
use crate::{
    daemon::{Shared, WORKER_ANSWERS, change, gone, wait_for_hello},
    decision::MAX_WAIT_S,
    delivery::Unrest,
    engine::{Action, HostCommand, Next, Question, Refused, Restarted, Successor, Told, new_id},
    ipc::{self, Candidate, Holder, Outcome, Response, Targets},
};
use ono_harnesses::event::HostReport;
use std::{
    io,
    os::unix::net::UnixStream,
    thread,
    time::{Duration, Instant},
};

/// Between the two looks before a tab is closed.
const SECOND_LOOK: Duration = Duration::from_secs(1);
const AGAIN: Duration = Duration::from_millis(500);
/// Rex can keep a closed tab for a minute or two.
const END_WITHIN: Duration = Duration::from_secs(180);
const UP_WITHIN: Duration = Duration::from_secs(120);
/// How often the worker is asked meanwhile whether it still has the new session.
const ASK_EVERY: Duration = Duration::from_secs(3);
/// How often the worker is asked to restore the role. Asking again changes nothing more.
const TRIES: u8 = 6;
const BETWEEN_TRIES: Duration = Duration::from_secs(5);

/// Which orchestrators `targets` means, with what stands in the way of each.
pub(super) fn plan(
    shared: &Shared,
    targets: &Targets,
    caller: Option<ProcessIdentity>,
) -> io::Result<Vec<Candidate>> {
    let candidates = shared.engine()?.restart_candidates(targets);
    let mut plan = Vec::new();
    for mut candidate in candidates {
        let session = &candidate.session;
        let worker = ask(shared, session, false)?;
        // A former orchestrator is still told that it is one until it ends.
        if matches!(&worker, Ok(said) if said.role != Holder::Same) {
            continue;
        }
        candidate.refusal = shared
            .engine()?
            .restart_refusal(session, caller)
            .or(match worker {
                Ok(said) => said.error,
                Err(why) => Some(why),
            });
        plan.push(candidate);
    }
    Ok(plan)
}

/// Restarts what the approval names, and says how it went for each.
pub(super) fn run(
    shared: &Shared,
    stream: &UnixStream,
    caller: Option<ProcessIdentity>,
    approval: &str,
) -> io::Result<()> {
    let approval = match change(shared, |engine| engine.start_restart(approval))? {
        Ok(approval) => approval,
        Err(Refused::NotApproved) => return ipc::send(stream, &Response::NotApproved),
        Err(Refused::Busy) => {
            return ipc::send(stream, &Response::RestartUnderWay);
        }
    };
    let _underway = Underway(shared);
    let wait = Duration::from_secs(approval.wait_s.min(MAX_WAIT_S));
    all(shared, stream, caller, approval.sessions, wait)
}

/// The one restart at a time, until it is dropped.
struct Underway<'a>(&'a Shared);
impl Drop for Underway<'_> {
    fn drop(&mut self) {
        // Without the engine onod stops, and then this is over too.
        if let Ok(mut engine) = self.0.engine() {
            engine.end_restart();
        }
    }
}

/// Deliveries to a session wait, until this is dropped.
struct Hold<'a>(&'a Shared, &'a str);
impl<'a> Hold<'a> {
    fn on(shared: &'a Shared, session: &'a str) -> io::Result<Self> {
        change(shared, |engine| engine.hold_for_restart(session, true))?;
        Ok(Self(shared, session))
    }
}
impl Drop for Hold<'_> {
    fn drop(&mut self) {
        let Self(shared, session) = *self;
        // A failure here is one of the disk, on which `change` stops onod.
        let _ = change(shared, |engine| engine.hold_for_restart(session, false));
    }
}

fn all(
    shared: &Shared,
    stream: &UnixStream,
    caller: Option<ProcessIdentity>,
    sessions: Vec<String>,
    wait: Duration,
) -> io::Result<()> {
    for session in sessions {
        stream.set_nonblocking(true)?;
        // Nobody is told of the ones that have not started, so they are not.
        if gone(stream) {
            return Ok(());
        }
        let outcome = one(shared, stream, caller, &session, wait)?;
        let how = outcome.error.as_deref().unwrap_or("done");
        let note = format!("restart of {session}: {how} (role: {:?})", outcome.role);
        shared.engine()?.note(&note);
        stream.set_nonblocking(false)?;
        let outcome = Box::new(outcome);
        // It may be gone by now. The rest is still in the log.
        let _ = ipc::send(stream, &Response::Restarted { outcome });
    }
    let _ = ipc::send(stream, &Response::Done);
    Ok(())
}

fn one(
    shared: &Shared,
    stream: &UnixStream,
    caller: Option<ProcessIdentity>,
    session: &str,
    wait: Duration,
) -> io::Result<Outcome> {
    let mut outcome = Outcome {
        session: session.to_owned(),
        project_id: String::new(),
        project_name: String::new(),
        successor: None,
        closed: false,
        role: Holder::Unknown,
        error: None,
    };
    let targets = Targets::AllOrchestrators;
    let found = shared.engine()?.restart_candidates(&targets);
    let Some(candidate) = found.into_iter().find(|c| c.session == session) else {
        outcome.error = Some("it is not an open orchestrator any more".into());
        return Ok(outcome);
    };
    outcome.project_id = candidate.project_id;
    outcome.project_name = candidate.project_name;
    // Its own statement, so that the engine is free again for `role_now`.
    let refusal = shared.engine()?.restart_refusal(session, caller);
    if let Some(why) = refusal {
        (outcome.role, outcome.error) = (role_now(shared, session)?, Some(why));
        return Ok(outcome);
    }
    if let Err((role, why)) = may_restart(shared, session)? {
        (outcome.role, outcome.error) = (role, Some(why));
        return Ok(outcome);
    }
    // Over the whole of it: a tab that Rex closes late gets nothing typed meanwhile.
    let _hold = Hold::on(shared, session)?;
    if close(shared, stream, caller, session, wait, &mut outcome)? {
        follow_up(shared, session, &mut outcome)?;
    } else {
        outcome.role = role_now(shared, session)?;
    }
    Ok(outcome)
}

/// Where the worker says the role is.
fn role_now(shared: &Shared, session: &str) -> io::Result<Holder> {
    Ok(ask(shared, session, false)?.map_or(Holder::Unknown, |said| said.role))
}

/// Whether the worker would restart it, as of now.
fn may_restart(shared: &Shared, session: &str) -> io::Result<Result<(), (Holder, String)>> {
    Ok(match ask(shared, session, false)? {
        Err(why) => Err((Holder::Unknown, why)),
        Ok(Restarted {
            role,
            error: Some(why),
            ..
        }) => Err((role, why)),
        Ok(said) if said.role != Holder::Same => {
            Err((said.role, "it is not the orchestrator any more".into()))
        }
        Ok(_) => Ok(()),
    })
}

/// Waits for rest, then closes. True if the tab is closed, or may be.
fn close(
    shared: &Shared,
    stream: &UnixStream,
    caller: Option<ProcessIdentity>,
    session: &str,
    wait: Duration,
    outcome: &mut Outcome,
) -> io::Result<bool> {
    let deadline = Instant::now() + wait;
    let command = HostCommand {
        request: new_id()?,
        session: session.to_owned(),
        action: Action::Delete { erase: false },
    };
    let mut rested = false;
    let mut last = Unrest::Unread;
    loop {
        stream.set_nonblocking(true)?;
        let refused = if gone(stream) {
            Some("ono went away, so nothing was closed".to_owned())
        } else if Instant::now() >= deadline {
            Some(format!("it was not at rest in time: {last}"))
        } else {
            None
        };
        if refused.is_some() {
            outcome.error = refused;
            return Ok(false);
        }
        if !rested {
            match change(shared, |engine| engine.unrest(session))? {
                None => {
                    rested = true;
                    thread::sleep(SECOND_LOOK);
                }
                Some(Unrest::Ended) => {
                    outcome.error = Some("it ended by itself".into());
                    return Ok(false);
                }
                Some(why) => {
                    last = why;
                    thread::sleep(AGAIN);
                }
            }
            continue;
        }
        rested = false;
        if let Err((_, why)) = may_restart(shared, session)? {
            outcome.error = Some(why);
            return Ok(false);
        }
        // The worker may have taken a while, and much can change in that.
        if gone(stream) {
            continue;
        }
        let refusal = shared.engine()?.restart_refusal(session, caller);
        if let Some(why) = refusal {
            outcome.error = Some(why);
            return Ok(false);
        }
        // The last look and the close are one step, so nothing of onod's comes between.
        let next = change(shared, |engine| match engine.unrest(session)? {
            Some(why) => Ok(Err(why)),
            None => engine.begin(&command).map(Ok),
        })?;
        match next {
            Err(why) => last = why,
            Ok(Next::Rex(work)) => {
                let finished = work.run();
                let report = change(shared, |engine| engine.complete(finished))?;
                let confirmed = matches!(
                    report,
                    Some(HostReport::HostResult {
                        result: ono_harnesses::event::HostResult::Ok,
                        ..
                    })
                );
                // Or may be: Rex can have taken the close and not said so.
                outcome.closed = true;
                if !confirmed {
                    outcome.error = Some("Rex did not confirm that it closed the tab".into());
                }
                return Ok(true);
            }
            Ok(Next::Done(_)) => {
                outcome.error = Some("it ended by itself".into());
                return Ok(false);
            }
            Ok(Next::Wait | Next::Unknown) => shared.wait_for_change(AGAIN)?,
        }
    }
}

/// From the close to the new session.
fn follow_up(shared: &Shared, session: &str, outcome: &mut Outcome) -> io::Result<()> {
    let told = until(shared, END_WITHIN, |engine| {
        engine.end_is_told(session).then_some(())
    })?;
    if told.is_none() {
        outcome.role = role_now(shared, session)?;
        outcome.error.get_or_insert_with(|| {
            "its end was not reported to the worker in time, see `ono ls`".into()
        });
        return Ok(());
    }
    // It has ended, so it was closed, whatever Rex said.
    outcome.error = None;
    let mut answer = ask(shared, session, true)?;
    for _ in 1..TRIES {
        if answer.is_ok() {
            break;
        }
        thread::sleep(BETWEEN_TRIES);
        answer = ask(shared, session, true)?;
    }
    let said = match answer {
        Ok(said) => said,
        Err(why) => {
            outcome.error = Some(why);
            return Ok(());
        }
    };
    (outcome.role, outcome.error) = (said.role, said.error);
    outcome.successor = said.successor;
    let Some(successor) = outcome.successor.clone() else {
        outcome
            .error
            .get_or_insert_with(|| "the worker did not reopen the conversation".into());
        return Ok(());
    };
    await_successor(shared, session, &successor, outcome)
}

/// Waits for the new tab. A failed open is the worker's to know: it drops the session, and the
/// role with it.
fn await_successor(
    shared: &Shared,
    session: &str,
    successor: &str,
    outcome: &mut Outcome,
) -> io::Result<()> {
    let deadline = Instant::now() + UP_WITHIN;
    let mut state = Successor::NotYet;
    loop {
        until(shared, ASK_EVERY, |engine| {
            state = engine.successor(successor);
            matches!(state, Successor::Up | Successor::Gone).then_some(())
        })?;
        match ask(shared, session, false)? {
            Ok(said) if said.successor.is_none() => {
                (outcome.role, outcome.successor) = (said.role, None);
                outcome.error =
                    Some("the new tab did not open, or has ended: see onod's log".into());
                return Ok(());
            }
            Ok(said) => outcome.role = said.role,
            Err(_) => outcome.role = Holder::Unknown,
        }
        let is_answered = state == Successor::Up && outcome.role != Holder::Unknown;
        if is_answered || Instant::now() >= deadline {
            break;
        }
        if state == Successor::Up {
            thread::sleep(AGAIN);
        }
        // It has ended, and the worker has yet to hear of it.
        if state == Successor::Gone {
            thread::sleep(AGAIN);
        }
    }
    let failed = match state {
        Successor::Up => without_the_role(outcome.role),
        Successor::Gone => Some("the new tab has ended: see onod's log".to_owned()),
        Successor::Opening => Some(format!(
            "Rex has not said that the new tab opened: see `ono ls`, or `ono settle --no-tab {successor}`"
        )),
        Successor::NotYet => Some("the worker's command to open it has not come".to_owned()),
        Successor::Waits(why) => Some(format!("the new tab is open, but {}", Unrest::Busy(why))),
        Successor::Unheard => Some(
            "the new tab is open, but onod has heard nothing from its agent: see that ono's \
             hooks run there"
                .to_owned(),
        ),
    };
    outcome.error = outcome.error.take().or(failed);
    Ok(())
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

/// Asks `ready` after each change until it answers or the time is over.
fn until<T>(
    shared: &Shared,
    within: Duration,
    mut ready: impl FnMut(&crate::engine::Engine) -> Option<T>,
) -> io::Result<Option<T>> {
    let deadline = Instant::now() + within;
    loop {
        if let Some(found) = ready(&*shared.engine()?) {
            return Ok(Some(found));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        shared.wait_for_change(AGAIN)?;
    }
}

/// Asks the worker, and waits for its answer. The error says why there is none.
fn ask(shared: &Shared, session: &str, apply: bool) -> io::Result<Result<Restarted, String>> {
    let question = Question::Restart {
        session: session.to_owned(),
        apply,
    };
    wait_for_hello(shared)?;
    let request = match change(shared, |engine| engine.pose(question))? {
        Ok(request) => request,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let told = until_told(shared, &request)?;
    shared.engine()?.forget_question(&request);
    Ok(match told {
        Some(Ok(Told::Restart(said))) => Ok(said),
        Some(Err(why)) => Err(why),
        Some(Ok(_)) => Err("unexpected answer from the worker".into()),
        None => Err("the worker did not answer".into()),
    })
}

fn until_told(shared: &Shared, request: &str) -> io::Result<Option<Result<Told, String>>> {
    let deadline = Instant::now() + WORKER_ANSWERS;
    loop {
        if let Some(told) = shared.engine()?.told(request) {
            return Ok(Some(told));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        shared.wait_for_change(AGAIN)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_tab_without_the_role_is_no_success() {
        assert_eq!(without_the_role(Holder::New), None);
        for role in [Holder::Same, Holder::Other, Holder::Vacant, Holder::Unknown] {
            assert!(without_the_role(role).is_some(), "{role:?}");
        }
    }
}
