#![allow(dead_code)]
//! Agents on a Rex server of their own, with private homes and a model
//! that runs here. Nothing reaches the default Rex server or anyone's settings.
use ono_harnesses::event::{BusyState, Delivery, DeliveryResult, Event, Harness, HostReport};
use onod::{
    daemon::Daemon,
    delivery::Session,
    engine::{Engine, HostCommand, Settings},
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs::{self, DirBuilder, File},
    io::{self, BufRead, BufReader},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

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
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Rig {
    daemon: Option<Daemon>,
    harness: Harness,
    path: String,
    rex: PathBuf,
    /// Where each session's tab is, for when onod does not run.
    panes: RefCell<BTreeMap<String, (String, String)>>,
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
                    "models": [{"id": "fake-1", "contextWindow": 200000, "maxTokens": 8000}],
                }}}),
            );
            write(
                &own.join("settings.json"),
                &json!({
                    "defaultProvider": "fake",
                    "defaultModel": "fake-1",
                    "retry": {"enabled": false},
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

    pub fn start_daemon(&mut self) {
        self.daemon = Some(Daemon::start(self.settings()).unwrap());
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
        }
    }

    pub fn stop_daemon(&mut self) {
        drop(self.daemon.take().unwrap());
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
        fs::write(self.root.0.join("hold"), "").unwrap();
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

    /// Codex asks the person about hooks that it has not seen before.
    pub fn trust_hooks(&self, id: &str) {
        assert!(self.screen(id).contains("2. Trust all and continue"));
        self.press(id, "down");
        self.press(id, "enter");
    }

    /// The state of the main record according to Rex, whether or not onod runs.
    pub fn status(&self, id: &str) -> String {
        let (session, block) = self.pane(id);
        let args = [
            "block",
            "call",
            "-s",
            &session,
            "-b",
            &block,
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

    /// The requests that the model got with `text` in them.
    pub fn asked(&self, text: &str) -> usize {
        let log = fs::read_to_string(self.root.0.join("requests.jsonl")).unwrap_or_default();
        log.lines().filter(|line| line.contains(text)).count()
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

    fn pane(&self, id: &str) -> (String, String) {
        let mut panes = self.panes.borrow_mut();
        let pane = panes.entry(id.to_owned()).or_insert_with(|| {
            let tab = self.session(id, |s| s.place().unwrap().tab.clone());
            let (session, block) = tab.split_once('/').unwrap();
            (session.to_owned(), block.to_owned())
        });
        pane.clone()
    }

    pub fn screen(&self, id: &str) -> String {
        let (session, block) = self.pane(id);
        let output = self.rex(&["capture", "-s", &session, "-b", &block]);
        String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned()
    }

    /// Presses a key as the person at the tab would.
    pub fn press(&self, id: &str, key: &str) {
        let (session, block) = self.pane(id);
        let output = self.rex(&["send-key", "-s", &session, "-b", &block, key]);
        assert!(output.status.success(), "{output:?}");
    }

    /// Types a prompt as the person at the tab would.
    pub fn say(&self, id: &str, text: &str) {
        let (session, block) = self.pane(id);
        let output = self.rex(&["send", "-s", &session, "-b", &block, text]);
        assert!(output.status.success(), "{output:?}");
        // Codex takes an Enter right behind fast typing for a part of a paste.
        std::thread::sleep(Duration::from_millis(500));
        self.press(id, "enter");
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

fn until<T>(what: &str, limit: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(Instant::now() < deadline, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
