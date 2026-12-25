//! Which session a hook belongs to: the one whose tab's root process it descends from.
//!
//! Any process of this user can reach the socket and claim anything, and tools
//! inherit `REX_BLOCK`. A process cannot change its ancestry, so only that counts.
use crate::process::ProcessIdentity;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io,
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// A shell, a runtime and a tool or two are typical. No agent's chain is this long.
const MAX_ANCESTRY: usize = 64;

/// The process that connected, unless its pid already names a later one.
pub fn connected(stream: &UnixStream) -> io::Result<Option<ProcessIdentity>> {
    let (uid, pid) = credentials(stream)?;
    // SAFETY: geteuid has no preconditions.
    if uid != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(still_the_process(pid, SystemTime::now()))
}

fn still_the_process(pid: u32, connected_at: SystemTime) -> Option<ProcessIdentity> {
    let process = ProcessIdentity::of(pid)?;
    let connected_at = connected_at.duration_since(UNIX_EPOCH).ok()?;
    (Duration::from_micros(process.started) <= connected_at).then_some(process)
}

#[cfg(target_vendor = "apple")]
fn credentials(stream: &UnixStream) -> io::Result<(libc::uid_t, u32)> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both pointers are valid for this call.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut pid: libc::pid_t = 0;
    let mut length = size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: LOCAL_PEERPID writes one pid_t into a buffer of that size.
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut length,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((uid, u32::try_from(pid).map_err(io::Error::other)?))
}

#[cfg(target_os = "linux")]
fn credentials(stream: &UnixStream) -> io::Result<(libc::uid_t, u32)> {
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED writes one ucred into a buffer of that size.
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut length,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((peer.uid, u32::try_from(peer.pid).map_err(io::Error::other)?))
}

/// The root processes of the tabs onod knows, by session.
pub type Roots = BTreeMap<String, ProcessIdentity>;

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The process has gone, or the kernel did not say which it was.
    Unidentified,
    /// It runs in no tab of a session.
    NoTab,
    /// Another agent, started by the tab's own, sent it.
    Nested,
    /// A Codex sent it that is no tab's own. It may be the daemon that all tabs
    /// opened by hand share. That is a child of whichever Codex started it, so
    /// the tab it descends from says nothing.
    OtherCodex,
}

/// Whether `caller` runs in the tab with this root process, or cannot be told apart from
/// one that does.
pub fn is_inside(caller: Option<ProcessIdentity>, root: ProcessIdentity) -> bool {
    let Some(mut process) = caller else {
        return true;
    };
    for _ in 0..MAX_ANCESTRY {
        if process == root {
            return true;
        }
        match process.parent() {
            Some(parent) if parent.pid > 1 && parent != process => process = parent,
            _ => return false,
        }
    }
    true
}

/// The session of the nearest tab above `caller`, if the tab's own agent sent the hook.
pub fn session_of(caller: Option<ProcessIdentity>, roots: &Roots) -> Result<&str, Refusal> {
    let mut process = caller.ok_or(Refusal::Unidentified)?;
    let mut programs = Vec::new();
    for _ in 0..MAX_ANCESTRY {
        programs.push(process.program());
        if let Some((session, _)) = roots.iter().find(|(_, root)| **root == process) {
            return if is_nested(&programs) {
                Err(refused(&programs, Refusal::Nested))
            } else {
                Ok(session)
            };
        }
        match process.parent() {
            Some(parent) if parent.pid > 1 && parent != process => process = parent,
            _ => break,
        }
    }
    Err(refused(&programs, Refusal::NoTab))
}

/// The agent that ran the hook, if it looks like a session of Claude Code's daemon. The
/// daemon can run below a tab's agent, but not below another session of a daemon: an agent
/// there has started one of its own.
///
/// This proves nothing about where it belongs. It leaves out most agents that another one
/// started: `claude -p` in a tool, also one whose shell is gone or was replaced.
pub fn hosted_agent(caller: Option<ProcessIdentity>) -> Option<ProcessIdentity> {
    let agent = ancestry(caller?.parent()?).find(|p| !is_shell(&p.program()))?;
    let above = daemon_of(agent)?.parent()?;
    let is_below_another = ancestry(above).any(|process| daemon_of(process).is_some());
    (!is_below_another).then_some(agent)
}

/// The daemon of an agent that looks like its session: its host and the daemon run the same
/// program, and only the host gave it a terminal.
fn daemon_of(agent: ProcessIdentity) -> Option<ProcessIdentity> {
    let host = agent.parent()?;
    let daemon = host.parent()?;
    let programs = [agent, host, daemon].map(ProcessIdentity::program);
    let [own, host_runs, daemon_runs] = programs.each_ref().map(name);
    let is_one_program = own.is_some() && own == host_runs && own == daemon_runs;
    let is_hosted = agent.has_terminal()? && !host.has_terminal()? && !daemon.has_terminal()?;
    (is_one_program && is_hosted).then_some(daemon)
}

/// The process and those above it.
fn ancestry(process: ProcessIdentity) -> impl Iterator<Item = ProcessIdentity> {
    let above = |process: &ProcessIdentity| {
        let parent = process.parent()?;
        (parent.pid > 1 && parent != *process).then_some(parent)
    };
    std::iter::successors(Some(process), above).take(MAX_ANCESTRY)
}

fn refused(programs: &[Option<PathBuf>], refusal: Refusal) -> Refusal {
    match agents(programs).next().and_then(name) {
        Some("codex") => Refusal::OtherCodex,
        _ => refusal,
    }
}

/// Whether the agent that ran the hook runs under another copy of itself, as
/// `claude -p` in an agent's shell does. Another harness is told apart by name.
///
/// `programs` leads from `ono hook` up to the tab's root. The agent is the first
/// one after it that is no shell. None of the four starts itself a second time,
/// so the same program further up is another agent. Its file can be another one,
/// since each version has its own, and so has Codex's daemon.
fn is_nested(programs: &[Option<PathBuf>]) -> bool {
    let mut agents = agents(programs);
    let Some(agent) = agents.next().and_then(name) else {
        return false;
    };
    agents.any(|program| name(program) == Some(agent))
}

/// From the program that ran the hook upwards, without the shell in between.
fn agents(programs: &[Option<PathBuf>]) -> impl Iterator<Item = &Option<PathBuf>> {
    let above_hook = programs.get(1..).unwrap_or_default();
    above_hook.iter().skip_while(|p| is_shell(p))
}

fn name(program: &Option<PathBuf>) -> Option<&str> {
    program.as_ref()?.file_name().and_then(OsStr::to_str)
}

fn is_shell(program: &Option<PathBuf>) -> bool {
    matches!(
        name(program),
        Some("sh" | "bash" | "zsh" | "dash" | "fish" | "ksh")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command};

    /// `sh`, standing in for a tab's root, starts `sleep`, standing in for a hook.
    struct Pane(Child, ProcessIdentity);
    impl Pane {
        fn start() -> Self {
            let pane = Command::new("/bin/sh")
                .args(["-c", "/bin/sleep 30; :"])
                .spawn()
                .unwrap();
            let tool = first_child(pane.id());
            Self(pane, tool)
        }
        fn root(&self) -> ProcessIdentity {
            ProcessIdentity::of(self.0.id()).unwrap()
        }
    }
    fn first_child(pid: u32) -> ProcessIdentity {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let found = Command::new("pgrep")
                .args(["-P", &pid.to_string()])
                .output()
                .unwrap();
            let child = String::from_utf8_lossy(&found.stdout).trim().parse().ok();
            if let Some(child) = child.and_then(ProcessIdentity::of) {
                return child;
            }
            assert!(std::time::Instant::now() < deadline, "sh started nothing");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    impl Pane {
        fn tool(&self) -> ProcessIdentity {
            self.1
        }
    }

    #[test]
    fn what_runs_in_a_tab_or_cannot_be_told_is_inside_it_and_nothing_else() {
        let (pane, other) = (Pane::start(), Pane::start());
        assert!(is_inside(Some(pane.tool()), pane.root()));
        assert!(is_inside(Some(pane.root()), pane.root()));
        assert!(is_inside(None, pane.root()));
        assert!(!is_inside(Some(other.tool()), pane.root()));
    }

    impl Drop for Pane {
        fn drop(&mut self) {
            let tool = i32::try_from(self.1.pid).unwrap();
            // SAFETY: signals the process this test started and has not lost.
            unsafe { libc::kill(tool, libc::SIGKILL) };
            self.0.wait().unwrap();
        }
    }

    #[test]
    fn a_hook_belongs_to_the_tab_it_descends_from_and_to_no_other() {
        let (mine, other) = (Pane::start(), Pane::start());
        let roots = Roots::from([("mine".into(), mine.root())]);
        assert_eq!(session_of(Some(mine.1), &roots), Ok("mine"));
        assert_eq!(session_of(Some(other.1), &roots), Err(Refusal::NoTab));
        assert_eq!(session_of(None, &roots), Err(Refusal::Unidentified));
        let reused = ProcessIdentity {
            started: mine.root().started + 1,
            ..mine.root()
        };
        let roots = Roots::from([("mine".into(), reused)]);
        assert_eq!(session_of(Some(mine.1), &roots), Err(Refusal::NoTab));
    }

    #[test]
    fn a_pid_that_names_a_later_process_is_no_caller() {
        let pane = Pane::start();
        let started = UNIX_EPOCH + Duration::from_micros(pane.root().started);
        let second = Duration::from_secs(1);
        let pid = pane.root().pid;
        assert_eq!(still_the_process(pid, started + second), Some(pane.root()));
        assert_eq!(still_the_process(pid, started - second), None);
    }

    #[test]
    fn only_a_second_copy_of_the_agent_is_nested() {
        let chain = |programs: &[&str]| {
            let programs: Vec<_> = programs
                .iter()
                .map(|p| (!p.is_empty()).then(|| PathBuf::from(p)))
                .collect();
            is_nested(&programs)
        };
        // An empty name is a process of another user, such as `login`.
        for own in [
            &["/ono", "/bin/sh", "/claude"][..],
            &["/ono", "/claude"],
            &["/ono", "/bin/sh", "/claude", "/bin/zsh", ""],
            &["/ono", "/bin/sh", "/codex", "/node"],
            &["/ono", "/node"],
            &["/ono", "/bin/sh"],
        ] {
            assert!(!chain(own), "{own:?}");
        }
        for nested in [
            &["/ono", "/bin/sh", "/claude", "/bin/zsh", "/claude"][..],
            &[
                "/ono", "/bin/sh", "/codex", "/node", "/bin/sh", "/codex", "/node",
            ],
            &["/ono", "/node", "/bin/bash", "/node"],
            &["/ono", "/node", "/node"],
            &["/ono", "/bin/sh", "/2.0/claude", "/bin/zsh", "/1.0/claude"],
            // Codex's daemon, which the Codex of some tab has started.
            &["/ono", "/bin/sh", "/daemon/codex", "/npm/codex", "/bin/sh"],
        ] {
            assert!(chain(nested), "{nested:?}");
        }
    }
}
