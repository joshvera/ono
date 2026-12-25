//! `ono local` with the real server, as `build:local` makes it, and the real onod. Only `sudo` and
//! launchd are not theirs: the files belong to this user instead of root, and the server is
//! a child of the test. Needs Node and `pnpm install`. Nothing leaves this machine.
use super::{
    grants::tests::{lines, name},
    *,
};
use onod::{
    config::HistoryExport,
    daemon::Daemon,
    decision::{Decisions, Restarts},
    engine::Settings,
    worker::WorkerStatus,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    fs,
    net::TcpListener,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::{Child, Stdio},
    sync::{
        LazyLock, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Made once for all tests here. It stays in `target`.
static BUILD: LazyLock<PathBuf> = LazyLock::new(|| {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let directory = root.join("target/ono-local-test");
    let status = Command::new("node")
        .arg(root.join("packages/ono-worker/scripts/build-local.mjs"))
        .arg(&directory)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "`pnpm install` has what it needs");
    directory
});

/// A computer of its own: a state directory, files of an administrator, and a server.
struct Computer {
    root: PathBuf,
    place: Place,
    port: Port,
    server: RefCell<Option<Child>>,
    has_password: Cell<bool>,
    /// What the person says when asked for it.
    approves: Cell<bool>,
    said: RefCell<String>,
    /// Last, so that everything has ended before the next one begins.
    _turn: MutexGuard<'static, ()>,
}

impl Computer {
    fn new() -> Self {
        let turn = crate::alone();
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        // Short, since a socket's path has to be.
        let root = PathBuf::from(format!("/tmp/ono-local-{}-{next}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let me = fs::metadata(&root).unwrap().uid();
        Self {
            place: Place {
                state: root.join("state"),
                grants: AdminFile::at(root.join("etc/1.local.json"), me),
                approvals: Approvals::at(root.join("etc/1.json"), me),
            },
            root,
            port: free_port(),
            server: RefCell::new(None),
            has_password: Cell::new(true),
            approves: Cell::new(true),
            said: RefCell::default(),
            _turn: turn,
        }
    }

    fn options(&self) -> Init {
        Init {
            from: Some(BUILD.clone()),
            host: Some(HostName::try_from("mac".to_owned()).unwrap()),
            port: Some(self.port),
            replace_link: false,
        }
    }
    /// Set up, and the token that was shown for agents.
    fn ready() -> (Self, String) {
        let computer = Self::new();
        init(&computer.place, &computer, computer.options()).unwrap();
        let token = computer.shown();
        up(&computer.place, &computer).unwrap();
        (computer, token)
    }
    /// The last token that was shown.
    fn shown(&self) -> String {
        let said = self.said.borrow();
        let token = said.split_whitespace().rfind(|w| w.starts_with("ono_"));
        token.unwrap().to_owned()
    }

    fn onod(&self) -> Daemon {
        Daemon::start(Settings {
            state: self.place.state.clone(),
            rex: self.root.join("no-rex.sock"),
            placeholder: vec!["/usr/bin/true".into()],
            approvals: self.place.approvals.clone(),
            decisions: Decisions::at(self.root.join("etc/1.settle.json"), u32::MAX),
            restarts: Restarts::at(self.root.join("etc/1.restart.json"), u32::MAX),
        })
        .unwrap()
    }
    fn until_connected(&self) {
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            let mut onod = Client::connect(&State(self.place.state.clone())).unwrap();
            let Response::Status { status } = onod.ask(&Request::Status).unwrap() else {
                panic!("no status");
            };
            if let WorkerStatus::Connected { worker, host } = &status.worker {
                assert_eq!(*worker, format!("http://127.0.0.1:{}", self.port));
                assert_eq!(host, "mac");
                return;
            }
            assert!(Instant::now() < deadline, "{:?}", status.worker);
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// The status of an MCP call, and its answer.
    fn call(&self, token: &str, tool: &str, arguments: &Value) -> (u16, Value) {
        let params = json!({"name": tool, "arguments": arguments});
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params});
        let output = Command::new("curl")
            .args(["-sS", "--max-time", "30", "-w", "\n%{http_code}"])
            .args(["-H", &format!("authorization: Bearer {token}")])
            .args(["-H", "content-type: application/json"])
            .args(["--data-binary", &body.to_string()])
            .arg(format!("http://127.0.0.1:{}/mcp", self.port))
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let (answer, status) = text.rsplit_once('\n').unwrap();
        let answer: Value = serde_json::from_str(answer).unwrap();
        (
            status.parse().unwrap(),
            answer["result"]["structuredContent"].clone(),
        )
    }
    /// The status of what only the person may read.
    fn view(&self, token: &str) -> String {
        let output = Command::new("curl")
            .args(["-sS", "-o", "/dev/null", "-w", "%{http_code}"])
            .args(["-H", &format!("authorization: Bearer {token}")])
            .arg(format!("http://127.0.0.1:{}/api/view", self.port))
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    }
    fn projects(&self, token: &str) -> usize {
        let (status, answer) = self.call(token, "projects_list", &json!({}));
        assert_eq!(status, 200);
        answer["projects"].as_array().unwrap().len()
    }

    fn passkey(&self, as_name: &str, line: &str) -> Passkey {
        Passkey::parse(name(as_name), line).unwrap()
    }
    fn offered(&self, page: Port) -> usize {
        match server::health(self.port, page) {
            Health::Ready(ids) => ids.len(),
            other => panic!("{other:?}"),
        }
    }
    fn is_good(&self) -> bool {
        let checks = checks_at(&self.place);
        checks.len() == 2 && checks.iter().all(|(_, ok)| *ok)
    }
}

impl Machine for Computer {
    fn asks_for_a_password(&self) -> Result<(), String> {
        let refusal = Err("no password".into());
        if self.has_password.get() {
            Ok(())
        } else {
            refusal
        }
    }
    fn as_administrator(&self, command: &[String]) -> Result<(), String> {
        if !self.approves.get() {
            return Err("declined".into());
        }
        let status = Command::new(&command[0]).args(&command[1..]).status();
        assert!(status.unwrap().success());
        Ok(())
    }
    fn keeps_running(&self) -> Result<bool, String> {
        Ok(self.server.borrow().is_some())
    }
    fn is_current(&self) -> Result<bool, String> {
        self.keeps_running()
    }
    fn start(&self) -> Result<(), String> {
        self.stop()?;
        let log = fs::File::options()
            .create(true)
            .append(true)
            .open(self.place.log())
            .unwrap();
        let mut server = self.place.server()?;
        let server = server.stdout(log.try_clone().unwrap()).stderr(log).spawn();
        *self.server.borrow_mut() = Some(server.unwrap());
        Ok(())
    }
    fn restart(&self) -> Result<(), String> {
        self.start()
    }
    fn stop(&self) -> Result<bool, String> {
        let Some(mut server) = self.server.borrow_mut().take() else {
            return Ok(false);
        };
        server.kill().unwrap();
        server.wait().unwrap();
        Ok(true)
    }
    fn say(&self, text: &str) {
        self.said.borrow_mut().push_str(&format!("{text}\n"));
    }
}

/// A server that the computer does not know of. It ends with the test, also if that fails.
struct ByHand(Child);
impl Drop for ByHand {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = self.stop();
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Of a running program, with its command line on macOS.
fn environment(pid: u32) -> String {
    if let Ok(bytes) = fs::read(format!("/proc/{pid}/environ")) {
        return String::from_utf8(bytes).unwrap();
    }
    let output = Command::new("/bin/ps")
        .args(["eww", "-o", "command=", "-p", &pid.to_string()])
        .output();
    String::from_utf8(output.unwrap().stdout).unwrap()
}

/// Free on both addresses of localhost.
fn free_port() -> Port {
    loop {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = Port::try_from(listener.local_addr().unwrap().port()).unwrap();
        drop(listener);
        if server::can_listen(port).is_ok() {
            return port;
        }
    }
}

#[test]
fn onod_agents_and_browsers_get_in_only_after_an_administrator_agreed() {
    let (computer, token) = Computer::ready();
    let place = &computer.place;
    let onod = computer.onod();
    computer.until_connected();
    assert!(computer.is_good());
    let project = json!({"name": "Kept"});
    assert_eq!(computer.call("wrong", "projects_create", &project).0, 401);
    assert_eq!(computer.call(&token, "projects_create", &project).0, 200);
    // workerd takes settings from its environment, so it gets nothing from the person's shell.
    let pid = computer.server.borrow().as_ref().map(Child::id).unwrap();
    let environment = environment(pid);
    assert!(environment.contains("ONO_PASSKEYS=") && !environment.contains("PATH="));
    // Agents hold it, so it must not make a person of them.
    assert_eq!(computer.view(&token), "403");
    // Nobody but the person who was shown it has the token.
    let written = fs::read_to_string(place.grants.path()).unwrap();
    assert!(!written.contains(&token));

    // Two browsers here, and one behind a forward on another port.
    let own = lines(computer.port.number());
    let forward = free_port();
    let laptop = computer.passkey("laptop", &own[0]);
    computer.approves.set(false);
    assert!(allow(place, &computer, laptop.clone()).is_err());
    assert_eq!(computer.offered(computer.port), 0);
    computer.approves.set(true);
    allow(place, &computer, laptop.clone()).unwrap();
    assert!(computer.said.borrow().contains(&laptop.id.to_string()));
    allow(place, &computer, computer.passkey("windows", &own[1])).unwrap();
    let far = &lines(forward.number())[2];
    allow(place, &computer, computer.passkey("home", far)).unwrap();
    assert_eq!(computer.offered(computer.port), 2);
    assert_eq!(computer.offered(forward), 1);

    // Once more changes nothing, and a name means one thing.
    computer.approves.set(false);
    allow(place, &computer, computer.passkey("again", &own[0])).unwrap();
    let other = lines(1).remove(2).replace("HhvArD9N", "HhvArD9M");
    let taken = allow(place, &computer, computer.passkey("agents", &other));
    assert!(taken.unwrap_err().contains("ono local revoke agents"));
    assert!(super::token(place, &computer, name("laptop")).is_err());
    computer.approves.set(true);

    revoke(place, &computer, &name("laptop")).unwrap();
    assert_eq!(computer.offered(computer.port), 1);
    super::token(place, &computer, name("more")).unwrap();
    let more = computer.shown();
    assert_ne!(more, token);
    revoke(place, &computer, &name("agents")).unwrap();
    assert_eq!(computer.call(&token, "projects_list", &json!({})).0, 401);
    assert_eq!(computer.projects(&more), 1);
    assert!(revoke(place, &computer, &name("agents")).is_err());
    computer.until_connected();
    drop(onod);
}

#[test]
fn an_upgrade_keeps_everything_and_a_copy_of_the_data_for_the_way_back() {
    let (computer, token) = Computer::ready();
    let place = &computer.place;
    let project = json!({"name": "Kept"});
    assert_eq!(computer.call(&token, "projects_create", &project).0, 200);
    let grants = place.grants().unwrap();
    let link = Link::load(&place.state).unwrap();
    let copies = || {
        let entries = fs::read_dir(place.directory()).unwrap();
        let names = entries.map(|e| e.unwrap().file_name().into_string().unwrap());
        names
            .filter(|name| name.starts_with("data."))
            .collect::<Vec<_>>()
    };

    // The same version again. Nobody has to approve anything, since nothing changes for anyone.
    // That includes a person's no to the readers of transcripts.
    let state = State(place.state.clone());
    let no = Some(HistoryExport {
        viewer: false,
        mcp: false,
    });
    let mut config = state.load().unwrap();
    config.history = no;
    state.save(&config).unwrap();
    computer.approves.set(false);
    init(place, &computer, computer.options()).unwrap();
    assert_eq!((computer.projects(&token), copies().len()), (1, 0));
    assert_eq!(state.load().unwrap().history, no);

    let next = computer.root.join("next");
    fs::create_dir(&next).unwrap();
    for file in fs::read_dir(&*BUILD).unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), next.join(file.file_name())).unwrap();
    }
    let old = program::version(&BUILD).unwrap();
    fs::write(next.join("version.json"), r#"{"workerd":"2.0"}"#).unwrap();
    let upgrade = || Init {
        from: Some(next.clone()),
        ..Init::default()
    };
    init(place, &computer, upgrade()).unwrap();
    assert_eq!(program::version(&place.program()).unwrap(), "2.0");
    assert_eq!(computer.projects(&token), 1);
    let [copy] = &copies()[..] else {
        panic!("{:?}", copies());
    };
    assert!(copy.starts_with(&format!("data.{old}.")), "{copy}");
    assert_eq!(place.grants().unwrap(), grants);
    assert_eq!(Link::load(&place.state).unwrap(), link);

    // A build that is not whole changes nothing.
    fs::remove_file(next.join("web.json")).unwrap();
    assert!(init(place, &computer, upgrade()).is_err());
    assert_eq!(computer.projects(&token), 1);

    // The way back: the old program, and the data as it was before.
    assert_eq!(computer.call(&token, "projects_create", &project).0, 200);
    down(place, &computer).unwrap();
    init(place, &computer, computer.options()).unwrap();
    let data = place.directory().join("data");
    fs::remove_dir_all(&data).unwrap();
    fs::rename(place.directory().join(copy), data).unwrap();
    up(place, &computer).unwrap();
    assert_eq!(computer.projects(&token), 1);
}

#[test]
fn init_changes_nothing_unless_a_person_with_a_password_agrees() {
    let computer = Computer::new();
    let place = &computer.place;
    let refused = |options: Init| {
        let error = init(place, &computer, options).unwrap_err();
        assert!(!place.approvals.file().exists() && !place.grants.path().exists());
        assert_eq!(Link::load(&place.state).unwrap(), None);
        assert!(!place.program().exists());
        assert!(!computer.said.borrow().contains("ono_"));
        error
    };
    computer.approves.set(false);
    assert_eq!(refused(computer.options()), "declined");
    computer.approves.set(true);
    computer.has_password.set(false);
    assert_eq!(refused(computer.options()), "no password");
    computer.has_password.set(true);
    let nameless = Init {
        host: None,
        ..computer.options()
    };
    assert!(refused(nameless).contains("--host"));
    let empty = Init {
        from: Some(computer.root.clone()),
        ..computer.options()
    };
    assert!(refused(empty).contains("workerd is missing"));
    for (address, named) in [("127.0.0.1", "127.0.0.1:"), ("::1", "[::1]:")] {
        let port = free_port();
        let _other = TcpListener::bind((address, port.number())).unwrap();
        let taken = Init {
            port: Some(port),
            ..computer.options()
        };
        assert!(refused(taken).contains(&format!("cannot listen on {named}{port}")));
    }

    init(place, &computer, computer.options()).unwrap();
    // It links the machine, so it says what `ono link` does.
    let state = State(place.state.clone());
    assert!(computer.said.borrow().contains(&state.transcripts()));
    computer.has_password.set(false);
    let line = &lines(computer.port.number())[0];
    assert!(allow(place, &computer, computer.passkey("laptop", line)).is_err());
    assert!(super::token(place, &computer, name("more")).is_err());
    // Taking something back lets nobody in.
    revoke(place, &computer, &name("agents")).unwrap();
    assert_eq!(place.grants().unwrap().agents, []);
}

#[test]
fn a_machine_that_belongs_to_another_worker_leaves_it_only_when_told_to() {
    let computer = Computer::new();
    let place = &computer.place;
    let other = Link {
        worker: WorkerUrl::try_from("https://ono.test".to_owned()).unwrap(),
        host: HostName::try_from("linux".to_owned()).unwrap(),
        token: Token::random().unwrap(),
    };
    other.save(&place.state).unwrap();
    let text = serde_json::to_string(&Approval::from(&other)).unwrap();
    let write = admin::write(&[(place.approvals.file(), text)]).unwrap();
    computer.as_administrator(&write).unwrap();
    let error = init(place, &computer, computer.options()).unwrap_err();
    assert!(error.contains("https://ono.test"), "{error}");
    // The approval is there for onods with other state directories too.
    Link::remove(&place.state).unwrap();
    assert!(init(place, &computer, computer.options()).is_err());
    assert!(place.approvals.allow(&other));

    other.save(&place.state).unwrap();
    let replace = Init {
        host: None,
        replace_link: true,
        ..computer.options()
    };
    init(place, &computer, replace).unwrap();
    let link = Link::load(&place.state).unwrap().unwrap();
    assert_eq!(link.host.to_string(), "linux");
    assert!(place.approvals.allow(&link) && !place.approvals.allow(&other));

    // Its own server on another port is no other worker.
    let moved = free_port();
    let options = Init {
        port: Some(moved),
        ..Init::default()
    };
    init(place, &computer, options).unwrap();
    assert_eq!(place.approvals.worker(), Some(worker_of(moved)));
}

#[test]
fn a_list_that_an_agent_could_have_written_is_not_used() {
    let (computer, _) = Computer::ready();
    let place = &computer.place;
    let file = place.grants.path();
    let mode = |mode| fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o666);
    assert!(
        place
            .server()
            .unwrap_err()
            .contains("only an administrator")
    );
    assert!(checks_at(place).iter().any(|(_, ok)| !ok));
    mode(0o644);
    let mut foreign = place.clone();
    foreign.grants = AdminFile::at(file.into(), fs::metadata(file).unwrap().uid() + 1);
    assert!(foreign.server().is_err());
    assert!(init(&foreign, &computer, computer.options()).is_err());
    assert!(place.server().is_ok());
}

#[test]
fn a_server_that_ono_cannot_restart_is_not_said_to_have_the_new_list() {
    let (computer, token) = Computer::ready();
    let place = &computer.place;
    // As with `ono local run` in some tab.
    let by_hand = ByHand(computer.server.borrow_mut().take().unwrap());
    let error = revoke(place, &computer, &name("agents")).unwrap_err();
    assert!(error.contains("may still use the old one"), "{error}");
    assert_eq!(computer.projects(&token), 0);
    // Nor are its files changed under it.
    assert!(init(place, &computer, computer.options()).is_err());
    assert!(up(place, &computer).is_err());
    drop(by_hand);

    let line = &lines(computer.port.number())[0];
    allow(place, &computer, computer.passkey("laptop", line)).unwrap();
    assert!(computer.said.borrow().contains("ono local up"));
    up(place, &computer).unwrap();
    assert_eq!(computer.offered(computer.port), 1);
    assert_eq!(computer.call(&token, "projects_list", &json!({})).0, 401);
    // A second time does nothing, so no question is lost.
    let before = computer.server.borrow().as_ref().map(Child::id);
    up(place, &computer).unwrap();
    assert_eq!(computer.server.borrow().as_ref().map(Child::id), before);
    down(place, &computer).unwrap();
    assert!(down(place, &computer).is_err());
    assert!(!computer.is_good());
}

#[test]
fn a_key_that_the_worker_cannot_use_is_reported_and_can_be_taken_back() {
    let (computer, token) = Computer::ready();
    let place = &computer.place;
    // Whole, but no point of the curve. Only the worker sees that.
    let line = &lines(computer.port.number())[0];
    let (start, key) = line.rsplit_once(':').unwrap();
    let broken = format!("{start}:{}{}", &key[..40], "A".repeat(key.len() - 40));
    let error = allow(place, &computer, computer.passkey("broken", &broken)).unwrap_err();
    assert!(error.contains("nobody can sign in"), "{error}");
    assert!(error.contains("ono local revoke broken"), "{error}");
    assert!(!computer.is_good());
    assert_eq!(computer.projects(&token), 0);
    revoke(place, &computer, &name("broken")).unwrap();
    assert!(computer.is_good());
}
