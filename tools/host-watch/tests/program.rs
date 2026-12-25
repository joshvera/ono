//! All threads together, on a made-up machine (examples/made_up.rs), with a stand-in for ono-worker on loopback.
//! test/worker.test.mjs does the same with the real ono-worker.

use host_watch::ono::Client;
use host_watch::rule::{Rule, Sign};
use host_watch::teller::Store;
use serde::Deserialize;
use std::fs;
use std::io::{BufRead, BufReader, Error, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const TOKEN: &str = "a-token-of-the-tests";

fn eventually(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "it never came to this: {what}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Mood {
    Fine,
    Vacant,
    Broken,
}

/// What it is given is kept in the order in which it came.
struct Worker {
    port: u16,
    mood: Arc<Mutex<Mood>>,
    prompts: Arc<Mutex<Vec<Prompt>>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Prompt {
    request_id: String,
    text: String,
}
#[derive(Deserialize)]
struct Call {
    params: Params,
}
#[derive(Deserialize)]
#[serde(tag = "name", content = "arguments")]
enum Params {
    #[serde(rename = "projects_get")]
    Project(serde::de::IgnoredAny),
    #[serde(rename = "agents_prompt")]
    Prompt(Prompt),
}

fn answer(stream: TcpStream, mood: Mood, prompts: &Mutex<Vec<Prompt>>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let (mut length, mut is_known) = (0, false);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        let line = line.trim_end().to_ascii_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(given) = line.strip_prefix("content-length: ") {
            length = given.parse().map_err(Error::other)?;
        }
        is_known |= line == format!("authorization: bearer {TOKEN}");
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let content = match serde_json::from_slice::<Call>(&body)?.params {
        Params::Project(_) if mood == Mood::Vacant => r#"{"project":{"orchestrator":"vacant"}}"#,
        Params::Project(_) => r#"{"project":{"orchestrator":{"id":"agent-1"}}}"#,
        Params::Prompt(prompt) => {
            if mood != Mood::Broken {
                prompts.lock().unwrap().push(prompt);
            }
            r#"{"duplicate":false}"#
        }
    };
    let result =
        format!(r#"{{"jsonrpc":"2.0","id":1,"result":{{"structuredContent":{content}}}}}"#);
    let status = if is_known && mood != Mood::Broken {
        "200 OK"
    } else {
        "503 No"
    };
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        result.len()
    );
    reader.into_inner().write_all((head + &result).as_bytes())
}

impl Worker {
    fn start() -> Worker {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (mood, prompts) = (
            Arc::new(Mutex::new(Mood::Fine)),
            Arc::new(Mutex::new(Vec::new())),
        );
        let (feels, given) = (Arc::clone(&mood), Arc::clone(&prompts));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mood = *feels.lock().unwrap();
                // One that broke off is nobody's concern.
                let _ = answer(stream, mood, &given);
            }
        });
        Worker {
            port,
            mood,
            prompts,
        }
    }

    fn is(&self, mood: Mood) {
        *self.mood.lock().unwrap() = mood;
    }

    fn prompts(&self) -> Vec<Prompt> {
        self.prompts.lock().unwrap().clone()
    }

    /// The rule and what happened, of each.
    fn told(&self) -> Vec<String> {
        let short = |prompt: Prompt| {
            let parts: Vec<&str> = prompt.request_id.split(':').collect();
            format!("{} {}", parts[1], parts[3])
        };
        self.prompts().into_iter().map(short).collect()
    }
}

struct Program {
    child: Child,
    stdin: ChildStdin,
    shown: Arc<Mutex<Vec<String>>>,
}

impl Program {
    fn start(folder: &Path) -> Program {
        Program::start_with(folder, &[])
    }

    fn start_with(folder: &Path, machine: &[&str]) -> Program {
        // Next to the test, which cargo builds together with the examples.
        let own = std::env::current_exe().unwrap();
        let mut places = own.ancestors().map(|place| place.join("examples/made_up"));
        let program = places
            .find(|path| path.is_file())
            .expect("no example made_up: run cargo test -p host-watch without --test");
        let mut child = Command::new(program)
            .args([folder.join("config.json"), folder.join("state")])
            .args(machine)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let shown = Arc::new(Mutex::new(Vec::new()));
        let (lines, seen) = (
            BufReader::new(child.stdout.take().unwrap()).lines(),
            Arc::clone(&shown),
        );
        thread::spawn(move || {
            lines
                .map_while(Result::ok)
                .for_each(|line| seen.lock().unwrap().push(line))
        });
        Program {
            stdin: child.stdin.take().unwrap(),
            child,
            shown,
        }
    }

    fn set(&mut self, line: &str) {
        writeln!(self.stdin, "{line}").unwrap();
    }

    fn shown(&self) -> Vec<String> {
        self.shown.lock().unwrap().clone()
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new(worker: &Worker, tell: &str) -> Folder {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "host-watch-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(folder.join("state")).unwrap();
        fs::write(
            folder.join("tokens.json"),
            format!(r#"{{"mcp":"{TOKEN}"}}"#),
        )
        .unwrap();
        let (port, tokens) = (worker.port, folder.join("tokens.json"));
        let config = format!(
            r#"{{"workerUrl":"http://127.0.0.1:{port}","projectId":"p1","mcpTokenFile":{tokens:?},"projectRoots":["/code"],"tell":[{tell}]}}"#
        );
        fs::write(folder.join("config.json"), config).unwrap();
        Folder(folder)
    }

    fn record(&self) -> String {
        fs::read_to_string(self.0.join("state/record.jsonl")).unwrap_or_default()
    }

    /// As an earlier run left it: this problem was there, and nobody was told or shown it.
    fn was_left_with(&self, rule: Rule) {
        let (mut store, mut book) = Store::open(self.0.join("state/state.json"));
        book.set_told(&[rule]);
        book.look(rule, Sign::Begins, 1_000);
        store.save(&book).unwrap();
    }

    fn beat(&self) -> Option<SystemTime> {
        fs::metadata(self.0.join("state/heartbeat"))
            .ok()?
            .modified()
            .ok()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const DISK: &str = r#""disk-low","disk-urgent""#;

#[test]
fn a_problem_is_told_when_it_begins_gets_worse_and_ends() {
    let worker = Worker::start();
    let folder = Folder::new(&worker, DISK);
    let mut program = Program::start(&folder.0);
    program.set("free 58");
    eventually("low is told", || worker.told() == ["disk-low began"]);
    program.set("free 12");
    eventually("urgent is told", || worker.told().len() == 2);
    program.set("free 300");
    eventually("both ends are told", || worker.told().len() == 4);
    assert_eq!(
        worker.told(),
        [
            "disk-low began",
            "disk-urgent began",
            "disk-urgent ended",
            "disk-low ended"
        ]
    );
    assert!(
        worker.prompts()[0]
            .text
            .starts_with("host-watch: disk space is low, 58.0 GiB free")
    );
    let shown = program.shown();
    assert_eq!(
        shown.len(),
        1,
        "a person sees only the urgent one: {shown:?}"
    );
    assert!(shown[0].contains("nearly full, 12.0 GiB"));
    eventually("it is in the record", || {
        folder.record().matches(r#""event":"told""#).count() == 4
    });
}

#[test]
fn programs_and_a_rex_check_that_hang_stop_nothing_else() {
    let worker = Worker::start();
    let folder = Folder::new(&worker, DISK);
    let mut program = Program::start(&folder.0);
    program.set("programs hang");
    program.set("rex hang");
    eventually("the first heartbeat", || folder.beat().is_some());
    let first = folder.beat();
    program.set("free 58");
    eventually("low is told", || worker.told() == ["disk-low began"]);
    eventually("the heart goes on beating", || folder.beat() > first);
    let lines = || {
        folder
            .record()
            .lines()
            .filter(|line| line.contains("freeGib"))
            .count()
    };
    eventually("the readings are still written", || lines() >= 2);
}

#[test]
fn a_record_and_a_state_that_cannot_be_written_stop_nothing_else() {
    let worker = Worker::start();
    let folder = Folder::new(&worker, DISK);
    // For the program an error like that of a full disk.
    let blocked = [
        folder.0.join("state/record.jsonl"),
        folder.0.join("state/state.json.new"),
    ];
    for path in &blocked {
        fs::create_dir(path).unwrap();
    }
    let mut program = Program::start(&folder.0);
    program.set("free 12");
    eventually("both are told", || worker.told().len() == 2);
    assert!(folder.beat().is_some());
    for path in &blocked {
        fs::remove_dir(path).unwrap();
    }
    eventually("what happened meanwhile is written", || {
        folder.record().contains(r#""event":"told""#)
    });
    assert!(folder.record().lines().next().unwrap().contains("started"));
    eventually("and the state", || {
        folder.0.join("state/state.json").is_file()
    });
}

#[test]
fn news_waits_while_ono_is_broken_or_the_role_is_vacant_and_a_person_is_shown_it() {
    let worker = Worker::start();
    worker.is(Mood::Broken);
    let folder = Folder::new(&worker, DISK);
    let mut program = Program::start(&folder.0);
    program.set("free 58");
    eventually("a person is shown it", || program.shown().len() == 1);
    eventually("it says why", || {
        folder.record().contains("ono-worker answered 503")
    });
    drop(program);
    // While nobody watches, it gets better, and the role is vacant.
    worker.is(Mood::Vacant);
    let program = Program::start(&folder.0);
    eventually("it says why", || {
        folder.record().contains("the project has no orchestrator")
    });
    drop(program);
    worker.is(Mood::Fine);
    let program = Program::start(&folder.0);
    eventually("the end is told", || worker.told() == ["disk-low ended"]);
    assert!(program.shown().is_empty());
    assert!(!folder.record().contains(TOKEN));
}

#[test]
fn a_restart_repeats_nothing() {
    let worker = Worker::start();
    let folder = Folder::new(&worker, DISK);
    let mut program = Program::start(&folder.0);
    program.set("free 58");
    eventually("low is told", || worker.told().len() == 1);
    let state = || fs::read_to_string(folder.0.join("state/state.json")).unwrap_or_default();
    eventually("that is saved", || state().contains(r#""told":1"#));
    drop(program);
    let started = || folder.record().matches(r#""event":"started""#).count();
    let _program = Program::start_with(&folder.0, &["free 57"]);
    eventually("it runs again", || started() == 2);
    thread::sleep(Duration::from_secs(3));
    assert_eq!(worker.told(), ["disk-low began"]);
}

#[test]
fn silent_rules_only_write_what_they_would_have_told() {
    let worker = Worker::start();
    let folder = Folder::new(&worker, DISK);
    let mut program = Program::start(&folder.0);
    program.set("swap 40");
    program.set("rex bad");
    let would = |rule: &str| {
        folder
            .record()
            .lines()
            .any(|line| line.contains("would-tell") && line.contains(rule))
    };
    eventually("both are written", || {
        would("host-watch:swap-high:") && would("host-watch:rex:")
    });
    let record = folder.record();
    let line = record
        .lines()
        .find(|line| line.contains("would-tell") && line.contains("swap-high"))
        .unwrap();
    assert!(
        line.contains("`lean` (PID 4242, project alpha, 61.0 GiB)"),
        "{line}"
    );
    assert!(worker.told().is_empty());
    assert!(program.shown().is_empty());
}

#[test]
fn after_a_restart_nobody_is_told_of_the_disk_before_it_was_read() {
    let worker = Worker::start();
    let folder = Folder::new(&worker, DISK);
    folder.was_left_with(Rule::DiskUrgent);
    let mut program = Program::start_with(&folder.0, &["disk hang"]);
    thread::sleep(Duration::from_secs(3));
    assert!(worker.told().is_empty(), "{:?}", worker.prompts());
    assert!(program.shown().is_empty(), "{:?}", program.shown());
    program.set("disk good");
    eventually("the end is told", || !worker.told().is_empty());
    let prompts = worker.prompts();
    assert_eq!(worker.told(), ["disk-urgent ended"], "{prompts:?}");
    assert!(prompts[0].text.contains("500.0 GiB free"), "{prompts:?}");
    assert!(program.shown().is_empty(), "{:?}", program.shown());
}

#[test]
fn after_a_restart_an_outage_that_is_over_is_not_told_as_one_that_lasts() {
    let worker = Worker::start();
    let folder = Folder::new(&worker, r#""ono""#);
    folder.was_left_with(Rule::Ono);
    let program = Program::start(&folder.0);
    eventually("something is told", || !worker.told().is_empty());
    assert_eq!(worker.told(), ["ono ended"], "{:?}", worker.prompts());
    assert!(program.shown().is_empty(), "{:?}", program.shown());
}

#[test]
fn a_problem_that_is_there_at_the_start_is_told_with_its_programs() {
    let worker = Worker::start();
    let folder = Folder::new(&worker, r#""swap-high""#);
    let mut program = Program::start_with(&folder.0, &["swap 40", "programs hang"]);
    thread::sleep(Duration::from_secs(2));
    program.set("programs good");
    eventually("it is told", || !worker.told().is_empty());
    let text = &worker.prompts()[0].text;
    assert!(text.contains("`lean` (PID 4242"), "{text}");
}

#[test]
fn a_heartbeat_that_hangs_stops_nothing_else() {
    let worker = Worker::start();
    let folder = Folder::new(&worker, DISK);
    let path = folder.0.join("state/heartbeat");
    let path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // Whoever opens it to write waits for a reader, and there is none.
    // SAFETY: the path is a string that ends with a zero, and nothing else is read.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let mut program = Program::start(&folder.0);
    thread::sleep(Duration::from_secs(1));
    program.set("free 58");
    eventually("low is told", || worker.told() == ["disk-low began"]);
}

/// A program that is killed can leave one behind at any point.
#[test]
fn a_connection_that_breaks_off_does_not_stop_the_stand_in() {
    let worker = Worker::start();
    let folder = Folder::new(&worker, DISK);
    for part in [
        "",
        "POST / HT",
        "POST / HTTP/1.1\r\ncontent-length: 9\r\n\r\n{",
        "content-length: x\r\n\r\n",
    ] {
        let mut stream = TcpStream::connect(("127.0.0.1", worker.port)).unwrap();
        stream.write_all(part.as_bytes()).unwrap();
    }
    let endpoint = format!("http://127.0.0.1:{}", worker.port);
    let client = Client::new(endpoint, "p1".to_owned(), folder.0.join("tokens.json"));
    assert!(client.check());
}
