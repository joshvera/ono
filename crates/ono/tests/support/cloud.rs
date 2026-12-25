//! The real ono-worker beside a rig, and the network between the two.
use super::{Program, Rig, until};
use onod::worker::link::{Approval, Link};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};

/// The SHA-256 of each is in `ACCESS`.
const HOST_TOKEN: &str = "a-token-for-the-host-mac-0123456789";
const VIEWER_TOKEN: &str = "a-token-for-the-viewer-0123456789";
const AGENTS_TOKEN: &str = "a-token-for-the-agents-0123456789";
const ACCESS: &str = r#"[
{"account":"vera","role":"host","host":"mac","sha256":"HOST"},
{"account":"vera","role":"viewer","sha256":"VIEWER"},
{"account":"vera","role":"mcp","sha256":"AGENTS"}
]"#;

/// Between onod and the worker. It can be cut, or lose what onod says, or hold it back.
#[derive(Default)]
struct Line {
    to: AtomicU16,
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    cut: bool,
    deaf: bool,
    held: bool,
    open: Vec<TcpStream>,
}
impl Line {
    fn carry(self: &Arc<Self>, near: TcpStream) {
        let mut state = self.state.lock().unwrap();
        let to = (Ipv4Addr::LOCALHOST, self.to.load(Ordering::Relaxed));
        // Dropping `near` is what onod sees of a network that is gone.
        if state.cut {
            return;
        }
        let Ok(far) = TcpStream::connect(to) else {
            return;
        };
        for (from, to, is_up) in [(&near, &far, true), (&far, &near, false)] {
            let (mut from, mut to) = (from.try_clone().unwrap(), to.try_clone().unwrap());
            let line = Arc::clone(self);
            thread::spawn(move || {
                let mut bytes = [0; 16 * 1024];
                while let Ok(count @ 1..) = from.read(&mut bytes) {
                    while is_up && line.state.lock().unwrap().held {
                        thread::sleep(Duration::from_millis(5));
                    }
                    let lost = is_up && line.state.lock().unwrap().deaf;
                    if !lost && to.write_all(&bytes[..count]).is_err() {
                        break;
                    }
                }
                let _ = to.shutdown(Shutdown::Both);
            });
        }
        state.open.extend([near, far]);
    }
}

pub struct Cloud {
    line: Arc<Line>,
    port: u16,
    calls: AtomicU32,
    directory: PathBuf,
    program: Option<(ChildStdin, Program)>,
}

impl Cloud {
    /// The worker, and `rig`'s onod linked to it with the real `ono link`.
    pub fn linked_to(rig: &Rig) -> Self {
        let directory = rig.root.0.join("cloud");
        fs::create_dir(&directory).unwrap();
        let near = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = near.local_addr().unwrap().port();
        let line = Arc::new(Line::default());
        thread::spawn({
            let line = Arc::clone(&line);
            move || near.incoming().flatten().for_each(|near| line.carry(near))
        });
        let mut cloud = Self {
            line,
            port: 0,
            calls: AtomicU32::new(0),
            directory,
            program: None,
        };
        cloud.start();

        let mut link = rig
            .command(&["link", "--host", "mac", "--no-sudo", "--worker"])
            .arg(format!("http://127.0.0.1:{port}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(link.stdin.take().unwrap(), "{HOST_TOKEN}").unwrap();
        let output = link.wait_with_output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.success() && text.contains("sudo -k /bin/sh"));
        assert!(!text.contains(HOST_TOKEN), "{text}");
        // Until an administrator has run that, onod does not connect. No test does: this
        // rig's onod looks for the approval in its own directory.
        until("onod to miss the approval", Duration::from_secs(5), || {
            rig.ono_ok(&["daemon", "status"])
                .contains("no administrator has approved")
                .then_some(())
        });
        assert_eq!(cloud.view()["hosts"], json!([]));
        let link = Link::load(&rig.root.0.join("state")).unwrap().unwrap();
        let approval = rig.root.0.join("approval.json");
        fs::write(
            &approval,
            serde_json::to_vec(&Approval::from(&link)).unwrap(),
        )
        .unwrap();
        fs::set_permissions(approval, fs::Permissions::from_mode(0o644)).unwrap();
        cloud.until_online(true);
        cloud
    }

    fn start(&mut self) {
        let access = ACCESS
            .replace("HOST", &sha256(HOST_TOKEN))
            .replace("VIEWER", &sha256(VIEWER_TOKEN))
            .replace("AGENTS", &sha256(AGENTS_TOKEN));
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/cloud.mjs");
        let mut child = Command::new("node")
            .arg(script)
            .args([&*self.directory.to_string_lossy(), &access])
            // It leaves files where it runs.
            .current_dir(&self.directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (stdin, output) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        self.program = Some((stdin, Program(child)));
        let mut port = String::new();
        BufReader::new(output).read_line(&mut port).unwrap();
        self.port = port
            .trim()
            .parse()
            .expect("the worker did not start; `pnpm install` has what it needs");
        self.line.to.store(self.port, Ordering::Relaxed);
    }

    /// The worker's process is gone, with all that it had only in memory.
    pub fn restart(&mut self) {
        drop(self.program.take());
        self.start();
    }

    /// Nothing gets through, and onod's connection ends.
    pub fn cut(&self) {
        let mut state = self.line.state.lock().unwrap();
        state.cut = true;
        for stream in state.open.drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
        drop(state);
        self.until_online(false);
    }
    pub fn mend(&self) {
        {
            let mut state = self.line.state.lock().unwrap();
            (state.cut, state.deaf) = (false, false);
        }
        self.until_online(true);
    }
    /// The worker is still heard, but nothing that onod says arrives.
    pub fn lose_answers(&self) {
        self.line.state.lock().unwrap().deaf = true;
    }

    /// What onod says from now on arrives only once it is let through.
    pub fn hold_answers(&self) {
        self.line.state.lock().unwrap().held = true;
    }
    pub fn let_answers_through(&self) {
        self.line.state.lock().unwrap().held = false;
    }

    pub fn until_online(&self, online: bool) {
        until("the host to come or go", Duration::from_secs(40), || {
            let view = self.view();
            let host = view["hosts"].as_array().unwrap().first()?;
            (host["id"] == "mac" && host["online"] == online).then_some(())
        });
    }

    /// The status and the JSON of a request.
    fn request(&self, token: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let mut curl = Command::new("curl");
        curl.args(["-sS", "--max-time", "60", "-w", "\n%{http_code}", "-H"])
            .arg(format!("authorization: Bearer {token}"));
        if let Some(body) = body {
            curl.args(["-H", "content-type: application/json"])
                .args(["--data-binary", &body.to_string()]);
        }
        let output = curl
            .arg(format!("http://127.0.0.1:{}{path}", self.port))
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.success(), "{path}: {text}");
        let (json, status) = text.rsplit_once('\n').unwrap();
        (status.parse().unwrap(), serde_json::from_str(json).unwrap())
    }

    fn call(&self, token: &str, tool: &str, args: &Value) -> Value {
        let id = self.calls.fetch_add(1, Ordering::Relaxed);
        let params = json!({"name": tool, "arguments": args});
        let body = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params});
        let (status, answer) = self.request(token, "/mcp", Some(&body));
        assert_eq!(status, 200, "{tool}: {answer}");
        answer["result"].clone()
    }
    /// A tool call that may go either way.
    pub fn attempt(&self, tool: &str, args: &Value) -> Value {
        self.call(VIEWER_TOKEN, tool, args)
    }
    /// The same from an agent, which has another token than the person.
    pub fn attempt_as_agent(&self, tool: &str, args: &Value) -> Value {
        self.call(AGENTS_TOKEN, tool, args)
    }
    /// A tool call that has to work.
    pub fn tool(&self, tool: &str, args: &Value) -> Value {
        let result = self.attempt(tool, args);
        assert!(result["isError"].is_null(), "{tool}: {result}");
        result["structuredContent"].clone()
    }
    /// The error of a tool call that must not work.
    pub fn refused(&self, tool: &str, args: &Value) -> Value {
        let result = self.attempt(tool, args);
        assert_eq!(result["isError"], true, "{tool}: {result}");
        result["structuredContent"]["error"].clone()
    }

    pub fn view(&self) -> Value {
        let (status, view) = self.request(VIEWER_TOKEN, "/api/view", None);
        assert_eq!(status, 200, "{view}");
        view
    }
    /// A person's decision in ono-web.
    pub fn decide(&self, path: &str, body: &Value) {
        let (status, answer) = self.request(VIEWER_TOKEN, path, Some(body));
        assert_eq!(status, 200, "{path}: {answer}");
    }
}

fn sha256(text: &str) -> String {
    let mut child = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "{text}").unwrap();
    let output = child.wait_with_output().unwrap();
    String::from_utf8(output.stdout).unwrap()[..64].to_owned()
}
