#![allow(dead_code)]
//! Agents on a Rex server of their own, with private homes and a model
//! that runs here. Nothing reaches the default Rex server or anyone's settings.
pub mod cloud;
pub mod team;

use ono_harnesses::Moment;
use ono_harnesses::event::{
    Assignment, BusyState, Delivery, DeliveryResult, Event, Harness, HostReport, HostResult,
    Lifecycle, Outcome, Role,
};
use onod::{
    daemon::Daemon,
    decision::{Decisions, Restarts},
    delivery::Session,
    engine::{Action, Engine, HostCommand, Settings},
    ipc,
    worker::link::Approvals,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs::{self, DirBuilder, File},
    io::{self, BufRead, BufReader},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, client::IntoClientRequest};

pub const ONO: &str = env!("CARGO_BIN_EXE_ono");

/// A program that ends with the test.
struct Program(Child);
impl Drop for Program {
    fn drop(&mut self) {
        // Rex closes its tabs, and with them the agents, when it is asked to end.
        for signal in ["-CONT", "-TERM"] {
            let _ = Command::new("/bin/kill")
                .args([signal, &self.0.id().to_string()])
                .status();
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(self.0.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        // Codex's daemon outlives every tab, and its updater outlives a stop. They
        // run from their own copy in here, so nobody else's are meant.
        let ours = format!("{}/", self.0.display());
        let _ = Command::new("/usr/bin/pkill").args(["-f", &ours]).status();
        // They write to it until they have ended.
        for _ in 0..50 {
            if fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

pub fn mail(session: &str, attempt: &str, text: &str) -> Delivery {
    Delivery {
        message: format!("message of {attempt}"),
        session: session.into(),
        attempt: attempt.into(),
        text: text.into(),
        seen: None,
    }
}

/// A Rex app, as far as closing tabs goes. Rex undoes only what the same client closed.
pub struct App(WebSocket<UnixStream>);
impl App {
    pub fn attached_to(rig: &Rig, id: &str) -> Self {
        let socket = UnixStream::connect(&rig.rex).unwrap();
        let limit = Some(Duration::from_secs(5));
        socket.set_read_timeout(limit).unwrap();
        let mut request = "ws://rex/api/control".into_client_request().unwrap();
        let protocol = "rex.control.v1".parse().unwrap();
        request
            .headers_mut()
            .insert("sec-websocket-protocol", protocol);
        let mut app = Self(tungstenite::client(request, socket).unwrap().0);
        app.send(json!({"type": "hello", "api_revision": 31, "client": {
            "kind": "cli", "name": "person", "platform": "macos", "version": "0",
        }}));
        app.call("session.attach", json!({"session_id": rig.pane(id).0}));
        app
    }

    fn send(&mut self, message: Value) {
        self.0.send(Message::text(message.to_string())).unwrap();
    }

    pub fn call(&mut self, method: &str, payload: Value) -> Value {
        self.send(json!({"type": "request", "id": method, "method": method, "payload": payload}));
        loop {
            let message = self.0.read().unwrap();
            let Ok(text) = message.to_text() else {
                continue;
            };
            let message: Value = serde_json::from_str(text).unwrap_or_default();
            if message["type"] == "response" {
                assert!(message["error"].is_null(), "{method}: {message}");
                return message["payload"].clone();
            }
        }
    }

    /// Hides the tab, until Undo brings it back or a minute has passed.
    pub fn close(&mut self, (session, block): &Pane) {
        let blocks = self.call("session.list_blocks", json!({"session_id": session}));
        let mut blocks = blocks["blocks"].as_array().unwrap().iter();
        let window = &blocks.find(|b| b["block_id"] == *block).unwrap()["window_id"];
        let args = json!({"session_id": session, "window_id": window, "undoable": true});
        self.call("session.close_window", args);
    }

    pub fn undo(&mut self) {
        self.call("client.undo_close", json!({}));
    }
}

/// A Rex session and a block in it.
pub type Pane = (String, String);

pub struct Rig {
    daemon: Option<Daemon>,
    harness: Harness,
    path: String,
    rex: PathBuf,
    /// Where each session's tab is, for when onod does not run.
    panes: RefCell<BTreeMap<String, Pane>>,
    // In this order: what runs goes before the files it uses.
    server: Program,
    _model: Program,
    root: Directory,
}

pub fn name(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "claude",
        Harness::Codex => "codex",
        Harness::Agy => "agy",
        Harness::Pi => "pi",
    }
}

fn write(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

/// What a person would have set up: the model, and trust in the folder.
fn configure(harness: Harness, config: &Path, cwd: &Path, model: &str) {
    match harness {
        Harness::Claude => {
            write(
                &config.join(".claude.json"),
                &json!({
                    "hasCompletedOnboarding": true,
                    "theme": "dark",
                    "customApiKeyResponses": {"approved": ["e2e-key"], "rejected": []},
                    "projects": {cwd.to_str().unwrap(): {"hasTrustDialogAccepted": true}},
                }),
            );
            write(
                &config.join("settings.json"),
                &json!({"env": {"DISABLE_AUTOUPDATER": "1"}}),
            );
        }
        Harness::Codex => {
            let text = format!(
                // Not a real model, or Codex would first advertise a newer one.
                r#"model = "e2e-model"
model_provider = "fake"
check_for_update_on_startup = false
[model_providers.fake]
name = "fake"
base_url = "{model}/v1"
wire_api = "responses"
env_key = "E2E_KEY"
request_max_retries = 0
stream_max_retries = 0
[projects."{}"]
trust_level = "trusted"
"#,
                cwd.display()
            );
            fs::write(config.join("config.toml"), text).unwrap();
        }
        Harness::Agy => {
            let own = config.join(".gemini/antigravity-cli");
            write(
                &own.join("settings.json"),
                &json!({"modelProvider": "gemini", "trustedWorkspaces": [cwd]}),
            );
            write(
                &own.join("cache/onboarding.json"),
                &json!({"consumerOnboardingComplete": true, "onboardingComplete": true}),
            );
        }
        Harness::Pi => {
            let own = config.join(".pi/agent");
            write(
                &own.join("models.json"),
                &json!({"providers": {"fake": {
                    "baseUrl": model,
                    "api": "anthropic-messages",
                    "apiKey": "e2e-key",
                    "models": [
                        {"id": "fake-1", "contextWindow": 200000, "maxTokens": 8000},
                        {"id": "thinker", "contextWindow": 200000, "maxTokens": 64000, "reasoning": true},
                    ],
                }}}),
            );
            write(
                &own.join("settings.json"),
                &json!({
                    "defaultProvider": "fake",
                    "defaultModel": "fake-1",
                    "retry": {"enabled": false},
                    // Or the short conversations here would be too short for it.
                    "compaction": {"keepRecentTokens": 1},
                }),
            );
        }
    }
}

impl Rig {
    pub fn start(harness: Harness) -> Self {
        Self::with_agent(harness, None)
    }

    /// A program of our own runs in place of Claude Code. It uses
    /// the installed hooks and reports to Rex, but does what a test tells it to.
    pub fn scripted() -> Self {
        Self::with_agent(Harness::Claude, Some(include_str!("agent.mjs")))
    }

    fn with_agent(harness: Harness, script: Option<&str>) -> Self {
        // A socket's path must be short, so not in the usual temporary directory.
        let path = (0..)
            .map(|n| PathBuf::from(format!("/tmp/ono-e2e-{}-{n}", std::process::id())))
            .find(|dir| match DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => true,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
                Err(e) => panic!("creating the private directory: {e}"),
            })
            .unwrap();
        // agy and Claude Code compare folders by their real paths.
        let root = Directory(path.canonicalize().unwrap());
        let at = |name: &str| {
            let dir = root.0.join(name);
            fs::create_dir(&dir).unwrap();
            dir
        };
        let (bin, rex_home, config, cwd) = (at("bin"), at("rex"), at("config"), at("work"));
        let own_path = std::env::var("PATH").unwrap();
        if let Some(script) = script {
            let program = bin.join(name(harness));
            fs::write(&program, script).unwrap();
            fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
        }
        // agy replaces its own file when it finds an update.
        if harness == Harness::Agy {
            let agy = std::env::split_paths(&own_path)
                .map(|dir| dir.join("agy"))
                .find(|file| file.is_file())
                .expect("agy is not on the PATH");
            fs::copy(agy, bin.join("agy")).unwrap();
        }
        let path = format!("{}:{own_path}", bin.display());

        let mut model = Command::new("node")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/model.mjs"
            ))
            .arg(root.0.join("requests.jsonl"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = model.stdout.take().unwrap();
        let model = Program(model);
        let mut port = String::new();
        BufReader::new(output).read_line(&mut port).unwrap();
        let url = format!("http://127.0.0.1:{}", port.trim());
        configure(harness, &config, &cwd, &url);

        let rex = root.0.join("rex.sock");
        let server = Command::new("rex")
            .env_clear()
            .env("PATH", &path)
            .env("HOME", &rex_home)
            .env("SHELL", "/bin/sh")
            .env("LANG", "en_US.UTF-8")
            .env("ANTHROPIC_API_KEY", "e2e-key")
            .env("ANTHROPIC_BASE_URL", &url)
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .env("CLAUDE_CODE_MAX_RETRIES", "0")
            .env("E2E_KEY", "e2e-key")
            .env("GEMINI_API_KEY", "e2e-key")
            .env("GOOGLE_GEMINI_BASE_URL", &url)
            .env("PI_OFFLINE", "1")
            .current_dir(&rex_home)
            .args(["server", "run", "--restore=false", "--config", "/dev/null"])
            .arg("--state-dir")
            .arg(&rex_home)
            .arg("--listen")
            .arg(format!("unix://{}", rex.display()))
            .stdin(Stdio::null())
            .stderr(File::create(root.0.join("rex.log")).unwrap())
            .spawn()
            .unwrap();
        let server = Program(server);
        until("Rex to listen", Duration::from_secs(5), || {
            UnixStream::connect(&rex).ok()
        });

        let mut rig = Self {
            daemon: None,
            harness,
            path,
            rex,
            panes: RefCell::default(),
            server,
            _model: model,
            root,
        };
        rig.start_daemon();
        rig.write_starter(&config);
        let config = config.to_str().unwrap();
        let harness = name(harness);
        rig.ono_ok(&[
            "hooks",
            "install",
            "--harness",
            harness,
            "--config-dir",
            config,
        ]);
        rig
    }

    /// `start` runs the harness in a shell as it would for a person who has set up
    /// these directories.
    fn write_starter(&self, config: &Path) {
        let config = config.display();
        let own = match self.harness {
            Harness::Claude => format!("CLAUDE_CONFIG_DIR={config}"),
            Harness::Codex => format!("CODEX_HOME={config}"),
            Harness::Agy | Harness::Pi => format!("HOME={config}"),
        };
        let state = self.root.0.join("state");
        let script = format!(
            "#!/bin/sh\nexec env ONO_STATE={} {own} {} \"$@\"\n",
            state.display(),
            name(self.harness)
        );
        let starter = self.root.0.join("bin/start");
        fs::write(&starter, script).unwrap();
        fs::set_permissions(starter, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A tab with a shell, as a person opens one. No login shell, which would go back
    /// to the person's real home.
    pub fn shell(&self) -> Pane {
        let work = self.root.0.join("work");
        let args = ["new", "--json", "--shell=none", "--cwd"];
        let output =
            self.rex(&[&args[..], &[work.to_str().unwrap(), "--", "/bin/sh", "-i"]].concat());
        assert!(output.status.success(), "{output:?}");
        let session: Value = serde_json::from_slice(&output.stdout).unwrap();
        let session = session["session_id"].as_str().unwrap().to_owned();
        let output = self.rex(&["block", "ls", "-s", &session, "--json"]);
        let blocks: Value = serde_json::from_slice(&output.stdout).unwrap();
        let block = blocks["blocks"][0]["block_id"].as_str().unwrap().to_owned();
        let pane = (session, block);
        self.say_in(&pane, "echo HOME=$HOME");
        let home = format!("HOME={}", self.root.0.join("rex").display());
        until(
            "the shell with a private home",
            Duration::from_secs(10),
            || self.screen_of(&pane).contains(&home).then_some(()),
        );
        pane
    }

    /// The open session in this tab.
    pub fn session_in(&self, pane: &Pane) -> Option<String> {
        let sessions = self.with(|e| Ok(e.sessions()));
        let here = |tab: &String| tab.ends_with(&pane.1);
        let mut open = sessions.into_iter().filter(|s| !s.ended);
        open.find(|s| s.tab.as_ref().is_some_and(here))
            .map(|s| s.id)
    }

    /// Starts an agent in a shell by hand and waits until onod has found it.
    pub fn start_in(&self, pane: &Pane, args: &str) -> String {
        self.say_in(pane, &format!("start {args}"));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(id) = self.session_in(pane) {
                return id;
            }
            let late = Instant::now() > deadline;
            assert!(
                !late,
                "onod found no agent\n{}\n{}",
                self.journal(),
                self.screen_of(pane)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Does not wait for Rex, which may be stopped.
    pub fn launch_daemon(&mut self) {
        self.daemon = Some(Daemon::start(self.settings()).unwrap());
    }

    pub fn start_daemon(&mut self) {
        self.launch_daemon();
        // Until then every command is told that Rex is not connected.
        until("onod to connect", Duration::from_secs(10), || {
            let status = self.with(|e| Ok(e.status()));
            status.rex_error.is_none().then_some(())
        });
    }

    pub fn settings(&self) -> Settings {
        Settings {
            state: self.root.0.join("state"),
            rex: self.rex.clone(),
            placeholder: vec![ONO.into(), "placeholder".into()],
            approvals: Approvals::at(
                self.root.0.join("approval.json"),
                fs::metadata(&self.root.0).unwrap().uid(),
            ),
            decisions: Decisions::at(
                self.root.0.join("settle.json"),
                fs::metadata(&self.root.0).unwrap().uid(),
            ),
            restarts: Restarts::at(
                self.root.0.join("restart.json"),
                fs::metadata(&self.root.0).unwrap().uid(),
            ),
        }
    }

    pub fn stop_daemon(&mut self) {
        drop(self.daemon.take().unwrap());
    }

    /// Meanwhile no hook can reach onod, which goes on and does not hear of it.
    pub fn out_of_reach<T>(&self, f: impl FnOnce() -> T) -> T {
        let socket = ipc::socket(&self.settings().state);
        let away = socket.with_extension("away");
        fs::rename(&socket, &away).unwrap();
        let result = f();
        fs::rename(&away, &socket).unwrap();
        result
    }

    /// Rex keeps its connections but answers nothing, until it gets `CONT`.
    pub fn signal_rex(&self, signal: &str) {
        let status = Command::new("/bin/kill")
            .args([format!("-{signal}"), self.server.0.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// What the worker's connection will do.
    pub fn with<T>(&self, f: impl FnOnce(&mut Engine) -> io::Result<T>) -> T {
        self.daemon.as_ref().unwrap().with(f).unwrap()
    }

    pub fn command_from_worker(&self, command: &HostCommand) -> HostReport {
        let report = self.daemon.as_ref().unwrap().command(command).unwrap();
        report.expect("Rex answers")
    }

    /// What `agents_adopt` does here. The worker assigns nothing to an agent before that.
    pub fn adopt(&self, id: &str) {
        let command = HostCommand {
            request: format!("adopt {id}"),
            session: id.into(),
            action: Action::Adopt { label: None },
        };
        let HostReport::HostResult { result, .. } = self.command_from_worker(&command) else {
            panic!("no result");
        };
        assert_eq!(result, HostResult::Ok, "{}", self.explain(id));
    }

    /// A file in the folder that the agent works in.
    pub fn file(&self, name: &str) -> PathBuf {
        self.root.0.join("work").join(name)
    }

    /// The program that runs in place of the harness.
    pub fn agent(&self) -> PathBuf {
        self.root.0.join("bin").join(name(self.harness))
    }

    pub fn config(&self) -> PathBuf {
        self.root.0.join("config")
    }

    pub fn journal(&self) -> String {
        fs::read_to_string(self.root.0.join("state/onod.log")).unwrap_or_default()
    }

    /// What onod has written down about the opens and deletes it was asked for.
    pub fn requests(&self) -> String {
        fs::read_to_string(self.root.0.join("state/requests.json")).unwrap_or_default()
    }

    /// The real command, with the person's real `HOME`, whose directories it refuses.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(ONO);
        command
            .args(args)
            .env("PATH", &self.path)
            .env("ONO_STATE", self.root.0.join("state"))
            .env_remove("ONO_SOCKET")
            .current_dir(self.root.0.join("work"))
            .stdin(Stdio::null());
        command
    }

    pub fn ono(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    pub fn ono_ok(&self, args: &[&str]) -> String {
        let output = self.ono(args);
        assert!(
            output.status.success(),
            "ono {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    pub fn open(&self) -> String {
        let id = self.ono_ok(&["open", "--harness", name(self.harness)]);
        self.pane(&id);
        id
    }

    /// The model answers nothing from now on, so a turn goes on until it may.
    pub fn hold_model(&self) {
        self.hold_model_for("");
    }
    /// Only requests with this text in them wait.
    pub fn hold_model_for(&self, text: &str) {
        fs::write(self.root.0.join("hold"), text).unwrap();
    }
    /// Claude Code may start subagents, and `sleep` in a shell, without a question to the person.
    pub fn allow_jobs(&self) {
        let file = self.config().join("settings.json");
        let mut settings: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        settings["permissions"] = json!({
            "defaultMode": "default", "disableAutoMode": "disable",
            "allow": ["Bash(sleep:*)", "Agent", "Monitor", "mcp__slow__wait"],
        });
        fs::write(&file, settings.to_string()).unwrap();
    }
    /// Claude Code has the tool `mcp__slow__wait`, and lets a call of it go on in the
    /// background after a second. It ends with `end_mcp_task`.
    pub fn add_mcp_server(&self) {
        let set = |name: &str, change: &dyn Fn(&mut Value)| {
            let file = self.config().join(name);
            let mut value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            change(&mut value);
            fs::write(&file, value.to_string()).unwrap();
        };
        let program = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/mcp.mjs");
        set(".claude.json", &|all| {
            all["mcpServers"]["slow"] = json!({
                "type": "stdio", "command": "node", "args": [program, self.file("answer")], "alwaysLoad": true,
            });
        });
        set("settings.json", &|all| {
            all["env"]["CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS"] = json!("1000");
        });
    }
    /// Before that the model is not offered the tool, and calls nothing.
    pub fn until_mcp_server(&self, id: &str) {
        self.wait(id, "the MCP server", || {
            self.file("answer.offered").exists().then_some(())
        });
    }
    pub fn end_mcp_task(&self) {
        fs::write(self.file("answer"), "").unwrap();
    }
    /// The model of Codex or Claude Code calls this tool in its next answer. For Claude Code
    /// it can also be a list of answers, each a list of calls.
    pub fn call_tool(&self, call: &Value) {
        write(&self.root.0.join("call"), call);
    }
    /// What the model answers next: `usage`, `rate`, `drop`, `cut` or `ok`. The last one stays.
    pub fn answer_with(&self, answers: &[&str]) {
        write(&self.root.0.join("answers"), &json!(answers));
    }
    pub fn release_model(&self) {
        fs::remove_file(self.root.0.join("hold")).unwrap();
    }

    /// Repeats the delivery, as the worker does, until it is taken.
    pub fn deliver(&self, delivery: &Delivery) {
        let id = &delivery.session;
        let mut trusted = false;
        self.wait(id, "Delivered", || {
            match self.with(|e| e.deliver(delivery)) {
                DeliveryResult::Delivered => return Some(()),
                DeliveryResult::Busy {
                    state: BusyState::Unconfirmed | BusyState::Dirty,
                }
                | DeliveryResult::SessionEnded => panic!("{}", self.explain(id)),
                DeliveryResult::Busy {
                    state: BusyState::Blocked,
                } if self.harness == Harness::Codex && !trusted => {
                    trusted = true;
                    self.trust_hooks(id);
                }
                DeliveryResult::Busy { .. } => {}
            }
            None
        });
    }

    /// Waits for a rested agent, and gets it past Codex's question about new hooks.
    pub fn until_ready(&self, id: &str) {
        let mut trusted = self.harness != Harness::Codex;
        self.wait(id, "the agent to be ready", || {
            let blocked = self.session(id, |s| s.waiting_for()) == Some(BusyState::Blocked);
            if blocked && !trusted {
                trusted = true;
                self.trust_hooks(id);
            }
            self.session(id, |s| s.gate_open()).then_some(())
        });
    }

    /// A hook has its answer a moment before onod notes that. From then on a prompt
    /// is typed without the assignment.
    pub fn until_told(&self, id: &str) {
        self.wait(id, "the assignment to be noted", || {
            self.session(id, |s| s.context(&Moment::Prompt, false).is_none())
                .then_some(())
        });
    }

    /// Gives a worker instructions that only this revision has, and returns them.
    pub fn assign(&self, id: &str, revision: u32) -> String {
        self.assign_role(id, revision, Role::Worker)
    }
    pub fn assign_role(&self, id: &str, revision: u32, role: Role) -> String {
        let instructions = format!("Instructions {revision} of {id}.");
        let assignment = Assignment {
            role,
            project_id: Some("p1".into()),
            project_name: Some("Ono".into()),
            instructions: instructions.clone(),
            revision,
        };
        self.with(|e| e.assign(id, assignment));
        instructions
    }

    pub fn outcomes(&self, id: &str) -> Vec<Outcome> {
        let events = self.events(id).into_iter();
        let outcomes = events.filter_map(|e| match e.event {
            Lifecycle::TurnEnded { outcome, .. } => Some(outcome),
            _ => None,
        });
        outcomes.collect()
    }

    /// Waits until this many turns have ended, all of them well.
    pub fn turns(&self, id: &str, count: usize) {
        self.wait(id, "the turn to end", || {
            let ended = self.outcomes(id).len() >= count;
            (ended && self.session(id, |s| s.gate_open())).then_some(())
        });
        assert_eq!(self.outcomes(id), vec![Outcome::Completed; count]);
    }

    /// Codex asks the person about hooks that it has not seen before.
    pub fn trust_hooks(&self, id: &str) {
        assert!(self.screen(id).contains("2. Trust all and continue"));
        self.press(id, "down");
        self.press(id, "enter");
    }

    /// The state of the main record according to Rex, whether or not onod runs.
    pub fn status(&self, id: &str) -> String {
        self.status_in(&self.pane(id))
    }
    pub fn status_in(&self, (session, block): &Pane) -> String {
        let args = [
            "block",
            "call",
            "-s",
            session,
            "-b",
            block,
            "program_status",
            "{}",
        ];
        let output = self.rex(&args);
        assert!(output.status.success(), "{output:?}");
        let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
        let records = reply["records"].as_array().unwrap();
        let main = records.iter().find(|r| r["id"].is_null());
        main.map_or_else(String::new, |r| r["state"].as_str().unwrap().to_owned())
    }

    pub fn until_status(&self, id: &str, state: &str) {
        until(state, Duration::from_secs(30), || {
            (self.status(id) == state).then_some(())
        });
    }

    pub fn session<T>(&self, id: &str, f: impl FnOnce(&Session) -> T) -> T {
        self.with(|engine| engine.log().session(id).map(f))
    }

    pub fn events(&self, id: &str) -> Vec<Event> {
        self.session(id, |s| s.events().iter().cloned().collect())
    }

    pub fn harness(&self) -> Harness {
        self.harness
    }

    /// Whether the agent has had this text in front of it.
    pub fn received(&self, text: &str) -> bool {
        let seen = fs::read_to_string(self.file("agent.jsonl")).unwrap_or_default();
        self.asked(text) > 0 || seen.contains(text)
    }

    /// The requests that the model got with `text` in them.
    pub fn asked(&self, text: &str) -> usize {
        let log = fs::read_to_string(self.root.0.join("requests.jsonl")).unwrap_or_default();
        log.lines().filter(|line| line.contains(text)).count()
    }

    /// For when onod is down.
    pub fn wait_for_model(&self, text: &str) {
        until(text, Duration::from_secs(30), || {
            (self.asked(text) > 0).then_some(())
        });
    }

    pub fn wait_for_requests(&self, more_than: usize) {
        until("another request", Duration::from_secs(30), || {
            (self.asked("") > more_than).then_some(())
        });
    }

    /// The agent's own request with this prompt. Smaller ones ask for a title.
    pub fn request_of(&self, prompt: &str) -> String {
        let log = fs::read_to_string(self.root.0.join("requests.jsonl")).unwrap_or_default();
        let asked = log.lines().filter(|line| line.contains(prompt));
        asked.max_by_key(|l| l.len()).unwrap_or_default().to_owned()
    }

    /// How often the request with this prompt has `text`.
    pub fn in_request_of(&self, prompt: &str, text: &str) -> usize {
        self.request_of(prompt).matches(text).count()
    }

    pub fn rex(&self, args: &[&str]) -> Output {
        Command::new("rex")
            .env_clear()
            .env("PATH", &self.path)
            .env("HOME", self.root.0.join("rex"))
            .arg("--autostart=false")
            .arg("-S")
            .arg(format!("unix://{}", self.rex.display()))
            .args(args)
            .output()
            .unwrap()
    }

    pub fn pane(&self, id: &str) -> Pane {
        let mut panes = self.panes.borrow_mut();
        let pane = panes.entry(id.to_owned()).or_insert_with(|| {
            let tab = self.session(id, |s| s.place().unwrap().tab.clone());
            let (session, block) = tab.split_once('/').unwrap();
            (session.to_owned(), block.to_owned())
        });
        pane.clone()
    }

    /// Sends a signal to the program that Rex started in the tab.
    pub fn signal(&self, id: &str, signal: &str) {
        let (session, block) = self.pane(id);
        let args = [
            "block", "call", "-s", &session, "-b", &block, "process", "{}",
        ];
        let output = self.rex(&args);
        let process: Value = serde_json::from_slice(&output.stdout).unwrap();
        let pid = process["child"]["pid"].as_u64().expect("a root process");
        let kill = Command::new("/bin/kill")
            .args([signal, &pid.to_string()])
            .status();
        assert!(kill.unwrap().success());
    }

    /// Sends a signal to an agent that a person started, and not to its shell.
    pub fn signal_agent(&self, id: &str, signal: &str) {
        let agent = self.session(id, |s| s.by_hand()).unwrap();
        let kill = Command::new("/bin/kill")
            .args([signal, &agent.pid.to_string()])
            .status();
        assert!(kill.unwrap().success());
    }

    pub fn screen(&self, id: &str) -> String {
        self.screen_of(&self.pane(id))
    }
    pub fn screen_of(&self, (session, block): &Pane) -> String {
        let output = self.rex(&["capture", "-s", session, "-b", block]);
        String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned()
    }

    /// Presses a key as the person at the tab would.
    pub fn press(&self, id: &str, key: &str) {
        self.press_in(&self.pane(id), key);
    }
    pub fn press_in(&self, (session, block): &Pane, key: &str) {
        let output = self.rex(&["send-key", "-s", session, "-b", block, key]);
        assert!(output.status.success(), "{output:?}");
    }

    /// Types a prompt as the person at the tab would.
    pub fn say(&self, id: &str, text: &str) {
        self.say_in(&self.pane(id), text);
    }
    pub fn say_in(&self, pane: &Pane, text: &str) {
        let (session, block) = pane;
        let output = self.rex(&["send", "-s", session, "-b", block, text]);
        assert!(output.status.success(), "{output:?}");
        // Codex takes an Enter right behind fast typing for a part of a paste.
        std::thread::sleep(Duration::from_millis(500));
        self.press_in(pane, "enter");
    }

    /// Everything there is to see when a test has to give up.
    pub fn explain(&self, id: &str) -> String {
        let journal = self.journal();
        let session = self.session(id, |s| {
            format!(
                "slot {:?}, waiting for {:?}, records {:?}, events {:#?}",
                s.slot(),
                s.waiting_for(),
                s.records(),
                s.events()
            )
        });
        format!(
            "{session}\n--- onod\n{journal}\n--- screen\n{}",
            self.screen(id)
        )
    }

    pub fn wait<T>(&self, id: &str, what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(value) = f() {
                return value;
            }
            assert!(
                Instant::now() < deadline,
                "waited too long for {what}\n{}",
                self.explain(id)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

pub fn until<T>(what: &str, limit: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(Instant::now() < deadline, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
