//! `ono local`: the worker and ono-web on this machine, without Cloudflare. The person signs
//! in there with a passkey. See docs/research/2026-12-23-local-stack.md.
mod grants;
mod program;
mod server;
#[cfg(test)]
mod tests;

use crate::{
    Outcome, admin,
    args::Args,
    client::Client,
    config::State,
    daemon::describe,
    launchd::{self, Service},
};
use grants::{Agents, Grants, Host, Name, Passkey, Port};
use onod::{
    admin::AdminFile,
    ipc::{Request, Response},
    worker::link::{Approval, Approvals, HostName, Link, Token, WorkerUrl},
};
use server::Health;
use std::{
    fs::File,
    io,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, ExitCode},
};

const USAGE: &str = "\
usage: ono local init --from DIRECTORY --host NAME [--port PORT] [--replace-link]
       ono local up                       start the server now and at every login
       ono local down                     stop it, also for the next login
       ono local status
       ono local allow NAME PASSKEY       let a browser in, with the line that it shows
       ono local token NAME               make another token for agents
       ono local revoke NAME              take back a passkey or a token for agents
       ono local run                      run it here until it is interrupted

Runs the worker and ono-web on this machine, for this machine: at
http://localhost:47800 unless --port says otherwise. Elsewhere it is reached
through `rex forward`.

`init` copies what `pnpm --filter ono-worker build:local` made, links onod to it as
NAME, and prints a token for the MCP configuration of agents. Run it again with a
new build to upgrade: tokens, passkeys and data stay.

init, allow, token and revoke ask for an administrator's password, since an agent
could run them too. They also restart the server if it runs. Questions of agents that
nobody has answered by then are lost.

Agents' transcripts can be read through the worker unless you turn that off. `init`
says who can read them, and how to change it.";

const RESTARTS: &str = "\
This restarts the server. Questions of agents that nobody has answered are lost.";

/// What needs more than this user's files. Tests have their own.
trait Machine {
    /// Fails if a command could run as root without a person.
    fn asks_for_a_password(&self) -> Result<(), String>;
    fn as_administrator(&self, command: &[String]) -> Result<(), String>;
    /// Whether it starts the server again when that ends. Only then can `ono` restart it.
    fn keeps_running(&self) -> Result<bool, String>;
    /// Whether it does so in the way that `start` would set up now.
    fn is_current(&self) -> Result<bool, String>;
    fn start(&self) -> Result<(), String>;
    fn restart(&self) -> Result<(), String>;
    /// False if it did not run.
    fn stop(&self) -> Result<bool, String>;
    /// To the person.
    fn say(&self, text: &str);
}

struct ThisMachine(Service);

impl Machine for ThisMachine {
    fn asks_for_a_password(&self) -> Result<(), String> {
        if admin::sudo_asks()? {
            return Ok(());
        }
        Err(
            "sudo asks for no password here, so any agent could let itself in as you. \
             Change that first"
                .into(),
        )
    }
    fn as_administrator(&self, command: &[String]) -> Result<(), String> {
        admin::sudo(command)
    }
    fn keeps_running(&self) -> Result<bool, String> {
        Ok(cfg!(target_vendor = "apple") && self.0.is_loaded()?)
    }
    fn is_current(&self) -> Result<bool, String> {
        self.0.is_current()
    }
    fn start(&self) -> Result<(), String> {
        self.0.install()
    }
    fn restart(&self) -> Result<(), String> {
        self.0.restart()
    }
    fn stop(&self) -> Result<bool, String> {
        self.0.remove()
    }
    fn say(&self, text: &str) {
        println!("{text}");
    }
}

/// Released by name: a child that has not reached its exec yet can have a copy of the file.
struct Lock(File);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Where everything is.
#[derive(Clone)]
struct Place {
    state: PathBuf,
    grants: AdminFile,
    approvals: Approvals,
}

impl Place {
    fn of(state: &State) -> Self {
        Self {
            state: state.0.clone(),
            grants: AdminFile::of_this_machine(".local"),
            approvals: Approvals::of_this_machine(),
        }
    }
    fn directory(&self) -> PathBuf {
        self.state.join("local")
    }
    fn program(&self) -> PathBuf {
        self.directory().join("program")
    }
    fn log(&self) -> PathBuf {
        self.directory().join("server.log")
    }

    /// None if there are none yet.
    fn find_grants(&self) -> Result<Option<Grants>, String> {
        match self.grants.read() {
            Ok(grants) => Ok(Some(grants)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", self.grants.path().display())),
        }
    }
    fn grants(&self) -> Result<Grants, String> {
        self.find_grants()?
            .ok_or_else(|| "there is no local server yet: use `ono local init`".into())
    }

    /// One `ono local` at a time, or a change could undo another one.
    fn lock(&self) -> Result<Lock, String> {
        let directory = self.directory();
        let open = || {
            program::private(&directory)?;
            File::create(directory.join("lock"))
        };
        let file = open().map_err(|e| format!("{}: {e}", directory.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(Lock(file)),
            Err(_) => Err("another `ono local` is at work".into()),
        }
    }

    fn write_grants(&self, machine: &impl Machine, grants: &Grants) -> Result<(), String> {
        let text = serde_json::to_string(grants).map_err(|e| e.to_string())?;
        machine.as_administrator(&admin::write(&[(self.grants.path(), text)])?)?;
        self.check_written(grants)
    }
    fn check_written(&self, grants: &Grants) -> Result<(), String> {
        if self.find_grants()?.as_ref() == Some(grants) {
            return Ok(());
        }
        let file = self.grants.path().display();
        Err(format!("{file} does not have what was written to it"))
    }

    /// The server itself. Its environment has only what it needs: workerd would send traces to
    /// wherever a variable of the person's shell says.
    fn server(&self) -> Result<Command, String> {
        let grants = self.grants()?;
        let program = self.program();
        program::version(&program)?;
        let data = self.directory().join("data");
        program::private(&data).map_err(|e| format!("{}: {e}", data.display()))?;
        let mut storage = std::ffi::OsString::from("state=");
        storage.push(&data);
        let mut command = Command::new(program.join("workerd"));
        command
            .arg("serve")
            .arg(program.join("config.capnp"))
            .arg("-d")
            .arg(storage)
            .args(["-s", &format!("ipv4=127.0.0.1:{}", grants.port)])
            .args(["-s", &format!("ipv6=[::1]:{}", grants.port)])
            .env_clear()
            .envs(grants.environment().map_err(|e| e.to_string())?);
        Ok(command)
    }
}

pub fn run(mut args: Args) -> Outcome {
    if args.help(USAGE) {
        return Ok(ExitCode::SUCCESS);
    }
    let action = args.next_word();
    let state = State::from(&mut args)?;
    let place = Place::of(&state);
    let machine = ThisMachine(Service {
        label: "dev.ono-sendai.local".into(),
        arguments: launchd::own(&["local", "run"], &state.0)?,
        stdout: Some(place.log()),
        stderr: place.log(),
        // workerd does not end on SIGTERM while anyone is connected, and needs no goodbye.
        exit_seconds: Some(2),
    });
    match action.as_deref() {
        Some("init") => {
            let options = Init {
                from: args.path("--from")?,
                host: args.option("--host")?.map(HostName::try_from).transpose()?,
                port: args
                    .option("--port")?
                    .map(|port| port.parse())
                    .transpose()?,
                replace_link: args.flag("--replace-link"),
            };
            args.done()?;
            init(&place, &machine, options)?;
        }
        Some("up") => {
            args.done()?;
            up(&place, &machine)?;
        }
        Some("down") => {
            args.done()?;
            down(&place, &machine)?;
        }
        Some("status") => {
            args.done()?;
            return status(&place);
        }
        Some("allow") => {
            let [name, line] = words(args, "ono local allow NAME PASSKEY")?;
            allow(
                &place,
                &machine,
                Passkey::parse(Name::try_from(name)?, &line)?,
            )?;
        }
        Some("token") => {
            let [name] = words(args, "ono local token NAME")?;
            token(&place, &machine, Name::try_from(name)?)?;
        }
        Some("revoke") => {
            let [name] = words(args, "ono local revoke NAME")?;
            revoke(&place, &machine, &Name::try_from(name)?)?;
        }
        Some("run") => {
            args.done()?;
            // Replaces this process, so that whoever stops it stops the server.
            return Err(format!("workerd: {}", place.server()?.exec()));
        }
        _ => return Err(USAGE.into()),
    }
    Ok(ExitCode::SUCCESS)
}

fn words<const N: usize>(args: Args, usage: &str) -> Result<[String; N], String> {
    let words = args.rest()?;
    words.try_into().map_err(|_| format!("usage: {usage}"))
}

#[derive(Default)]
struct Init {
    from: Option<PathBuf>,
    host: Option<HostName>,
    port: Option<Port>,
    replace_link: bool,
}

fn init(place: &Place, machine: &impl Machine, options: Init) -> Result<(), String> {
    let _lock = place.lock()?;
    match &options.from {
        Some(from) => drop(program::version(from)?),
        None if place.program().exists() => {}
        None => return Err("--from is missing: what `build:local` made".into()),
    }
    let old = place.find_grants()?;
    let link = Link::load(&place.state).map_err(|e| e.to_string())?;
    let host = options
        .host
        .or_else(|| old.as_ref().map(|old| old.host.name.clone()))
        .or_else(|| link.as_ref().map(|link| link.host.clone()))
        .ok_or("--host is missing: a name for this machine, such as mac")?;
    let port = options
        .port
        .or_else(|| old.as_ref().map(|old| old.port))
        .unwrap_or(Port::DEFAULT);
    let worker = WorkerUrl::of_this_machine(port.number());

    // The approval counts for every state directory of this user.
    let ours = old.as_ref().map(|old| worker_of(old.port));
    let approved = place.approvals.worker();
    let elsewhere = link
        .iter()
        .map(|link| &link.worker)
        .chain(&approved)
        .find(|found| **found != worker && Some(*found) != ours.as_ref());
    if let Some(elsewhere) = elsewhere
        && !options.replace_link
    {
        return Err(format!(
            "this machine is linked to {elsewhere}, and onod has one worker at a time. \
             Pass --replace-link to leave that one"
        ));
    }
    machine.asks_for_a_password()?;
    let was_running = machine.keeps_running()?;
    if !was_running && let Some(old) = &old {
        // Its program and data must not change under it.
        stopped(old.port)?;
    }
    if !was_running || old.as_ref().is_some_and(|old| old.port != port) {
        server::can_listen(port)?;
    }

    let token = match link {
        Some(link)
            if link.worker == worker
                && link.host == host
                && old
                    .as_ref()
                    .is_some_and(|old| old.host.token_sha256 == link.token.sha256()) =>
        {
            link.token
        }
        _ => Token::random().map_err(|e| e.to_string())?,
    };
    let mut fresh = None;
    let (agents, passkeys) = match &old {
        Some(old) => (old.agents.clone(), old.passkeys.clone()),
        None => {
            let token = Token::random().map_err(|e| e.to_string())?;
            let agents = Agents::new(Name::try_from("agents".to_owned())?, &token);
            fresh = Some(token);
            (vec![agents], vec![])
        }
    };
    let grants = Grants {
        port,
        host: Host {
            name: host.clone(),
            token_sha256: token.sha256(),
        },
        agents,
        passkeys,
    };
    let link = Link {
        worker,
        host,
        token,
    };
    let staged = options
        .from
        .map(|from| program::stage(&from, &place.directory()))
        .transpose()
        .map_err(|e| format!("the program could not be copied: {e}"))?;

    if old.as_ref() != Some(&grants) || !place.approvals.allow(&link) {
        machine.say(&format!(
            "Linking this machine to {} as {}.",
            link.worker, link.host
        ));
        let text = |value: serde_json::Result<String>| value.map_err(|e| e.to_string());
        let files = [
            (place.grants.path(), text(serde_json::to_string(&grants))?),
            (
                place.approvals.file(),
                text(serde_json::to_string(&Approval::from(&link)))?,
            ),
        ];
        machine.as_administrator(&admin::write(&files)?)?;
        place.check_written(&grants)?;
    }
    if let Some(token) = fresh {
        show(machine, &grants, token);
    }
    let state = State(place.state.clone());
    let mut config = state.load()?;
    config.path = std::env::var("PATH").ok();
    link.save(&place.state)
        .map_err(|e| format!("{}: {e}", place.state.display()))?;
    state.save(&config)?;
    machine.say(&state.transcripts());

    if was_running {
        machine.stop()?;
    }
    let swapped = staged.map(|staged| program::swap(&staged, &place.directory()));
    // Also if that failed, since the old program is as good as before.
    if was_running {
        machine.start()?;
    }
    if let Some(copy) = swapped.transpose()?.flatten() {
        machine.say(&format!(
            "Another version of workerd wrote the data. A copy is in {}.",
            copy.display()
        ));
    }
    if was_running {
        ready(place, port, port, |_| true)?;
        machine.say(&format!("The server runs again at {}.", port.page()));
    } else {
        machine.say("Ready. Start the server with `ono local up`.");
    }
    Ok(())
}

fn worker_of(port: Port) -> WorkerUrl {
    WorkerUrl::of_this_machine(port.number())
}

/// The one time that a token is shown.
fn show(machine: &impl Machine, grants: &Grants, token: Token) {
    machine.say(&format!(
        "\nAgents reach the worker at {}/mcp with this token. It is not shown again:\n\n  {}\n",
        worker_of(grants.port),
        String::from(token)
    ));
}

fn up(place: &Place, machine: &impl Machine) -> Result<(), String> {
    let _lock = place.lock()?;
    let grants = place.grants()?;
    // Or launchd would try in vain, and only the log would say why.
    program::version(&place.program())?;
    let port = grants.port;
    if machine.keeps_running()? {
        let is_ready = matches!(server::health(port, port), Health::Ready(_));
        if is_ready && machine.is_current()? {
            machine.say(&format!("The server runs already, at {}.", port.page()));
            return Ok(());
        }
    } else {
        server::can_listen(port)?;
    }
    machine.start()?;
    ready(place, port, port, |_| true)?;
    machine.say(&format!(
        "The server runs now and at every login, at {}.",
        port.page()
    ));
    if grants.passkeys.is_empty() {
        machine.say("Open that page to make a passkey. It shows how to let it in.");
    }
    Ok(())
}

fn down(place: &Place, machine: &impl Machine) -> Result<(), String> {
    let _lock = place.lock()?;
    if !machine.stop()? {
        return Err("launchd does not run the server".into());
    }
    machine.say(
        "The server is stopped, and does not start at the next login. Its data stays.\n\
         onod goes on looking for it. `ono link --remove` ends that too.",
    );
    Ok(())
}

fn allow(place: &Place, machine: &impl Machine, passkey: Passkey) -> Result<(), String> {
    let _lock = place.lock()?;
    let mut grants = place.grants()?;
    if let Some(known) = grants.passkeys.iter().find(|p| p.id == passkey.id) {
        machine.say(&format!(
            "This passkey is allowed already, as {}.",
            known.name
        ));
        return Ok(());
    }
    if grants.has(&passkey.name) {
        return Err(format!(
            "there is a {name} already. Put another name into the line, \
             or first run `ono local revoke {name}`",
            name = passkey.name
        ));
    }
    machine.asks_for_a_password()?;
    // An agent can show a line of its own.
    machine.say(&format!(
        "Whoever has this passkey can sign in as you, on {}.\n\
         Go on only if your browser shows the same one:\n\n  {}\n\n{RESTARTS}",
        passkey.port.page(),
        passkey.id
    ));
    grants.passkeys.push(passkey.clone());
    place.write_grants(machine, &grants)?;
    let id = &passkey.id;
    apply(place, machine, &grants, passkey.port, |ids| {
        ids.contains(id)
    })
    .map_err(|e| format!("{e}\n`ono local revoke {}` undoes this", passkey.name))?;
    machine.say(&format!("{} is allowed.", passkey.name));
    Ok(())
}

fn token(place: &Place, machine: &impl Machine, name: Name) -> Result<(), String> {
    let _lock = place.lock()?;
    let mut grants = place.grants()?;
    if grants.has(&name) {
        return Err(format!("there is a {name} already"));
    }
    machine.asks_for_a_password()?;
    machine.say(&format!("Making a token for agents, {name}. {RESTARTS}"));
    let token = Token::random().map_err(|e| e.to_string())?;
    grants.agents.push(Agents::new(name, &token));
    place.write_grants(machine, &grants)?;
    show(machine, &grants, token);
    apply(place, machine, &grants, grants.port, |_| true)
}

fn revoke(place: &Place, machine: &impl Machine, name: &Name) -> Result<(), String> {
    let _lock = place.lock()?;
    let mut grants = place.grants()?;
    if !grants.has(name) {
        return Err(format!("there is no {name}: see `ono local status`"));
    }
    machine.say(&format!("Taking back {name}. {RESTARTS}"));
    let revoked = grants.passkeys.iter().find(|p| p.name == *name).cloned();
    grants.agents.retain(|agents| agents.name != *name);
    grants.passkeys.retain(|passkey| passkey.name != *name);
    place.write_grants(machine, &grants)?;
    let page = revoked.as_ref().map_or(grants.port, |p| p.port);
    apply(place, machine, &grants, page, |ids| {
        !revoked.as_ref().is_some_and(|p| ids.contains(&p.id))
    })?;
    machine.say(&format!(
        "{name} is taken back, and every session has ended."
    ));
    Ok(())
}

/// The server reads its lists only when it starts.
fn apply(
    place: &Place,
    machine: &impl Machine,
    grants: &Grants,
    page: Port,
    wanted: impl Fn(&[grants::Base64Url]) -> bool,
) -> Result<(), String> {
    let unfinished =
        |e| format!("The list is changed, but the server may still use the old one: {e}");
    if machine.keeps_running().map_err(unfinished)? {
        machine.restart().map_err(unfinished)?;
        return ready(place, grants.port, page, wanted);
    }
    stopped(grants.port).map_err(unfinished)?;
    machine.say("The server does not run. It uses the new list after `ono local up`.");
    Ok(())
}

/// Fails if it runs although nobody here started it, as with `ono local run`.
fn stopped(port: Port) -> Result<(), String> {
    if server::health(port, port) == Health::Down {
        return Ok(());
    }
    Err(format!(
        "something runs on port {port} that `ono local up` did not start. \
         If it is `ono local run`, start it again"
    ))
}

fn ready(
    place: &Place,
    port: Port,
    page: Port,
    wanted: impl Fn(&[grants::Base64Url]) -> bool,
) -> Result<(), String> {
    server::wait(port, page, wanted).map_err(|e| {
        let log = place.log();
        format!("the server is not ready: {e}. Its log is {}", log.display())
    })
}

fn status(place: &Place) -> Outcome {
    let grants = place.grants()?;
    let checks = checks_of(place, &grants);
    for (line, _) in &checks {
        println!("{line}");
    }
    let state = State(place.state.clone());
    match Client::connect(&state).and_then(|mut onod| onod.ask(&Request::Status)) {
        Ok(Response::Status { status }) => println!("onod: {}", describe(&status.worker)),
        _ => println!("onod does not run"),
    }
    for passkey in &grants.passkeys {
        println!("passkey {} on {}", passkey.name, passkey.port.page());
    }
    for agents in &grants.agents {
        println!("token {} for agents", agents.name);
    }
    let good = checks.iter().all(|(_, ok)| *ok);
    Ok(if good {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// For `ono doctor`. Nothing if this machine does not use a local server.
pub fn checks(state: &State) -> Vec<(String, bool)> {
    checks_at(&Place::of(state))
}

fn checks_at(place: &Place) -> Vec<(String, bool)> {
    if !place.program().exists() {
        return vec![];
    }
    let grants = match place.grants() {
        Ok(grants) => grants,
        Err(error) => return vec![(format!("the local server: {error}"), false)],
    };
    // It may have been left for another worker.
    match Link::load(&place.state) {
        Ok(None) => vec![],
        Ok(Some(link)) if link.worker != worker_of(grants.port) => vec![],
        _ => checks_of(place, &grants),
    }
}

fn checks_of(place: &Place, grants: &Grants) -> Vec<(String, bool)> {
    let page = grants.port.page();
    let server = match (
        program::version(&place.program()),
        server::health(grants.port, grants.port),
    ) {
        (Err(error), _) => (format!("the local server is not whole: {error}"), false),
        (Ok(version), Health::Ready(_)) => (
            format!("the local server runs at {page}, with workerd {version}"),
            true,
        ),
        (_, Health::Down) => (
            "the local server does not run: use `ono local up`".into(),
            false,
        ),
        (_, Health::Strange) => (
            format!("something else than the local server answers at {page}"),
            false,
        ),
        (_, Health::Misconfigured) => (
            format!(
                "nobody can sign in at {page}, because a passkey is wrong: see {}",
                place.log().display()
            ),
            false,
        ),
    };
    let fits = |link: &Link| {
        link.worker == worker_of(grants.port)
            && link.host == grants.host.name
            && link.token.sha256() == grants.host.token_sha256
            && place.approvals.allow(link)
    };
    let link = match Link::load(&place.state) {
        Ok(Some(link)) if fits(&link) => (format!("onod is linked to it as {}", link.host), true),
        Ok(_) => (
            "onod is not linked to the local server: run `ono local init` again".into(),
            false,
        ),
        Err(error) => (format!("the link of onod: {error}"), false),
    };
    vec![server, link]
}
