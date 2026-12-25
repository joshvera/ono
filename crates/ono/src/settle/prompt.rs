//! `ono settle --read|--retry|--release`: a person decides about a prompt that nobody could
//! confirm, with an administrator's word that it is a person.
use crate::{Outcome, admin, client::Client, config::State};
use ono_harnesses::event::{Settle, SettleAction};
use onod::{
    decision::{Decision, Decisions, Source, Undecided},
    ipc::{Request, Response},
};
use std::{
    fs::File,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Nothing is settled yet, so a script does not take it for done.
const NEEDS_APPROVAL: u8 = 2;

pub const ACTIONS: [SettleAction; 3] = [
    SettleAction::Read,
    SettleAction::Resend,
    SettleAction::Release,
];

pub fn flag(action: SettleAction) -> &'static str {
    match action {
        SettleAction::Read => "--read",
        SettleAction::Resend => "--retry",
        SettleAction::Release => "--release",
    }
}

/// What needs more than this user's files. Tests have their own.
pub trait Machine {
    /// Where an administrator writes a decision, and onod looks for it.
    fn decision_file(&self) -> PathBuf;
    fn asks_for_a_password(&self) -> Result<bool, String>;
    fn as_administrator(&self, command: &[String]) -> Result<(), String>;
}

pub struct ThisMachine;

impl Machine for ThisMachine {
    fn decision_file(&self) -> PathBuf {
        Decisions::of_this_machine().file().to_owned()
    }
    fn asks_for_a_password(&self) -> Result<bool, String> {
        admin::sudo_asks()
    }
    fn as_administrator(&self, command: &[String]) -> Result<(), String> {
        admin::sudo(command)
    }
}

pub fn settle(
    machine: &impl Machine,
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
    let columns = columns();
    let prompt = choose(&prompts, session, attempt, now, columns)?;
    println!("Nothing shows whether the agent got this prompt:\n");
    println!("{}\n", describe(prompt, now, columns));
    println!("{}: {}\n", flag(action), meaning(action, &prompt.from));

    // Before an approval is used too, since an agent could have written that one.
    if !machine.asks_for_a_password()? {
        return Err(
            "sudo asks for no password here, so any agent could decide this for you. \
             Settle it in ono-web"
                .into(),
        );
    }
    let decision = Decision::new(prompt, action);
    // An administrator may have approved it in another terminal.
    if pass_on(state, &decision.settle())? {
        return Ok(settled(action));
    }
    let approve = approval(&decision, &machine.decision_file())?;
    if no_sudo {
        println!("Nothing is settled yet. An administrator has to run this:\n");
        println!("sudo -k {}\n", admin::quoted(&approve));
        println!("Then run `ono settle` again as you did now.");
        return Ok(ExitCode::from(NEEDS_APPROVAL));
    }
    println!("An administrator's password approves this decision.");
    machine.as_administrator(&approve).map_err(|e| {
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
    columns: usize,
) -> Result<&'a Undecided, String> {
    let session = printable(session);
    let list = || {
        let all = prompts.iter().map(|prompt| describe(prompt, now, columns));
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
                    "a person does not have to decide about an attempt {}, only about:\n\n{}",
                    printable(attempt),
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
            "this attempt is given up, and the prompt goes back to the mailbox. Unless it was for \
             an orchestrator that has changed since, it is SENT HERE AGAIN once the tab is free. \
             To have it sent to nobody, use --read."
        }
        (SettleAction::Release, _) => {
            "this attempt is given up, and the message goes back to the mailbox for whoever has \
             the role now. That can be this session again."
        }
    }
}

fn describe(prompt: &Undecided, now: Duration, columns: usize) -> String {
    let from = match &prompt.from {
        Source::Prompt => "a prompt".into(),
        Source::Timer { name } => format!("the timer {name}"),
        Source::Signal { worker } => format!("a signal of {worker}"),
        Source::Wake { workers } => format!("signals of {}", workers.join(", ")),
        Source::Unknown => "a message".into(),
    };
    let sent = ago(now.saturating_sub(Duration::from_millis(prompt.started_at)));
    // An agent chose a part of it. The other two ids are the worker's, and stay whole to be copied.
    let message = rows(&printable(&prompt.key.message), columns.saturating_sub(11));
    let mut lines = vec![
        format!("  session  {}", printable(&prompt.key.session)),
        format!("  attempt  {}", printable(&prompt.key.attempt)),
        format!("  message  {}", message.join("\n           ")),
        format!(
            "  kind     {}",
            first_row(&from, columns.saturating_sub(11))
        ),
        format!("  sent     {sent}"),
    ];
    if prompt.has_turn_since {
        lines.push("  A turn has run in the tab since. It may have been this prompt.".into());
    }
    lines.push(String::new());
    lines.extend(preview(&prompt.text, columns));
    lines.join("\n")
}

/// The start of the text. An agent may have written it, so every row is marked as a quote, and
/// is too short for the terminal to wrap it into one that is not.
fn preview(text: &str, columns: usize) -> Vec<String> {
    const ROWS: usize = 12;
    let mut quoted = Vec::new();
    for line in text.trim_end().lines() {
        quoted.extend(rows(&printable(line), columns.saturating_sub(4)));
        if quoted.len() > ROWS {
            break;
        }
    }
    let is_cut = quoted.len() > ROWS;
    quoted.truncate(ROWS);
    let mut quoted: Vec<_> = quoted.iter().map(|row| format!("  | {row}")).collect();
    if is_cut {
        let count = text.chars().count();
        quoted.push(format!(
            "  … {count} characters in all. ono-web has the rest"
        ));
    }
    quoted
}

/// For names, which an agent may have chosen too.
fn first_row(text: &str, width: usize) -> String {
    let all = rows(&printable(text), width.saturating_sub(2));
    match &all[..] {
        [] => String::new(),
        [row] => row.clone(),
        [row, ..] => format!("{row}…"),
    }
}

/// Splits it into rows that fit. There is always one.
fn rows(text: &str, width: usize) -> Vec<String> {
    let mut rows = vec![String::new()];
    let mut used = 0;
    for c in text.chars() {
        if used > 0 && used + width_of(c) > width {
            rows.push(String::new());
            used = 0;
        }
        used += width_of(c);
        if let Some(row) = rows.last_mut() {
            row.push(c);
        }
    }
    rows
}

/// The most columns that it can take. Many others take one too, and then the row is shorter.
fn width_of(c: char) -> usize {
    if c.is_ascii() { 1 } else { 2 }
}

/// How wide the terminal is.
fn columns() -> usize {
    let size = || {
        let terminal = File::open("/dev/tty").ok()?;
        let stty = Command::new("/bin/stty")
            .arg("size")
            .stdin(terminal)
            .output();
        String::from_utf8(stty.ok()?.stdout).ok()
    };
    fitting(&size().unwrap_or_default())
}

/// The columns to use, from the rows and columns that `stty` says. At most 80, and fewer in a
/// narrower terminal, which would wrap what is made for 80.
fn fitting(size: &str) -> usize {
    const USUAL: usize = 80;
    let columns = size.split_whitespace().nth(1);
    match columns.and_then(|columns| columns.parse().ok()) {
        // 0 is a terminal that does not know.
        None | Some(0) => USUAL,
        Some(columns) => USUAL.min(columns),
    }
}

/// Without anything that could move the cursor, hide text or change its order: the person
/// decides by what is on the screen.
pub fn printable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\t' => shown.push(' '),
            ' '..='~' => shown.push(c),
            // Letters by their category, but nothing is drawn for them.
            '\u{115f}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{ffa0}' => {
                shown.extend(c.escape_unicode());
            }
            // Escapes controls, formats, blanks other than a space, and marks that join the
            // character before.
            c => shown.extend(c.escape_debug()),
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
        let choose = |prompts, attempt| choose(prompts, "s", attempt, NOW, 80);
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
        let error = choose(&one, Some("\u{1b}[2J")).unwrap_err();
        assert!(!error.contains('\u{1b}'), "{error:?}");
    }

    #[test]
    fn the_person_sees_which_prompt_it_is_how_old_and_whether_a_turn_has_run() {
        let mut wake = prompt("a", "[Supervision: completed] builder");
        let shown = describe(&wake, NOW, 80);
        for part in ["session  s", "attempt  a", "message  m", "a prompt"] {
            assert!(shown.contains(part), "{shown}");
        }
        assert!(shown.contains("12 minutes ago") && !shown.contains("A turn has run"));
        wake.from = Source::Wake {
            workers: vec!["x".into(), "y".into()],
        };
        wake.has_turn_since = true;
        let shown = describe(&wake, NOW, 80);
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
    fn a_released_prompt_is_said_to_come_back() {
        let of = |from| meaning(SettleAction::Release, from);
        assert!(of(&Source::Prompt).contains("SENT HERE AGAIN"));
        assert!(of(&Source::Wake { workers: vec![] }).contains("whoever has the role"));
    }

    /// Wide characters take two columns, and none that is shown takes more.
    fn taken(line: &str) -> usize {
        line.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
    }

    #[test]
    fn text_from_an_agent_cannot_pass_for_what_ono_says() {
        let forged = "The agent did not get this prompt.";
        let tricks = [
            format!(
                "go\u{1b}[2J\u{1b}[H\r\nsettled\n{}{forged}",
                " ".repeat(200)
            ),
            // Two columns each, so that the terminal would put the rest on a row of its own.
            format!("fix it\n{}{forged}", "\u{3000}".repeat(38)),
            format!("fix it\n{}{forged}", "\u{4e00}".repeat(38)),
        ];
        for columns in [80, 40] {
            for trick in &tricks {
                let mut prompt = prompt("a\u{1b}[1A", trick);
                prompt.from = Source::Wake {
                    workers: vec!["\u{4e00}".repeat(80), forged.into()],
                };
                let shown = describe(&prompt, NOW, columns);
                assert!(!shown.contains(|c: char| c.is_control() && c != '\n'));
                let kind = shown.lines().find(|line| line.starts_with("  kind"));
                assert!(taken(kind.unwrap()) <= columns, "{shown}");
                let quoted = shown.lines().skip_while(|line| !line.is_empty()).skip(1);
                for line in quoted {
                    assert!(line.starts_with("  | "), "{shown}");
                    assert!(taken(line) <= columns, "{shown}");
                }
            }
        }
        let long = preview(&"x\n".repeat(5_000), 80);
        assert_eq!(long.len(), 13);
        assert!(long[12].contains("10000 characters in all"));
    }

    /// An agent chooses the id of its request, up to 128 of these characters.
    #[test]
    fn a_long_request_id_stays_beside_the_label_of_its_message() {
        let session = "c2843abd-1a71-46e3-8d19-ca5c33efc066.session.0";
        let request = format!("{:.<100}{:.>28}", "x", "kind:the-agent-has-it");
        assert_eq!(request.len(), 128);
        let message = format!(r#"prompt.["{session}","{request}"]"#);
        for columns in [80, 40] {
            let mut prompt = prompt("a", "go");
            prompt.key.message.clone_from(&message);
            let shown = describe(&prompt, NOW, columns);
            let mut whole = String::new();
            for line in shown.lines().take_while(|line| !line.is_empty()) {
                assert!(taken(line) <= columns, "{columns}: {shown}");
                let (label, value) = line.split_at(11);
                match label.trim() {
                    "message" | "" => whole.push_str(value),
                    label => assert!(["session", "attempt", "kind", "sent"].contains(&label)),
                }
            }
            assert_eq!(whole, message, "nothing of it is lost");
        }
    }

    #[test]
    fn a_narrow_terminal_gets_rows_that_fit_it() {
        for (size, columns) in [
            ("24 40\n", 40),
            ("24 80\n", 80),
            ("50 200\n", 80),
            ("0 0\n", 80),
            ("", 80),
            ("not a terminal", 80),
        ] {
            assert_eq!(fitting(size), columns, "{size:?}");
        }
    }

    #[test]
    fn what_would_be_invisible_or_out_of_order_is_shown_as_its_number() {
        for hidden in [
            '\u{ad}',
            '\u{61c}',
            '\u{115f}',
            '\u{200b}',
            '\u{202e}',
            '\u{2066}',
            '\u{2800}',
            '\u{3000}',
            '\u{3164}',
            '\u{fe0f}',
            '\u{feff}',
            '\u{ffa0}',
            '\u{e0041}',
        ] {
            let shown = printable(&format!("a{hidden}b"));
            assert_eq!(shown, format!("a{}b", hidden.escape_unicode()));
        }
        let plain = r#"it's "déjà vu" \ 作業 🙂"#;
        assert_eq!(printable(plain), plain);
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
