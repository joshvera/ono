//! `ono restart`: restarts orchestrators, so that they load new mods and MCP servers, with an
//! administrator's word that a person wants it (RFD 0010). onod does the work.
use crate::{Outcome as Run, admin, args::Args, client::Client, config::State, settle::prompt};
use onod::{
    decision::{MAX_WAIT_S, RESTART_WITHIN_MS, RestartApproval, Restarts},
    ipc::{Candidate, Holder, Outcome, Request, Response, Targets},
    restarted::Finish,
};
use std::{
    path::Path,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

const USAGE: &str = "\
usage: ono restart PROJECT [--wait SECONDS] [--no-sudo]
       ono restart --all-orchestrators [--wait SECONDS] [--no-sudo]

Restarts the orchestrator of PROJECT (its name or ID), so that it loads new mods and MCP
servers. It waits until the session is idle, with an empty composer and no background
work, closes its tab, resumes the same conversation and gives it the role again.

  --all-orchestrators  every orchestrator on this machine, one after the other
  --wait SECONDS       how long each may take to be idle (600, at most 3600)
  --no-sudo            print the command that approves it, for another terminal, and
                       exit with 2

It asks for an administrator's password, since an agent could run this too. Run it outside
the sessions that it restarts.

A restart ends whatever the session had scheduled for itself, and programs that it left
running where onod cannot see them.";

/// Nothing is restarted yet, so a script does not take it for done.
const NEEDS_APPROVAL: u8 = 2;
const WAIT_S: u64 = 600;

pub fn run(mut args: Args) -> Run {
    if args.help(USAGE) {
        return Ok(ExitCode::SUCCESS);
    }
    let state = State::from(&mut args)?;
    let all = args.flag("--all-orchestrators");
    let no_sudo = args.flag("--no-sudo");
    let wait_s = match args.option("--wait")? {
        Some(given) => match given.parse() {
            Ok(seconds) if seconds <= MAX_WAIT_S => seconds,
            _ => return Err(USAGE.into()),
        },
        None => WAIT_S,
    };
    let words = args.rest()?;
    let targets = match (all, &words[..]) {
        (true, []) => Targets::AllOrchestrators,
        (false, [project]) => Targets::Project(project.clone()),
        _ => return Err(USAGE.into()),
    };
    let plan = plan(&state, &targets)?;
    if plan.is_empty() {
        return Err(match &targets {
            Targets::AllOrchestrators => "no orchestrator is open on this machine".into(),
            Targets::Project(project) => format!(
                "no orchestrator of {} is open on this machine",
                prompt::printable(project)
            ),
        });
    }
    let sessions: Vec<_> = plan
        .iter()
        .filter(|candidate| candidate.refusal.is_none())
        .map(|candidate| candidate.session.clone())
        .collect();
    show(&plan);
    let refused = sessions.len() < plan.len();
    if sessions.is_empty() {
        return Err("nothing was restarted".into());
    }

    // Before an approval is used too, since an agent could have written that one.
    if !admin::sudo_asks()? {
        return Err("sudo asks for no password here, so any agent could restart these".into());
    }
    let restarts = Restarts::of_this_machine();
    // An administrator may have approved it in another terminal.
    let earlier = restarts
        .current(now()?)
        .filter(|a| a.sessions == sessions && a.wait_s == wait_s);
    if let Some(approval) = earlier
        && let Some(done) = restart(&state, &approval.id, &sessions, &plan)?
    {
        return Ok(exit(done && !refused));
    }
    let approval = RestartApproval {
        id: onod::engine::new_id().map_err(|e| e.to_string())?,
        sessions: sessions.clone(),
        until: now()? + RESTART_WITHIN_MS,
        wait_s,
    };
    let approve = command(&approval, restarts.file())?;
    if no_sudo {
        println!("Nothing is restarted yet. An administrator has to run this:\n");
        println!("sudo -k {}\n", admin::quoted(&approve));
        println!("Then run `ono restart` again as you did now, within two minutes.");
        return Ok(ExitCode::from(NEEDS_APPROVAL));
    }
    println!("An administrator's password approves this restart.");
    admin::sudo(&approve).map_err(|e| {
        format!(
            "{e}\nWithout a terminal for the password, --no-sudo prints the command for another one"
        )
    })?;
    match restart(&state, &approval.id, &sessions, &plan)? {
        Some(done) => Ok(exit(done && !refused)),
        None => Err("the approval cannot be used, so nothing was restarted".into()),
    }
}

fn exit(all_done: bool) -> ExitCode {
    if all_done {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn now() -> Result<u64, String> {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    u64::try_from(since.as_millis()).map_err(|e| e.to_string())
}

/// The command that writes the approval down, for `sudo`.
fn command(approval: &RestartApproval, file: &Path) -> Result<Vec<String>, String> {
    let text = serde_json::to_string(approval).map_err(|e| e.to_string())?;
    admin::write(&[(file, text)])
}

fn plan(state: &State, targets: &Targets) -> Result<Vec<Candidate>, String> {
    let targets = targets.clone();
    let mut client = Client::connect(state)?;
    // The worker is asked about each of them.
    client.wait_forever()?;
    match client.ask(&Request::RestartPlan { targets })? {
        Response::RestartPlan { sessions } => Ok(sessions),
        other => Err(format!("unexpected answer from onod: {other:?}")),
    }
}

fn show(plan: &[Candidate]) {
    for candidate in plan {
        let name = prompt::printable(&candidate.project_name);
        let session = prompt::printable(&candidate.session);
        match &candidate.refusal {
            None => println!("restart  {name}  {session}"),
            Some(why) => println!(
                "refused  {name}  {session}: {}. Nothing is closed.",
                prompt::printable(why)
            ),
        }
    }
    println!();
}

/// Whether all were restarted. None if the approval does not count.
fn restart(
    state: &State,
    approval: &str,
    sessions: &[String],
    plan: &[Candidate],
) -> Result<Option<bool>, String> {
    let mut client = Client::connect(state)?;
    client.wait_forever()?;
    let approval = approval.to_owned();
    let mut response = client.ask(&Request::Restart { approval }).map(Some);
    let mut reported = Vec::new();
    let mut all_done = true;
    let broke = loop {
        match response {
            Ok(Some(Response::NotApproved)) => return Ok(None),
            Ok(Some(Response::Restarted { mut outcome })) => {
                // onod has no name for one that was no longer an orchestrator.
                let planned = plan.iter().find(|c| c.session == outcome.session);
                if let Some(planned) = planned.filter(|_| outcome.project_name.is_empty()) {
                    outcome.project_name.clone_from(&planned.project_name);
                    outcome.project_id.clone_from(&planned.project_id);
                }
                all_done &= outcome.error.is_none();
                println!("{}", describe(&outcome));
                reported.push(outcome.session.clone());
            }
            Ok(Some(Response::Done)) => return Ok(Some(all_done)),
            Ok(Some(Response::RestartUnderWay)) => {
                return Err("another restart is under way, so nothing was restarted".into());
            }
            Ok(Some(other)) => break format!("unexpected answer from onod: {other:?}"),
            Ok(None) => break "onod closed the connection".into(),
            Err(error) => break error,
        }
        response = client.next();
    };
    let unreported = sessions
        .iter()
        .filter(|session| !reported.contains(session));
    for candidate in unreported.filter_map(|s| plan.iter().find(|c| c.session == *s)) {
        println!("{}", describe(&unheard(candidate)));
    }
    Err(format!("{broke}. See `ono ls` and onod's log"))
}

/// What is to be said of one that onod has not reported on. It may have been closed.
fn unheard(candidate: &Candidate) -> Outcome {
    Outcome {
        session: candidate.session.clone(),
        project_id: candidate.project_id.clone(),
        project_name: candidate.project_name.clone(),
        successor: None,
        closed: true,
        opened: false,
        role: Holder::Unknown,
        error: Some("it is not known how this ended. If its tab is closed, finish by hand".into()),
    }
}

/// How one went, and where the role is.
fn describe(outcome: &Outcome) -> String {
    let name = prompt::printable(&outcome.project_name);
    let old = prompt::printable(&outcome.session);
    let new = outcome.successor.as_deref().map(prompt::printable);
    let new_or = || new.clone().unwrap_or_else(|| "the new session".into());
    let Some(error) = &outcome.error else {
        return format!(
            "{name}: restarted as {}, which has the role again",
            new_or()
        );
    };
    let finish = outcome.finish();
    let mut lines = vec![format!("{name}: {}", prompt::printable(error))];
    lines.push(match outcome.role {
        Holder::Same if outcome.closed => {
            format!("  role: {old} still has it, though its tab may yet close")
        }
        Holder::Same => format!("  role: {old} still has it, and was not closed"),
        Holder::New if outcome.opened => format!("  role: {} has it", new_or()),
        Holder::New => format!(
            "  role: {} has it, though its tab may not be open",
            new_or()
        ),
        Holder::Other => match new.as_ref().filter(|_| outcome.opened) {
            Some(new) => format!(
                "  role: another session has it. The conversation is open again as {new}, a worker"
            ),
            None if finish == Finish::Wake => {
                "  role: another session has it. The conversation is not known to be open".into()
            }
            None => "  role: another session has it".into(),
        },
        Holder::Vacant => "  role: VACANT".into(),
        Holder::Unknown => "  role: not known, see `ono ls`".into(),
    });
    if finish != Finish::Nothing {
        let project = prompt::printable(&outcome.project_id);
        lines.push("  To finish by hand, with ono's MCP tools:".into());
        let opened = match finish {
            Finish::Assign(successor) => Some(prompt::printable(successor)),
            _ => {
                lines.push(format!("    agents_wake {{\"agentId\": \"{old}\"}}"));
                (finish == Finish::WakeThenAssign).then(|| "<the session it returns>".into())
            }
        };
        if let Some(opened) = opened {
            lines.push(format!(
                "    projects_orchestrate {{\"projectId\": \"{project}\", \"session\": \"{opened}\", \"mode\": \"assign\"}}"
            ));
        }
        lines.push(
            "  Do not resume its conversation in a tab by hand: ono cannot wake, close or resume \
             a session opened that way."
                .into(),
        );
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use onod::ipc::{self, Receiver};
    use std::{fs, os::unix::fs::MetadataExt, os::unix::net::UnixListener, process::Command};

    fn outcome(role: Holder, closed: bool, successor: Option<&str>) -> Outcome {
        Outcome {
            session: "old".into(),
            project_id: "p".into(),
            project_name: "star\u{1b}[2J".into(),
            successor: successor.map(str::to_owned),
            closed,
            opened: successor.is_some(),
            role,
            error: Some("why".into()),
        }
    }

    #[test]
    fn every_failure_says_where_the_role_is_and_how_to_finish_a_closed_one() {
        let kept = describe(&outcome(Holder::Same, false, None));
        assert!(kept.contains("old still has it") && !kept.contains("agents_wake"));
        assert!(!kept.contains('\u{1b}'), "{kept:?}");
        let vacant = describe(&outcome(Holder::Vacant, true, None));
        for part in [
            "VACANT",
            "agents_wake",
            "projects_orchestrate",
            "assign",
            "by hand: ono cannot",
        ] {
            assert!(vacant.contains(part), "{vacant}");
        }
        // The conversation is open already, so it is not to be woken again.
        let opened = describe(&outcome(Holder::Vacant, true, Some("new")));
        assert!(!opened.contains("agents_wake"), "{opened}");
        assert!(opened.contains(r#""session": "new""#), "{opened}");
        let other = describe(&outcome(Holder::Other, true, Some("new")));
        assert!(other.contains("a worker") && !other.contains("projects_orchestrate"));
    }

    #[test]
    fn a_restart_that_onod_refuses_is_not_told_as_one_that_may_have_closed_a_tab() {
        let root = std::env::temp_dir().join(format!("ono-busy-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let state = State(root.clone());
        let listener = UnixListener::bind(ipc::socket(&state.0)).unwrap();
        let onod = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut requests = Receiver::new(stream.try_clone().unwrap());
            requests.receive::<Request>().unwrap().unwrap();
            ipc::send(&stream, &Response::RestartUnderWay).unwrap();
        });
        let said = restart(&state, "a", &[], &[]).unwrap_err();
        assert_eq!(
            said,
            "another restart is under way, so nothing was restarted"
        );
        onod.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn of_one_that_onod_did_not_report_on_the_commands_to_finish_are_told() {
        let candidate = Candidate {
            session: "old".into(),
            project_id: "p".into(),
            project_name: "star".into(),
            refusal: None,
        };
        let said = describe(&unheard(&candidate));
        for part in ["not known", "agents_wake", "projects_orchestrate"] {
            assert!(said.contains(part), "{said}");
        }
    }

    #[test]
    fn the_command_for_an_administrator_writes_an_approval_that_onod_accepts() {
        let _turn = crate::alone();
        let root = std::env::temp_dir().join(format!("ono-restart-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("it's here/501.restart.json");
        // Run as this user, who then has to be the owner.
        let restarts = Restarts::at(file.clone(), fs::metadata(&root).unwrap().uid());
        let at = now().unwrap();
        let approval = RestartApproval {
            id: "a".into(),
            sessions: vec!["it's $(s)".into()],
            until: at + RESTART_WITHIN_MS,
            wait_s: 1,
        };
        // As a person pastes it.
        let line = admin::quoted(&command(&approval, &file).unwrap());
        let status = Command::new("/bin/sh").arg("-c").arg(line).status();
        assert!(status.unwrap().success());
        assert_eq!(restarts.current(at), Some(approval.clone()));
        assert_eq!(restarts.current(approval.until), None, "it has run out");
        assert_eq!(restarts.current(at - 1), None, "too far ahead");
        fs::remove_dir_all(root).unwrap();
    }
}
