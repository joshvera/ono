#![allow(dead_code)]
//! Processes that look like Claude Code, its daemon and the agents that an agent starts, as
//! measured in docs/research/2026-12-24-claude-in-the-background.md. Each runs a copy of the
//! program that starts them, which has to call `run_as_kin` first.
use serde::{Deserialize, Serialize};
use std::{
    io,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

const KIN: &str = "ONO_TEST_KIN";

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Terminal {
    Inherited,
    None,
    Own,
}
/// A process that stands in for a program of this name, and those it starts.
#[derive(Clone, Serialize, Deserialize)]
pub struct Kin {
    pub name: String,
    pub program: String,
    pub terminal: Terminal,
    /// It exits, so launchd has its children.
    pub leaves: bool,
    /// So many more like it run one below the other, and the last one starts the children.
    pub more: usize,
    pub children: Vec<Kin>,
}
pub fn kin(name: &str, program: &str, terminal: Terminal, children: Vec<Kin>) -> Kin {
    Kin {
        name: name.into(),
        program: program.into(),
        terminal,
        leaves: false,
        more: 0,
        children,
    }
}
/// Stands in for `ono hook`, as the child of the agent's shell.
pub fn hook_of(agent: &str) -> Kin {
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
pub fn hosted(name: &str, mut tools: Vec<Kin>) -> Kin {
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
pub const NESTED: [&str; 9] = [
    "in a tool",
    "detached",
    "instead of its shell",
    "in a terminal",
    "below script",
    "twice instead of a shell",
    "below another one in a shell",
    "in a terminal of another one",
    "in a daemon of its own",
];
pub fn nested() -> Vec<Kin> {
    let agent = |name, terminal| kin(name, "claude", terminal, vec![hook_of(name)]);
    let [
        tool,
        detached,
        replacing,
        terminal,
        scripted,
        twice,
        below,
        second,
        daemon,
    ] = NESTED;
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
    let hosting = |name, agent| kin(name, "claude", Terminal::None, vec![agent]);
    let between = hosting("the second", agent(below, Terminal::Own));
    let between = kin("a shell between", "zsh", Terminal::None, vec![between]);
    // The agent itself is where a session of the daemon would have the daemon.
    let third = hosting("the third", agent(second, Terminal::Own));
    let own = hosting("its own host", agent(daemon, Terminal::Own));
    let own = hosting("its own daemon", own);
    let own = kin("a shell with a daemon", "zsh", Terminal::None, vec![own]);
    vec![
        shell,
        leaving,
        agent(replacing, Terminal::None),
        agent(terminal, Terminal::Own),
        script,
        first,
        between,
        third,
        own,
    ]
}
impl Kin {
    // `TIOCSCTTY` has another type than `ioctl` takes on macOS, and the same on Linux.
    #[allow(clippy::useless_conversion)]
    fn start(&self, dir: &Path, args: &[String]) -> Child {
        let mut command = std::process::Command::new(dir.join(&self.program));
        command
            .args(args)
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
/// Whether this process was one of them. It returns once they are to go.
pub fn run_as_kin() -> bool {
    let Ok(kin) = std::env::var(KIN) else {
        return false;
    };
    let args: Vec<_> = std::env::args().skip(1).collect();
    let kin: Kin = serde_json::from_str(&kin).unwrap();
    let dir = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    let next = kin.more.checked_sub(1).map(|more| Kin {
        name: format!("{} {more}", kin.name),
        terminal: Terminal::Inherited,
        more,
        ..kin.clone()
    });
    let children = next
        .as_ref()
        .map_or(&kin.children[..], std::slice::from_ref);
    let mut children: Vec<_> = children.iter().map(|k| k.start(&dir, &args)).collect();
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
    true
}

pub struct Family {
    dir: PathBuf,
    first: Vec<Child>,
}
impl Family {
    /// `args` make this program call `run_as_kin`.
    pub fn start(state: &Path, kin: Vec<Kin>, args: &[&str]) -> Self {
        let dir = state.join("family");
        std::fs::create_dir_all(dir.join("new")).unwrap();
        let dir = dir.canonicalize().unwrap();
        for program in ["claude", "sh", "zsh", "ono", "script"] {
            std::fs::copy(std::env::current_exe().unwrap(), dir.join(program)).unwrap();
        }
        std::fs::write(dir.join("stay"), "").unwrap();
        let args: Vec<_> = args.iter().map(|&arg| arg.to_owned()).collect();
        let first = kin.iter().map(|k| k.start(&dir, &args)).collect();
        Self { dir, first }
    }
    pub fn pid(&self, name: &str) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Ok(pid) = std::fs::read_to_string(self.dir.join(name)) {
                return pid.parse().unwrap();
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
