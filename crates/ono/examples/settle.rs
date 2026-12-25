//! For specs/settle.spock: the real onod and the real "ono settle", without Rex, sudo or /etc.
//! drive/settle.mjs starts it, and has the worker and the wire between the two.
//!
//! "settle daemon" runs onod and does what it reads, a line each. "settle ono" is one "ono settle".
//! An administrator is played: whoever answers PASSWORD with "yes" on stdin. The command then runs as this
//! user, who owns the directory that stands for /etc/ono-sendai.
#[allow(dead_code)]
#[path = "../src/admin.rs"]
mod admin;
#[allow(dead_code)]
#[path = "../src/args.rs"]
mod args;
#[allow(dead_code)]
#[path = "../src/client.rs"]
mod client;
#[allow(dead_code)]
#[path = "../src/config.rs"]
mod config;
#[allow(dead_code)]
#[path = "../src/settle/prompt.rs"]
mod prompt;

use config::State;
use ono_harnesses::event::Settle;
use onod::{
    daemon::Daemon,
    decision::{Decisions, Restarts},
    engine::Settings,
    ipc,
    worker::link::{Approval, Approvals, HostName, Link, Token, WorkerUrl},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, DirBuilder, Permissions},
    io::{self, BufRead, Write},
    net::{Shutdown, TcpListener, TcpStream},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};
use tungstenite::{
    Error, Message,
    handshake::server::{ErrorResponse, Request, Response},
    http::StatusCode,
};

pub type Outcome = Result<ExitCode, String>;

/// For the tests in those files, as in `main.rs`.
#[cfg(test)]
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
type Failure = Box<dyn std::error::Error>;

const TOKEN: &str = "token-of-the-drive-0123456789-0123456789";

fn main() -> Result<ExitCode, Failure> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["daemon"] => daemon(),
        ["ono", state, file, sudo, session, flag, ref rest @ ..] => {
            let machine = Played {
                file: file.into(),
                asks: sudo == "asks",
            };
            let action = prompt::ACTIONS
                .into_iter()
                .find(|action| prompt::flag(*action) == flag)
                .ok_or("no such answer")?;
            let no_sudo = rest == ["--no-sudo"];
            let state = State(state.into());
            let outcome = prompt::settle(&machine, &state, session, action, None, no_sudo);
            Ok(outcome.unwrap_or_else(|error| {
                eprintln!("{error}");
                ExitCode::FAILURE
            }))
        }
        _ => Err("usage: settle daemon".into()),
    }
}

struct Played {
    file: PathBuf,
    asks: bool,
}
impl prompt::Machine for Played {
    fn decision_file(&self) -> PathBuf {
        self.file.clone()
    }
    fn asks_for_a_password(&self) -> Result<bool, String> {
        Ok(self.asks)
    }
    fn as_administrator(&self, command: &[String]) -> Result<(), String> {
        eprintln!("PASSWORD");
        let mut answer = String::new();
        io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        let [program, args @ ..] = command else {
            return Err("no command".into());
        };
        let runs = || Command::new(program).args(args).status();
        if answer.trim() == "yes" && runs().map_err(|e| e.to_string())?.success() {
            return Ok(());
        }
        Err("no administrator approved it, so nothing was changed".into())
    }
}

// ─── onod ────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Order {
    /// A new onod with files of its own.
    Reset,
    /// The next connection of onod goes through.
    Accept,
    Break,
    /// From the worker.
    Tell {
        text: String,
    },
    /// What an agent can send to onod's socket.
    Ask {
        settle: Settle,
    },
}

fn say(line: &Value) {
    // A drive that has failed no longer reads.
    let _ = writeln!(io::stdout(), "{line}");
}

fn daemon() -> Result<ExitCode, Failure> {
    let mut rig = None;
    let mut runs = 0;
    for line in io::stdin().lock().lines() {
        let order = serde_json::from_str(&line?)?;
        if matches!(order, Order::Reset) {
            // The old one ends first.
            drop(rig.take());
            runs += 1;
            rig = Some(Rig::start(runs)?);
            continue;
        }
        let rig = rig.as_ref().ok_or("there is no onod")?;
        match order {
            Order::Reset => {}
            Order::Accept => rig.gate.open(),
            Order::Break => rig.gate.break_off(),
            Order::Tell { text } => rig.gate.tell(text),
            Order::Ask { settle } => rig.ask(settle),
        }
    }
    Ok(ExitCode::SUCCESS)
}

struct Rig {
    // First, so that onod ends before its files do.
    _daemon: Daemon,
    gate: Arc<Gate>,
    state: PathBuf,
    _directory: Directory,
}

/// A socket's path must be short, so not in the usual temporary directory.
struct Directory(PathBuf);
impl Directory {
    fn create() -> io::Result<Self> {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
        let id = std::process::id();
        let path = format!("/tmp/ono-settle-{id}-{}", now.as_nanos());
        DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path.into()))
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Rig {
    fn start(run: u32) -> Result<Self, Failure> {
        let directory = Directory::create()?;
        let root = &directory.0;
        let state = root.join("state");
        let etc = root.join("etc");
        fs::create_dir(&state)?;
        fs::create_dir(&etc)?;
        fs::set_permissions(&etc, Permissions::from_mode(0o755))?;
        let owner = fs::metadata(&etc)?.uid();

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let link = Link {
            worker: WorkerUrl::try_from(format!("http://127.0.0.1:{port}"))?,
            host: HostName::try_from("mac".to_owned())?,
            token: Token::try_from(TOKEN.to_owned())?,
        };
        let approval = etc.join("link.json");
        fs::write(&approval, serde_json::to_vec(&Approval::from(&link))?)?;
        fs::set_permissions(&approval, Permissions::from_mode(0o644))?;
        link.save(&state)?;

        let gate = Arc::new(Gate {
            run,
            line: Mutex::default(),
            changed: Condvar::new(),
        });
        thread::spawn({
            let gate = Arc::clone(&gate);
            move || {
                for stream in listener.incoming().flatten() {
                    let gate = Arc::clone(&gate);
                    thread::spawn(move || gate.serve(stream));
                }
            }
        });
        let file = etc.join("settle.json");
        let daemon = Daemon::start(Settings {
            state: state.clone(),
            rex: root.join("no-rex.sock"),
            placeholder: vec!["unused".into()],
            approvals: Approvals::at(approval, owner),
            decisions: Decisions::at(file.clone(), owner),
            restarts: Restarts::at(etc.join("restart.json"), owner),
        })?;
        let program = std::env::current_exe()?;
        say(
            &json!({"run": run, "type": "started", "program": program, "state": state, "file": file}),
        );
        Ok(Self {
            _daemon: daemon,
            gate,
            state,
            _directory: directory,
        })
    }

    fn ask(&self, settle: Settle) {
        let socket = ipc::socket(&self.state);
        let run = self.gate.run;
        thread::spawn(move || {
            // An onod that has ended answers nobody.
            if let Ok(Some(response)) = ask(&socket, settle) {
                say(&json!({"run": run, "type": "answered", "response": response}));
            }
        });
    }
}

fn ask(socket: &Path, settle: Settle) -> io::Result<Option<ipc::Response>> {
    let stream = UnixStream::connect(socket)?;
    ipc::send(&stream, &ipc::Request::Settle { settle })?;
    ipc::Receiver::new(&stream).receive()
}

/// Where onod's connection arrives. It goes through once, each time that it is opened.
struct Gate {
    /// Tells what an ended onod still says from what the next one says.
    run: u32,
    line: Mutex<Line>,
    changed: Condvar,
}
#[derive(Default)]
struct Line {
    is_open: bool,
    current: Option<(TcpStream, Sender<String>)>,
}

impl Gate {
    fn with<T>(&self, f: impl FnOnce(&mut Line) -> T) -> T {
        let mut line = self
            .line
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let result = f(&mut line);
        self.changed.notify_all();
        result
    }
    fn open(&self) {
        self.with(|line| line.is_open = true);
    }
    fn break_off(&self) {
        if let Some((stream, _)) = self.with(|line| line.current.take()) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
    fn tell(&self, text: String) {
        self.with(|line| {
            if let Some((_, orders)) = &line.current {
                let _ = orders.send(text);
            }
        });
    }
    fn pass(&self) {
        let mut line = self
            .line
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !line.is_open {
            line = self
                .changed
                .wait(line)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        line.is_open = false;
    }

    fn serve(&self, stream: TcpStream) {
        let mut features = String::new();
        #[allow(clippy::result_large_err)]
        let check = |request: &Request, response: Response| {
            // Transcripts have a connection of their own, which is not part of this.
            if !request.uri().path().ends_with("/ws") {
                let mut no = ErrorResponse::new(None);
                *no.status_mut() = StatusCode::NOT_FOUND;
                return Err(no);
            }
            let given = request.headers().get("ono-features");
            features = given
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            self.pass();
            Ok(response)
        };
        let Ok(copy) = stream.try_clone() else { return };
        let Ok(socket) = tungstenite::accept_hdr(stream, check) else {
            return;
        };
        let (orders, told) = mpsc::channel();
        self.with(|line| line.current = Some((copy, orders)));
        say(&json!({"run": self.run, "type": "connected", "features": features}));
        let _ = carry(socket, self.run, &told);
        say(&json!({"run": self.run, "type": "disconnected"}));
    }
}

fn carry(
    mut socket: tungstenite::WebSocket<TcpStream>,
    run: u32,
    told: &Receiver<String>,
) -> Result<(), Error> {
    socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(1)))?;
    loop {
        while let Ok(text) = told.try_recv() {
            socket.send(Message::text(text))?;
        }
        match socket.read() {
            Ok(Message::Text(text)) if text.as_str() == "ping" => {
                socket.send(Message::text("pong"))?;
            }
            Ok(Message::Text(text)) => {
                let message: Value = serde_json::from_str(text.as_str()).unwrap_or_default();
                say(&json!({"run": run, "type": "said", "message": message}));
            }
            Ok(_) => {}
            Err(Error::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error),
        }
    }
}
