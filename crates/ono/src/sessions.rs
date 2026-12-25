//! `ono open`, `ono ls` and `ono watch`.
use crate::{
    Outcome,
    args::{Args, absolute},
    client::Client,
    config::{self, State},
};
use ono_harnesses::event::{BusyState, Event, HostResult, Lifecycle};
use onod::{
    config::{self as names, DEFAULT_GROUP},
    engine::new_id,
    ipc::{OpenTab, Placement, Request, Response, SessionView},
};
use std::{collections::BTreeMap, io::Write, process::ExitCode};

const OPEN: &str = "\
usage: ono open --harness NAME [options] [--] [PROMPT]
       ono open --resume SESSION [options] [--] [PROMPT]
       ono open SESSION

Starts an agent in a new tab and prints its session ID. With just a session ID,
goes to that session's tab. The hooks must be installed first.

  --cwd DIR          where the agent works (default: here)
  --group NAME       the Rex session to open it in (default: ono)
  --beside SESSION   split that session's tab instead
  --model NAME       the harness's own name for a model
  --resume SESSION   go on with the conversation of a session that has ended

Other programs of this user can see the prompt, so it must hold no secrets.";

pub fn open(mut args: Args) -> Outcome {
    if args.help(OPEN) {
        return Ok(ExitCode::SUCCESS);
    }
    let state = State::from(&mut args)?;
    let harness = args.option("--harness")?;
    let resumed_from = args.option("--resume")?;
    let cwd = args.path("--cwd")?;
    let group = args.option("--group")?;
    let beside = args.option("--beside")?;
    let model = args.option("--model")?;
    let words = args.rest()?;

    let old = match &resumed_from {
        Some(id) => Some(find(&state, id)?),
        None => None,
    };
    let harness = match (harness, &old) {
        (Some(name), _) => names::harness(&name)?,
        (None, Some(old)) => old.harness,
        (None, None) => {
            let [session] = &words[..] else {
                return Err(OPEN.into());
            };
            let session = session.clone();
            Client::connect(&state)?.ask(&Request::Focus { session })?;
            return Ok(ExitCode::SUCCESS);
        }
    };
    let name = names::name(harness);
    let config = state.load()?;
    let entry = config.harnesses.get(name).ok_or_else(|| {
        format!("run `ono hooks install --harness {name} --config-dir DIR` first")
    })?;
    let placement = match (group, beside) {
        (Some(_), Some(_)) => return Err("--group and --beside exclude each other".into()),
        (_, Some(session)) => Placement::SplitWith(session),
        (group, None) => Placement::Group(group.unwrap_or_else(|| DEFAULT_GROUP.into())),
    };
    let cwd = match (cwd, old.and_then(|old| old.cwd)) {
        (Some(cwd), _) | (None, Some(cwd)) => cwd,
        (None, None) => absolute(".")?,
    };
    let program = config::find_program(name).ok_or_else(|| format!("{name} is not on the PATH"))?;
    let env = std::env::var("PATH")
        .map(|path| BTreeMap::from([("PATH".into(), path)]))
        .unwrap_or_default();
    let open = OpenTab {
        harness,
        cwd,
        config_dir: entry.config_dir.clone(),
        placement,
        prompt: (!words.is_empty()).then(|| words.join(" ")),
        model,
        effort: None,
        resumed_from,
        label: None,
        program: Some(program),
        env,
    };
    let request = new_id().map_err(|e| e.to_string())?;
    let open = Box::new(open);
    match Client::connect(&state)?.ask(&Request::Open { request, open })? {
        Response::Opened {
            session,
            result: HostResult::Ok,
        } => {
            println!("{session}");
            Ok(ExitCode::SUCCESS)
        }
        Response::Opened {
            result: HostResult::Failed { reason },
            ..
        } => Err(reason),
        other => Err(format!("unexpected answer from onod: {other:?}")),
    }
}

fn sessions(client: &mut Client) -> Result<Vec<SessionView>, String> {
    match client.ask(&Request::List)? {
        Response::Sessions { sessions } => Ok(sessions),
        other => Err(format!("unexpected answer from onod: {other:?}")),
    }
}

fn find(state: &State, id: &str) -> Result<SessionView, String> {
    let found = sessions(&mut Client::connect(state)?)?
        .into_iter()
        .find(|s| s.id == id);
    found.ok_or_else(|| format!("there is no session {id}"))
}

const LS: &str = "\
usage: ono ls [--all] [--json]

A session is `unanswered` if Rex never said whether its tab opened. onod finds
out by itself, usually within minutes. Otherwise see `ono settle --help`.

A person started the agents that are marked `by hand`, and onod found them. No
worker has them: see `ono adopt --help`. Those marked `adopted` were started so too.

  --all    also sessions that have ended
  --json   one JSON object per line";

pub fn list(mut args: Args) -> Outcome {
    if args.help(LS) {
        return Ok(ExitCode::SUCCESS);
    }
    let state = State::from(&mut args)?;
    let (all, json) = (args.flag("--all"), args.flag("--json"));
    args.done()?;
    let sessions = sessions(&mut Client::connect(&state)?)?;
    for session in sessions.iter().filter(|s| all || !s.ended) {
        let line = if json {
            serde_json::to_string(session).map_err(|e| e.to_string())?
        } else {
            let cwd = session.cwd.as_deref().unwrap_or("".as_ref());
            let by_hand = match (session.by_hand, session.adopted) {
                (true, true) => "  (adopted)",
                (true, false) => "  (by hand)",
                (false, _) => "",
            };
            format!(
                "{}  {:<6}  {:<15}  {}{by_hand}",
                session.id,
                names::name(session.harness),
                state_of(session),
                cwd.display()
            )
        };
        if !print(&line)? {
            break;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn state_of(session: &SessionView) -> &'static str {
    match session.waiting_for {
        _ if session.ended => "ended",
        _ if session.unanswered => "unanswered",
        None => "ready",
        Some(BusyState::RexUnavailable) => "rex unavailable",
        Some(BusyState::Closing) => "closing",
        Some(BusyState::Starting) => "starting",
        Some(BusyState::Working) => "working",
        Some(BusyState::Blocked) => "blocked",
        Some(BusyState::Typing) => "typing",
        Some(BusyState::Submitted) => "submitted",
        Some(BusyState::Dirty | BusyState::Unconfirmed) => "unconfirmed",
        Some(BusyState::Held) => "held",
        Some(BusyState::Composer) => "text in composer",
    }
}

const WATCH: &str = "\
usage: ono watch [SESSION] [--all] [--json]

  --all    first the events that no worker has acknowledged yet
  --json   one JSON object per line";

pub fn watch(mut args: Args) -> Outcome {
    if args.help(WATCH) {
        return Ok(ExitCode::SUCCESS);
    }
    let state = State::from(&mut args)?;
    let (all, json) = (args.flag("--all"), args.flag("--json"));
    let mut words = args.rest()?.into_iter();
    let session = words.next();
    if let Some(word) = words.next() {
        return Err(format!("unexpected argument {word}"));
    }
    let mut client = Client::connect(&state)?;
    client.wait_forever()?;
    let mut next = client.ask(&Request::Watch { session, all }).map(Some)?;
    while let Some(Response::Event { event }) = next {
        let line = if json {
            serde_json::to_string(&event).map_err(|e| e.to_string())?
        } else {
            describe(&event)
        };
        if !print(&line)? {
            return Ok(ExitCode::SUCCESS);
        }
        next = client.next()?;
    }
    Err("onod stopped".into())
}

fn describe(event: &Event) -> String {
    let what = match &event.event {
        Lifecycle::Ready => "ready".into(),
        Lifecycle::Working => "working".into(),
        Lifecycle::Resting { turn } => format!("turn {turn} resting with background jobs"),
        Lifecycle::Continued { turn } => format!("turn {turn} goes on by itself"),
        Lifecycle::Gap => "out of sight for a while, with a text left to send".into(),
        Lifecycle::Blocked { on, record } => format!("blocked on {on}{}", of(record)),
        Lifecycle::Unblocked { record } => format!("unblocked{}", of(record)),
        Lifecycle::TurnEnded {
            outcome,
            subagents,
            asked,
            cause,
            ..
        } => {
            let asked = if *asked { ", asked a question" } else { "" };
            let cause = cause.map(|cause| format!(", cause: {cause:?}"));
            let cause = cause.unwrap_or_default();
            format!("turn ended: {outcome:?}, subagents: {subagents:?}{asked}{cause}")
        }
        Lifecycle::FailureExplained { turn, cause } => {
            format!("turn {turn} failed, cause: {cause:?}")
        }
        Lifecycle::SubagentsEnded { outcome, .. } => format!("subagents ended: {outcome:?}"),
        Lifecycle::Ended {
            reason,
            stranded,
            evidence,
        } => {
            let stranded = if *stranded { ", stranded" } else { "" };
            format!("ended: {reason:?}{stranded}, evidence: {evidence:?}")
        }
    };
    format!("{}  {what}", event.session)
}

fn of(record: &Option<String>) -> String {
    record
        .as_ref()
        .map(|name| format!(" ({name})"))
        .unwrap_or_default()
}

/// False once nobody reads the output any more, as under `head`.
fn print(line: &str) -> Result<bool, String> {
    match writeln!(std::io::stdout(), "{line}") {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}
