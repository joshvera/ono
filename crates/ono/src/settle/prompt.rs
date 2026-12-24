//! `ono settle --read|--retry|--drop`: a person decides about a prompt that nobody could
//! confirm, with an administrator's word that it is a person.
use crate::{Outcome, admin, client::Client, config::State};
use ono_harnesses::event::{Settle, SettleAction};
use onod::{
    decision::{Decision, Decisions, Source, Undecided},
    ipc::{Request, Response},
};
use std::{
    path::Path,
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const ACTIONS: [SettleAction; 3] = [
    SettleAction::Read,
    SettleAction::Resend,
    SettleAction::Release,
];

pub fn flag(action: SettleAction) -> &'static str {
    match action {
        SettleAction::Read => "--read",
        SettleAction::Resend => "--retry",
        SettleAction::Release => "--drop",
    }
}

pub fn settle(
    state: &State,
    session: &str,
    action: SettleAction,
    attempt: Option<&str>,
    no_sudo: bool,
) -> Outcome {
    let prompts = undecided(state, session)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let prompt = choose(&prompts, session, attempt, now)?;
    println!("Nothing shows whether the agent got this prompt:\n");
    println!("{}\n", describe(prompt, now));
    println!("{}: {}\n", flag(action), meaning(action, &prompt.from));

    let decision = Decision::new(prompt, action);
    // An administrator may have approved it in another terminal.
    if pass_on(state, &decision.settle())? {
        return Ok(settled(action));
    }
    if !admin::sudo_asks()? {
        return Err(
            "sudo asks for no password here, so any agent could decide this for you. \
             Settle it in ono-web"
                .into(),
        );
    }
    let approve = approval(&decision, Decisions::of_this_machine().file())?;
    if no_sudo {
        println!("Nothing is settled yet. An administrator has to run this:\n");
        println!("sudo -k {}\n", admin::quoted(&approve));
        println!("Then run `ono settle` again as you did now.");
        return Ok(ExitCode::SUCCESS);
    }
    println!("An administrator's password approves this decision.");
    admin::sudo(&approve).map_err(|e| {
        format!(
            "{e}\nWithout a terminal for the password, --no-sudo prints the command for another one"
        )
    })?;
    if pass_on(state, &decision.settle())? {
        return Ok(settled(action));
    }
    Err("the approval cannot be used, so nothing was settled".into())
}

fn undecided(state: &State, session: &str) -> Result<Vec<Undecided>, String> {
    let session = session.to_owned();
    match Client::connect(state)?.ask(&Request::Undecided { session })? {
        Response::Undecided { prompts } => Ok(prompts),
        other => Err(format!("unexpected answer from onod: {other:?}")),
    }
}

/// False if no administrator has approved it.
fn pass_on(state: &State, settle: &Settle) -> Result<bool, String> {
    let settle = settle.clone();
    match Client::connect(state)?.ask(&Request::Settle { settle })? {
        Response::Done => Ok(true),
        Response::NotApproved => Ok(false),
        other => Err(format!("unexpected answer from onod: {other:?}")),
    }
}

/// The command that writes the decision down, for `sudo`.
fn approval(decision: &Decision, file: &Path) -> Result<Vec<String>, String> {
    let text = serde_json::to_string(decision).map_err(|e| e.to_string())?;
    admin::write(&[(file, text)])
}

fn settled(action: SettleAction) -> ExitCode {
    let what = match action {
        SettleAction::Read => "the agent has the prompt",
        SettleAction::Resend => "the prompt is sent again once the tab is free",
        SettleAction::Release => "the prompt is back in the mailbox",
    };
    println!("settled: {what}");
    if action != SettleAction::Read {
        println!("If its text is still in the composer, ono-web can clear the tab.");
    }
    ExitCode::SUCCESS
}

/// The one that is meant. Never a guess among several.
fn choose<'a>(
    prompts: &'a [Undecided],
    session: &str,
    attempt: Option<&str>,
    now: Duration,
) -> Result<&'a Undecided, String> {
    let list = || {
        let all = prompts.iter().map(|prompt| describe(prompt, now));
        all.collect::<Vec<_>>().join("\n\n")
    };
    match (attempt, prompts) {
        (_, []) => Err(format!(
            "there is no prompt to {session} that a person has to decide about"
        )),
        (None, [prompt]) => Ok(prompt),
        (None, _) => Err(format!(
            "a person has to decide about {} prompts to {session}. Say which one with --attempt ID\n\n{}",
            prompts.len(),
            list()
        )),
        (Some(attempt), _) => prompts
            .iter()
            .find(|prompt| prompt.key.attempt == attempt)
            .ok_or_else(|| {
                format!(
                    "a person does not have to decide about an attempt {attempt}, only about:\n\n{}",
                    list()
                )
            }),
    }
}

/// What the person's answer does, as `ono-web` says it.
fn meaning(action: SettleAction, from: &Source) -> &'static str {
    match (action, from) {
        (SettleAction::Read, _) => {
            "the agent has it. It is not sent again, and the tab is freed once its composer is empty."
        }
        (SettleAction::Resend, _) => {
            "it is typed again into the same session, once the tab is free. If the agent did get \
             it, it gets it twice. If a turn runs before that, you are asked again."
        }
        (SettleAction::Release, Source::Prompt) => {
            "this attempt is given up, and the prompt goes back to the mailbox. It is for this \
             session, so it is SENT HERE AGAIN once the tab is free. To have it sent to nobody, \
             use --read."
        }
        (SettleAction::Release, _) => {
            "this attempt is given up, and the message goes back to the mailbox for whoever has \
             the role now. That can be this session again."
        }
    }
}

fn describe(prompt: &Undecided, now: Duration) -> String {
    let from = match &prompt.from {
        Source::Prompt => "a prompt".into(),
        Source::Timer { name } => format!("the timer {name}"),
        Source::Signal { worker } => format!("a signal of {worker}"),
        Source::Wake { workers } => format!("signals of {}", workers.join(", ")),
        Source::Unknown => "a message".into(),
    };
    let sent = ago(now.saturating_sub(Duration::from_millis(prompt.started_at)));
    let mut lines = vec![
        format!("  session  {}", printable(&prompt.key.session)),
        format!("  attempt  {}", printable(&prompt.key.attempt)),
        format!("  message  {}", printable(&prompt.key.message)),
        format!("  kind     {}", printable(&from)),
        format!("  sent     {sent}"),
    ];
    if prompt.has_turn_since {
        lines.push("  A turn has run in the tab since. It may have been this prompt.".into());
    }
    lines.push(String::new());
    lines.extend(preview(&prompt.text));
    lines.join("\n")
}

/// The start of the text. An agent may have written it, so every row is marked as a quote, and
/// is too short to wrap into one that is not.
fn preview(text: &str) -> Vec<String> {
    const WIDTH: usize = 72;
    const ROWS: usize = 12;
    let mut rows = Vec::new();
    for line in text.trim_end().lines() {
        let chars: Vec<char> = printable(line).chars().collect();
        if chars.is_empty() {
            rows.push(String::new());
        }
        rows.extend(chars.chunks(WIDTH).map(|row| row.iter().collect()));
        if rows.len() > ROWS {
            break;
        }
    }
    let is_cut = rows.len() > ROWS;
    rows.truncate(ROWS);
    let mut rows: Vec<_> = rows.iter().map(|row| format!("  | {row}")).collect();
    if is_cut {
        let count = text.chars().count();
        rows.push(format!(
            "  … {count} characters in all. ono-web has the rest"
        ));
    }
    rows
}

/// Without anything that could move the cursor, hide text or change its order: the person
/// decides by what is on the screen.
fn printable(text: &str) -> String {
    let is_tricky = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\t' => shown.push(' '),
            c if is_tricky(c) => shown.extend(c.escape_unicode()),
            c => shown.push(c),
        }
    }
    shown
}

fn ago(age: Duration) -> String {
    let minutes = age.as_secs() / 60;
    let (count, unit) = match minutes {
        0 => return "less than a minute ago".into(),
        1..60 => (minutes, "minute"),
        60..1440 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural} ago")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ono_harnesses::event::Unresolved;
    use std::{fs, os::unix::fs::MetadataExt, process::Command};

    const NOW: Duration = Duration::from_secs(100_000);

    fn prompt(attempt: &str, text: &str) -> Undecided {
        Undecided {
            key: Unresolved {
                message: "m".into(),
                session: "s".into(),
                attempt: attempt.into(),
            },
            text: text.into(),
            from: Source::Prompt,
            started_at: 99_280_000,
            seen: 7,
            has_turn_since: false,
        }
    }

    #[test]
    fn one_prompt_is_meant_by_itself_and_of_several_only_the_named_one() {
        let one = [prompt("a", "build it")];
        let two = [prompt("a", "build it"), prompt("b", "test it")];
        let choose = |prompts, attempt| choose(prompts, "s", attempt, NOW);
        assert_eq!(choose(&one, None), Ok(&one[0]));
        assert_eq!(choose(&two, Some("b")), Ok(&two[1]));
        assert!(choose(&[], None).unwrap_err().contains("no prompt to s"));
        assert!(
            choose(&[], Some("a"))
                .unwrap_err()
                .contains("no prompt to s")
        );
        for refused in [choose(&two, None), choose(&two, Some("c"))] {
            let error = refused.unwrap_err();
            for shown in ["attempt  a", "build it", "attempt  b", "test it"] {
                assert!(error.contains(shown), "{error}");
            }
        }
        assert!(choose(&one, Some("b")).is_err(), "another one is not taken");
    }

    #[test]
    fn the_person_sees_which_prompt_it_is_how_old_and_whether_a_turn_has_run() {
        let mut wake = prompt("a", "[Supervision: completed] builder");
        let shown = describe(&wake, NOW);
        for part in ["session  s", "attempt  a", "message  m", "a prompt"] {
            assert!(shown.contains(part), "{shown}");
        }
        assert!(shown.contains("12 minutes ago") && !shown.contains("A turn has run"));
        wake.from = Source::Wake {
            workers: vec!["x".into(), "y".into()],
        };
        wake.has_turn_since = true;
        let shown = describe(&wake, NOW);
        assert!(shown.contains("signals of x, y") && shown.contains("A turn has run"));
        for (seconds, expected) in [
            (59, "less than a minute ago"),
            (60, "1 minute ago"),
            (7_200, "2 hours ago"),
            (90_000, "1 day ago"),
        ] {
            assert_eq!(ago(Duration::from_secs(seconds)), expected);
        }
    }

    #[test]
    fn a_dropped_prompt_is_said_to_come_back() {
        let of = |from| meaning(SettleAction::Release, from);
        assert!(of(&Source::Prompt).contains("SENT HERE AGAIN"));
        assert!(of(&Source::Wake { workers: vec![] }).contains("whoever has the role"));
    }

    #[test]
    fn text_from_an_agent_cannot_pass_for_what_ono_says() {
        let trick = format!(
            "go\u{1b}[2J\u{1b}[H\r\nsettled\u{202e}\n{}--read: safe",
            " ".repeat(200)
        );
        let shown = describe(&prompt("a\u{1b}[1A", &trick), NOW);
        assert!(
            !shown.contains(|c: char| (c.is_control() && c != '\n') || c == '\u{202e}'),
            "{shown:?}"
        );
        let quoted = shown.lines().skip_while(|line| !line.is_empty()).skip(1);
        for line in quoted {
            assert!(
                line.starts_with("  | ") && line.chars().count() <= 76,
                "{line}"
            );
        }
        let long = preview(&"x\n".repeat(5_000));
        assert_eq!(long.len(), 13);
        assert!(long[12].contains("10000 characters in all"));
    }

    #[test]
    fn the_command_for_an_administrator_writes_a_decision_that_onod_accepts() {
        let _turn = crate::alone();
        let root = std::env::temp_dir().join(format!("ono-decide-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("it's here/501.settle.json");
        // Run as this user, who then has to be the owner.
        let decisions = Decisions::at(file.clone(), fs::metadata(&root).unwrap().uid());
        for action in ACTIONS {
            let decision = Decision::new(&prompt("it's $(a)", "go"), action);
            assert_eq!(decisions.approved(&decision.settle()), None);
            // As a person pastes it.
            let line = admin::quoted(&approval(&decision, &file).unwrap());
            let status = Command::new("/bin/sh").arg("-c").arg(line).status();
            assert!(status.unwrap().success());
            assert_eq!(decisions.approved(&decision.settle()), Some(decision));
        }
        fs::remove_dir_all(root).unwrap();
    }
}
