//! `ono restart`: restarts orchestrators, so that they load new mods and MCP servers, with an
//! administrator's word that a person wants it (RFD 0009). onod does the work.
use crate::{Outcome as Run, admin, args::Args, client::Client, config::State, settle::prompt};
use onod::{
    decision::{RESTART_WITHIN_MS, RestartApproval, Restarts},
    ipc::{Candidate, Holder, Outcome, Request, Response, Targets},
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
  --wait SECONDS       how long each may take to be idle (600)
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
        Some(given) => given.parse().map_err(|_| USAGE.to_owned())?,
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
    let earlier = restarts.current(now()?).filter(|a| a.sessions == sessions);
    if let Some(approval) = earlier
        && let Some(done) = restart(&state, &approval.id, wait_s)?
    {
        return Ok(exit(done && !refused));
    }
    let approval = RestartApproval {
        id: onod::engine::new_id().map_err(|e| e.to_string())?,
        sessions,
        until: now()? + RESTART_WITHIN_MS,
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
    match restart(&state, &approval.id, wait_s)? {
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
                "refused  {name}  {session}: {}. It keeps the role.",
                prompt::printable(why)
            ),
        }
    }
    println!();
}

/// Whether all were restarted. None if the approval does not count.
fn restart(state: &State, approval: &str, wait_s: u64) -> Result<Option<bool>, String> {
    let mut client = Client::connect(state)?;
    client.wait_forever()?;
    let approval = approval.to_owned();
    let mut response = Some(client.ask(&Request::Restart { approval, wait_s })?);
    let mut all_done = true;
    loop {
        match response {
            Some(Response::NotApproved) => return Ok(None),
            Some(Response::Restarted { outcome }) => {
                all_done &= outcome.error.is_none();
                println!("{}", describe(&outcome));
            }
            Some(Response::Done) => return Ok(Some(all_done)),
            Some(other) => return Err(format!("unexpected answer from onod: {other:?}")),
            None => {
                return Err(
                    "onod closed the connection, so it is not known how this ended. \
                     See `ono ls` and onod's log"
                        .into(),
                );
            }
        }
        response = client.next()?;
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
    let mut lines = vec![format!("{name}: {}", prompt::printable(error))];
    lines.push(match outcome.role {
        Holder::Same => format!("  role: {old} still has it, and was not closed"),
        Holder::New => format!("  role: {} has it", new_or()),
        Holder::Other => match &new {
            Some(new) => format!(
                "  role: another session has it. The conversation is open again as {new}, a worker"
            ),
            None => "  role: another session has it".into(),
        },
        Holder::Vacant => "  role: VACANT".into(),
        Holder::Unknown => "  role: not known, see `ono ls`".into(),
    });
    if outcome.closed && matches!(outcome.role, Holder::Vacant | Holder::Unknown) {
        let project = prompt::printable(&outcome.project_id);
        lines.push("  To finish by hand, with ono's MCP tools:".into());
        let mut opened = new.clone();
        if opened.is_none() {
            lines.push(format!("    agents_wake {{\"agentId\": \"{old}\"}}"));
            opened = Some("<the session it returns>".into());
        }
        lines.push(format!(
            "    projects_orchestrate {{\"projectId\": \"{project}\", \"session\": \"{}\", \"mode\": \"assign\"}}",
            opened.unwrap_or_default()
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::MetadataExt, process::Command};

    fn outcome(role: Holder, closed: bool, successor: Option<&str>) -> Outcome {
        Outcome {
            session: "old".into(),
            project_id: "p".into(),
            project_name: "star\u{1b}[2J".into(),
            successor: successor.map(str::to_owned),
            closed,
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
        for part in ["VACANT", "agents_wake", "projects_orchestrate", "assign"] {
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
