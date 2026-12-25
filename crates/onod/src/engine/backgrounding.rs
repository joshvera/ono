//! Sessions that Claude Code has moved to the background, with a real Rex and a family of
//! real processes that looks like the measured ones
//! (docs/research/2026-12-24-claude-in-the-background.md).
use super::{tests::*, *};
use crate::link::support::Server;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    os::unix::process::CommandExt,
    process::{Child, Stdio},
    time::Instant,
};

const KIN: &str = "ONO_TEST_KIN";
const OLD: &str = "0a0a0a0a-1111-4111-8111-111111111111";
const COPY: &str = "0b0b0b0b-2222-4222-8222-222222222222";
const OTHER: &str = "0c0c0c0c-3333-4333-8333-333333333333";
const RULES: &str = "Keep builds green.";

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Terminal {
    Inherited,
    None,
    Own,
}
/// A process that stands in for a program of this name, and those it starts.
#[derive(Serialize, Deserialize)]
struct Kin {
    name: String,
    program: String,
    terminal: Terminal,
    /// It exits, so launchd has its children.
    leaves: bool,
    children: Vec<Kin>,
}
fn kin(name: &str, program: &str, terminal: Terminal, children: Vec<Kin>) -> Kin {
    Kin {
        name: name.into(),
        program: program.into(),
        terminal,
        leaves: false,
        children,
    }
}
/// Stands in for `ono hook`, as the child of the agent's shell.
fn hook_of(agent: &str) -> Kin {
    let hook = kin(
        &format!("{agent}'s hook"),
        "ono",
        Terminal::Inherited,
        vec![],
    );
    let shell = format!("{agent}'s shell");
    kin(&shell, "sh", Terminal::Inherited, vec![hook])
}
/// A session of the daemon, with the process that hosts its terminal.
fn hosted(name: &str, mut tools: Vec<Kin>) -> Kin {
    tools.push(hook_of(name));
    let agent = kin(name, "claude", Terminal::Own, tools);
    kin(
        &format!("{name}'s host"),
        "claude",
        Terminal::None,
        vec![agent],
    )
}
/// `claude -p`, in each way that an agent can start it.
const NESTED: [&str; 6] = [
    "in a tool",
    "detached",
    "instead of its shell",
    "in a terminal",
    "below script",
    "twice instead of a shell",
];
fn nested() -> Vec<Kin> {
    let agent = |name, terminal| kin(name, "claude", terminal, vec![hook_of(name)]);
    let [tool, detached, replacing, terminal, scripted, twice] = NESTED;
    let shell = kin(
        "a shell",
        "zsh",
        Terminal::None,
        vec![agent(tool, Terminal::None)],
    );
    let mut leaving = kin("a leaving shell", "zsh", Terminal::None, vec![]);
    leaving.children.push(agent(detached, Terminal::None));
    leaving.leaves = true;
    let script = agent(scripted, Terminal::Own);
    let script = kin("script", "script", Terminal::None, vec![script]);
    let first = agent(twice, Terminal::None);
    let first = kin("the first", "claude", Terminal::None, vec![first]);
    vec![
        shell,
        leaving,
        agent(replacing, Terminal::None),
        agent(terminal, Terminal::Own),
        script,
        first,
    ]
}
impl Kin {
    // `TIOCSCTTY` has another type than `ioctl` takes on macOS, and the same on Linux.
    #[allow(clippy::useless_conversion)]
    fn start(&self, dir: &Path) -> Child {
        let mut command = std::process::Command::new(dir.join(&self.program));
        command
            .args(["--exact", "engine::backgrounding::as_kin"])
            .env(KIN, serde_json::to_string(self).unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut host, mut own) = (-1, -1);
        if matches!(self.terminal, Terminal::Own) {
            let none = std::ptr::null_mut();
            // SAFETY: both are writable, and the rest may be null. The host's side stays
            // open for as long as this process runs.
            let made =
                unsafe { libc::openpty(&mut host, &mut own, none, none.cast(), none.cast()) };
            assert_eq!(made, 0);
        }
        let leads = !matches!(self.terminal, Terminal::Inherited);
        // SAFETY: only calls that are allowed between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if leads && libc::setsid() < 0
                    || own >= 0 && libc::ioctl(own, libc::TIOCSCTTY.into(), 0) < 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        command.spawn().unwrap()
    }
}
/// Not a test but the program that each of them runs.
#[test]
fn as_kin() {
    let Ok(kin) = std::env::var(KIN) else {
        return;
    };
    let kin: Kin = serde_json::from_str(&kin).unwrap();
    let dir = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    let mut children: Vec<_> = kin.children.iter().map(|k| k.start(&dir)).collect();
    std::fs::write(
        dir.join("new").join(&kin.name),
        std::process::id().to_string(),
    )
    .unwrap();
    std::fs::rename(dir.join("new").join(&kin.name), dir.join(&kin.name)).unwrap();
    while !kin.leaves && dir.join("stay").exists() {
        thread::sleep(Duration::from_millis(20));
    }
    for child in children.iter_mut().filter(|_| !kin.leaves) {
        child.wait().unwrap();
    }
}

struct Family {
    dir: PathBuf,
    first: Vec<Child>,
}
impl Family {
    fn start(state: &Path, kin: Vec<Kin>) -> Self {
        let dir = state.join("family");
        std::fs::create_dir_all(dir.join("new")).unwrap();
        let dir = dir.canonicalize().unwrap();
        for program in ["claude", "sh", "zsh", "ono", "script"] {
            std::fs::copy(std::env::current_exe().unwrap(), dir.join(program)).unwrap();
        }
        std::fs::write(dir.join("stay"), "").unwrap();
        let first = kin.iter().map(|k| k.start(&dir)).collect();
        Self { dir, first }
    }
    fn process(&self, name: &str) -> ProcessIdentity {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let pid = std::fs::read_to_string(self.dir.join(name)).ok();
            if let Some(process) = pid.and_then(|p| ProcessIdentity::of(p.parse().unwrap())) {
                return process;
            }
            assert!(Instant::now() < deadline, "{name} did not start");
            thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Family {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.dir.join("stay"));
        for child in &mut self.first {
            let _ = child.wait();
        }
    }
}

struct Host {
    engine: Option<Engine>,
    family: Family,
    server: Server,
    state: PathBuf,
}
impl Host {
    /// The daemon runs below the first tab's own process, or below none.
    fn start(daemon_is_below: bool, sessions: Vec<Kin>) -> Self {
        let (engine, server, state) = connected();
        let daemon = kin("the daemon", "claude", Terminal::None, sessions);
        let own = |name: &str| kin(name, "claude", Terminal::Own, vec![hook_of(name)]);
        let mut first = vec![own("s"), own("t")];
        if daemon_is_below {
            first[0].children.push(daemon);
        } else {
            first.push(daemon);
        }
        let family = Family::start(&state, first);
        let mut host = Self {
            engine: Some(engine),
            family,
            server,
            state,
        };
        host.open("s");
        host
    }
    fn engine(&mut self) -> &mut Engine {
        self.engine.as_mut().unwrap()
    }
    fn session(&self, id: &str) -> &Session {
        self.engine.as_ref().unwrap().log.session(id).unwrap()
    }
    fn conversation(&self, id: &str) -> Option<&str> {
        Some(self.session(id).conversation()?.id.as_str())
    }
    fn journal(&self) -> String {
        std::fs::read_to_string(self.state.join("onod.log")).unwrap()
    }
    fn restart(&mut self) {
        let mut engine = self.engine.take().unwrap();
        engine.close().unwrap();
        drop(engine);
        let settings = settings(&self.state, &self.server.socket);
        let engine = self.engine.insert(Engine::open(settings).unwrap());
        until(engine, "Rex", |e| e.link.is_some());
        until(engine, "the tab", |e| {
            e.log.session("s").unwrap().gate_open()
        });
    }

    fn tab_of(&self, id: &str) -> OpenTab {
        let Action::Open(mut open) = sleeper(&self.state.join(format!("tab {id}"))) else {
            unreachable!()
        };
        open.config_dir = self.state.join("config");
        *open
    }
    /// A tab in which Claude Code runs as the process of that name in the family. It keeps
    /// what is typed, and reports what it is told to.
    fn open(&mut self, id: &str) {
        self.open_after(id, None);
    }
    fn open_after(&mut self, id: &str, old: Option<&str>) {
        let mut tab = self.tab_of(id);
        tab.resumed_from = old.map(str::to_owned);
        std::fs::create_dir_all(&tab.cwd).unwrap();
        let script = format!(
            "#!/bin/sh\ncd '{}'\nstty -icanon -echo\nexec 3<&0\ncat <&3 >>typed &\n{COMPOSER}\
             while [ ! -e stop ]; do\n\
             if [ -e say ]; then mv say said; printf '\\033]7501;state=%s\\007' \"$(cat said)\"; fi\n\
             sleep 0.05\ndone\nexit 7\n",
            tab.cwd.display()
        );
        let agent = tab.cwd.join("agent");
        std::fs::write(&agent, script).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&agent, mode).unwrap();
        let own = self.family.process(id);
        let engine = self.engine();
        let command = command(id, &format!("open {id}"), Action::Open(Box::new(tab)));
        let open = work(engine, &command).run();
        engine.complete(open).unwrap();
        engine.roots.insert(id.into(), own);
        let assignment = Assignment {
            role: Role::Worker,
            project_id: None,
            project_name: None,
            instructions: RULES.into(),
            revision: 1,
        };
        engine.assign(id, assignment).unwrap();
        self.say(id, "idle");
    }
    fn say(&mut self, id: &str, status: &str) {
        let dir = self.tab_of(id).cwd;
        // In one step, or the agent could read half of it.
        std::fs::write(dir.join("saying"), status).unwrap();
        std::fs::rename(dir.join("saying"), dir.join("say")).unwrap();
        let is_working = status == "working";
        until(self.engine(), status, |e| {
            let session = e.log.session(id).unwrap();
            if is_working {
                session.turn().is_some()
            } else {
                session.gate_open()
            }
        });
    }
    /// The turn of the prompt that was taken last.
    fn turn(&mut self, id: &str) {
        self.say(id, "working");
        self.say(id, "done");
    }
    /// The tab's program ends.
    fn end(&mut self, id: &str) {
        std::fs::write(self.tab_of(id).cwd.join("stop"), "").unwrap();
        until(self.engine(), "the end", |e| {
            e.log.session(id).unwrap().ended()
        });
    }
    fn deliver(&mut self, id: &str, attempt: &str) -> DeliveryResult {
        let delivery = Delivery {
            message: format!("m-{attempt}"),
            session: id.into(),
            attempt: attempt.into(),
            text: "first".into(),
            seen: None,
        };
        self.engine().deliver(&delivery).unwrap()
    }
    /// Types a message into the tab. Returns what the agent's prompt shows of it.
    fn types(&mut self, id: &str, attempt: &str) -> String {
        let typing = DeliveryResult::Busy {
            state: BusyState::Typing,
        };
        assert_eq!(self.deliver(id, attempt), typing, "{}", self.journal());
        marked(attempt)
    }
    /// Whether the text of this attempt had the assignment in it.
    fn was_typed_in_full(&self, id: &str, attempt: &str) -> bool {
        let [opening, closing] = markers(attempt);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let typed = std::fs::read(self.tab_of(id).cwd.join("typed")).unwrap_or_default();
            let typed = String::from_utf8_lossy(&typed).into_owned();
            let text = typed
                .split_once(&opening)
                .and_then(|(_, t)| t.split_once(&closing));
            if let Some((text, _)) = text {
                return text.contains(RULES);
            }
            assert!(
                Instant::now() < deadline,
                "{attempt} was not typed: {typed}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn transcript(&self, conversation: &str) -> PathBuf {
        let project = self.state.join("config/projects/project");
        project.join(format!("{conversation}.jsonl"))
    }
    /// The hook of a process in the family. Returns the context that it gets.
    fn hook(&mut self, agent: &str, event: &str, conversation: &str, more: &str) -> String {
        let caller = self.family.process(&format!("{agent}'s hook"));
        let transcript = self.transcript(conversation);
        let (key, value) = match event {
            "SessionStart" => ("source", more.into()),
            "UserPromptSubmit" => ("prompt", more.into()),
            "Stop" => ("background_tasks", serde_json::json!([])),
            _ => panic!("no test sends {event}"),
        };
        let payload = serde_json::json!({
            "hook_event_name": event,
            "session_id": conversation,
            "transcript_path": transcript,
            key: value,
        });
        let payload = serde_json::to_vec(&payload).unwrap();
        let engine = self.engine();
        let answer = engine
            .hook(Some(caller), Harness::Claude, event, &payload)
            .unwrap();
        engine.answered(&answer).unwrap();
        answer.output.unwrap_or_default()
    }
    fn prompt(&mut self, agent: &str, conversation: &str, prompt: &str) -> String {
        self.hook(agent, "UserPromptSubmit", conversation, prompt)
    }
    /// Does it, and returns whether onod refused a hook meanwhile.
    fn refuses(&mut self, f: impl FnOnce(&mut Self) -> String) -> bool {
        let before = self.journal().len();
        let context = f(self);
        let refused = self.journal()[before..].contains("refused a ");
        assert!(
            !refused || context.is_empty(),
            "a refused hook got {context}"
        );
        refused
    }
    /// The session in the first tab is moved, and takes a delivery.
    fn moved_and_tied(sessions: Vec<Kin>) -> Self {
        let mut host = Self::start(true, sessions);
        host.hook("s", "SessionStart", OLD, "startup");
        let prompt = host.types("s", "first");
        host.prompt("copy", COPY, &prompt);
        assert_eq!(
            host.deliver("s", "first"),
            DeliveryResult::Delivered,
            "{}",
            host.journal()
        );
        host.turn("s");
        host
    }
    /// Claude Code's own record of a move, and what the copy wrote since.
    fn saves(&self, conversation: &str, moved_from: &str, transcript: Option<&str>) {
        let job = self.state.join("config/jobs").join(&conversation[..8]);
        std::fs::create_dir_all(&job).unwrap();
        let state = serde_json::json!({
            "sessionId": conversation,
            "movedFromSessionId": moved_from,
        });
        std::fs::write(job.join("state.json"), state.to_string()).unwrap();
        if let Some(text) = transcript {
            let path = self.transcript(conversation);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }
    /// The conversation that a resume of this session opens.
    fn resumes(&mut self, id: &str) -> Result<String, String> {
        let mut open = self.tab_of("another");
        open.resumed_from = Some(id.into());
        let found = self.engine().resumed(&open)?;
        Ok(found.expect("an old session was named").id)
    }
}
fn markers(attempt: &str) -> [String; 2] {
    let ids = serde_json::json!([format!("m-{attempt}"), attempt]).to_string();
    let hash = Sha256::digest(ids.as_bytes());
    let tag: String = hash[..6].iter().map(|byte| format!("{byte:02x}")).collect();
    [format!("[ono {tag}]"), format!("[/ono {tag}]")]
}
fn marked(attempt: &str) -> String {
    let [opening, closing] = markers(attempt);
    format!("{opening}\nfirst\n{closing}")
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_moved_session_confirms_deliveries_and_keeps_its_assignment() {
    for daemon_is_below in [true, false] {
        let mut host = Host::start(daemon_is_below, vec![hosted("copy", vec![])]);
        host.hook("s", "SessionStart", OLD, "startup");
        // The assignment came with the start. A compaction in the copy went unheard.
        let refused = host.refuses(|h| h.hook("copy", "SessionStart", COPY, "compact"));
        assert!(refused, "nothing ties the copy yet");

        let prompt = host.types("s", "first");
        assert!(!host.was_typed_in_full("s", "first"));
        let context = host.prompt("copy", COPY, &prompt);
        assert_eq!(
            host.deliver("s", "first"),
            DeliveryResult::Delivered,
            "daemon below the tab: {daemon_is_below}\n{}",
            host.journal()
        );
        assert!(context.contains(RULES), "the copy may have lost it");
        assert_eq!(host.conversation("s"), Some(COPY));
        host.turn("s");

        let prompt = host.types("s", "second");
        assert!(!host.was_typed_in_full("s", "second"));
        assert_eq!(
            host.prompt("copy", COPY, &prompt),
            "",
            "it has the assignment"
        );
        assert_eq!(host.deliver("s", "second"), DeliveryResult::Delivered);
        host.turn("s");

        let context = host.hook("copy", "SessionStart", COPY, "compact");
        assert!(context.contains(RULES), "a compaction loses it");
        assert!(!host.refuses(|h| h.hook("copy", "Stop", COPY, "")));
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_agent_that_another_one_started_never_takes_its_place() {
    let sessions = vec![
        hosted("copy", nested()),
        hosted("job", vec![]),
        hosted("another", vec![]),
    ];
    let mut host = Host::start(true, sessions);
    host.hook("s", "SessionStart", OLD, "startup");
    // `claude --bg` is a session of the daemon too, and says that it is new.
    host.hook("job", "SessionStart", OTHER, "startup");
    let text = host.types("s", "first");
    let mut started = NESTED.to_vec();
    started.push("job");
    for agent in &started {
        let refused = host.refuses(|h| h.prompt(agent, OTHER, &text));
        assert!(
            refused,
            "{agent} was given the text while it was being typed"
        );
        assert_eq!(host.conversation("s"), Some(OLD), "{agent}");
    }
    host.prompt("copy", COPY, &text);
    assert_eq!(
        host.deliver("s", "first"),
        DeliveryResult::Delivered,
        "{}",
        host.journal()
    );

    // The agent has the text now, and can give it to anybody.
    started.push("another");
    for agent in started {
        for prompt in [&text, "a task without a marker"] {
            // As with `claude -p --continue`.
            for conversation in [OTHER, COPY] {
                let refused = host.refuses(|h| h.prompt(agent, conversation, prompt));
                assert!(refused, "{agent} {conversation}: {prompt}");
            }
        }
        for event in ["SessionStart", "Stop"] {
            let refused = host.refuses(|h| h.hook(agent, event, COPY, "compact"));
            assert!(refused, "{agent}: {event}");
        }
    }
    assert_eq!(host.conversation("s"), Some(COPY));
    assert!(!host.refuses(|h| h.hook("copy", "Stop", COPY, "")));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn two_tabs_with_moved_sessions_of_one_daemon_keep_them_apart() {
    let sessions = vec![hosted("copy", vec![]), hosted("other", vec![])];
    let mut host = Host::start(true, sessions);
    host.open("t");
    let to_s = host.types("s", "first");
    let to_t = host.types("t", "second");
    host.prompt("other", OTHER, &to_t);
    host.prompt("copy", COPY, &to_s);
    for (id, attempt, conversation) in [("s", "first", COPY), ("t", "second", OTHER)] {
        let delivered = host.deliver(id, attempt);
        assert_eq!(delivered, DeliveryResult::Delivered, "{}", host.journal());
        assert_eq!(host.conversation(id), Some(conversation));
        host.turn(id);
    }
    // Neither takes the prompt that the other one has had.
    assert!(host.refuses(|h| h.prompt("copy", COPY, &to_t)));
    for (id, conversation) in [("s", COPY), ("t", OTHER)] {
        assert_eq!(host.conversation(id), Some(conversation));
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_moved_session_that_another_tab_opens_is_that_tabs() {
    let mut host = Host::moved_and_tied(vec![hosted("copy", vec![])]);
    host.open("t");
    let prompt = host.types("t", "second");
    host.prompt("copy", COPY, &prompt);
    assert_eq!(
        host.deliver("t", "second"),
        DeliveryResult::Delivered,
        "{}",
        host.journal()
    );
    assert_eq!(host.conversation("t"), Some(COPY));
    host.turn("t");
    // Its hooks are about the other session now.
    host.end("t");
    assert!(host.refuses(|h| h.hook("copy", "Stop", COPY, "")));
}

/// The daemon stops an idle session, and starts it again when somebody opens it.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_moved_session_that_the_daemon_started_again_gets_its_assignment_again() {
    let sessions = vec![hosted("copy", vec![]), hosted("later", vec![])];
    let mut host = Host::moved_and_tied(sessions);
    assert!(host.refuses(|h| h.hook("later", "SessionStart", COPY, "resume")));
    let prompt = host.types("s", "second");
    let context = host.prompt("later", COPY, &prompt);
    assert_eq!(host.deliver("s", "second"), DeliveryResult::Delivered);
    assert!(context.contains(RULES), "a compaction went unheard");
    host.turn("s");
    assert!(!host.refuses(|h| h.hook("later", "Stop", COPY, "")));
    assert!(host.refuses(|h| h.hook("copy", "Stop", COPY, "")));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn the_tabs_own_agent_takes_its_session_back() {
    let mut host = Host::moved_and_tied(vec![hosted("copy", vec![])]);
    assert!(!host.refuses(|h| h.prompt("copy", COPY, "a person's")));
    host.turn("s");
    let context = host.prompt("s", OLD, "back in the old conversation");
    assert!(
        context.contains(RULES),
        "nobody knows what the old one still holds"
    );
    assert_eq!(host.conversation("s"), Some(OLD));
    assert!(host.refuses(|h| h.prompt("copy", COPY, "a person's")));
    assert_eq!(host.conversation("s"), Some(OLD));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_moved_session_stays_known_when_onod_restarts() {
    let mut host = Host::moved_and_tied(vec![hosted("copy", nested())]);
    host.restart();
    let context = host.hook("copy", "SessionStart", COPY, "compact");
    assert!(context.contains(RULES), "{}", host.journal());
    for agent in NESTED {
        assert!(host.refuses(|h| h.prompt(agent, COPY, "a task")), "{agent}");
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_resume_opens_the_conversation_that_went_on() {
    let turn = Some("{}\n");
    let moved = |host: &mut Host| {
        host.hook("copy", "SessionStart", COPY, "fork");
    };
    // A delivery told.
    let mut host = Host::moved_and_tied(vec![hosted("copy", vec![])]);
    host.end("s");
    assert_eq!(host.resumes("s").as_deref(), Ok(COPY));

    // Only the move itself did. The tab can end before its hook, as with `/background`.
    for ends_first in [false, true] {
        for (transcript, expected) in [(turn, COPY), (Some(""), OLD), (None, OLD)] {
            let mut host = Host::start(true, vec![hosted("copy", vec![])]);
            host.hook("s", "SessionStart", OLD, "startup");
            host.saves(COPY, OLD, transcript);
            if ends_first {
                host.end("s");
            }
            assert!(host.refuses(|h| h.hook("copy", "SessionStart", COPY, "fork")));
            if !ends_first {
                assert_eq!(host.conversation("s"), Some(OLD), "a note is no tie");
                host.end("s");
            }
            let what = format!("ends first: {ends_first}, transcript: {transcript:?}");
            assert_eq!(host.resumes("s").as_deref(), Ok(expected), "{what}");
        }
    }

    // The person went back to the old one.
    for (event, more) in [
        ("UserPromptSubmit", "a person's"),
        ("SessionStart", "compact"),
    ] {
        let mut host = Host::start(true, vec![hosted("copy", vec![])]);
        host.hook("s", "SessionStart", OLD, "startup");
        host.saves(COPY, OLD, turn);
        moved(&mut host);
        host.hook("s", event, OLD, more);
        host.end("s");
        assert_eq!(host.resumes("s").as_deref(), Ok(OLD), "{event}");
    }

    // A nested agent says that it is a copy.
    let mut host = Host::start(true, vec![hosted("copy", nested())]);
    host.hook("s", "SessionStart", OLD, "startup");
    host.saves(OTHER, OLD, turn);
    for agent in NESTED {
        host.hook(agent, "SessionStart", OTHER, "fork");
    }
    // No conversation has such an ID, though there are files where it leads.
    let outside = "../../../x";
    host.saves(outside, OLD, turn);
    host.hook("copy", "SessionStart", outside, "fork");
    host.end("s");
    assert_eq!(host.resumes("s").as_deref(), Ok(OLD));
}

/// A tab that only shows a session that still runs says nothing until it gets a prompt.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_resumed_session_without_a_hook_is_resumed_like_the_one_before_it() {
    let mut host = Host::start(true, vec![hosted("copy", vec![])]);
    host.hook("s", "SessionStart", OLD, "startup");
    host.saves(COPY, OLD, Some("{}\n"));
    host.hook("copy", "SessionStart", COPY, "fork");
    host.end("s");
    let own = host.family.process("t");
    let mut before = "s".to_owned();
    for id in ["t", "u"] {
        let mut open = host.tab_of("s");
        std::fs::remove_file(open.cwd.join("stop")).unwrap();
        open.resumed_from = Some(before);
        let engine = host.engine();
        let command = command(id, &format!("open {id}"), Action::Open(Box::new(open)));
        let work = work(engine, &command).run();
        engine.complete(work).unwrap();
        engine.roots.insert(id.into(), own);
        std::fs::write(host.tab_of("s").cwd.join("stop"), "").unwrap();
        until(host.engine(), "the end", |e| {
            e.log.session(id).unwrap().ended()
        });
        assert_eq!(host.resumes(id).as_deref(), Ok(COPY), "{id}");
        before = id.into();
    }
}

/// A job of the old conversation can end after the move, for example.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn what_the_tabs_own_agent_still_finishes_changes_nothing() {
    let mut host = Host::moved_and_tied(vec![hosted("copy", vec![])]);
    let news = "<task-notification>done</task-notification>";
    for (event, more) in [("Stop", ""), ("UserPromptSubmit", news)] {
        assert!(host.refuses(|h| h.hook("s", event, OLD, more)), "{event}");
        assert_eq!(host.conversation("s"), Some(COPY), "{event}");
    }
    assert!(!host.refuses(|h| h.hook("copy", "Stop", COPY, "")));
    host.end("s");
    assert_eq!(host.resumes("s").as_deref(), Ok(COPY));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_move_is_noted_for_the_last_session_that_had_the_conversation() {
    for ends_first in [false, true] {
        let mut host = Host::start(true, vec![hosted("copy", vec![])]);
        host.hook("s", "SessionStart", OLD, "startup");
        host.end("s");
        host.open_after("t", Some("s"));
        host.hook("t", "SessionStart", OLD, "resume");
        host.saves(COPY, OLD, Some("{}\n"));
        if ends_first {
            host.end("t");
        }
        host.hook("copy", "SessionStart", COPY, "fork");
        if !ends_first {
            host.end("t");
        }
        assert_eq!(host.resumes("t").as_deref(), Ok(COPY), "{ends_first}");
        assert_eq!(host.resumes("s").as_deref(), Ok(OLD), "{ends_first}");
    }
}

/// A person can send a prompt again that the conversation had in an earlier tab.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn the_marker_of_an_ended_session_is_no_other_tabs() {
    let mut host = Host::moved_and_tied(vec![hosted("copy", vec![])]);
    host.end("s");
    host.open("t");
    let prompt = host.types("t", "second");
    host.prompt("copy", COPY, &prompt);
    host.turn("t");
    assert!(!host.refuses(|h| h.prompt("copy", COPY, &marked("first"))));
}
