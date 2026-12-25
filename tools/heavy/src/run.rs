//! `heavy run` and the guard that it starts.

use crate::command::Command;
use crate::exit;
use crate::family::Member;
use crate::files::{Folder, Job, JobFile, Reason, Stage};
use crate::front::{Child, Children, Front, NotStarted, Step, Told};
use crate::guard::{Guard, Next};
use crate::others::Others;
use crate::request::Request;
use crate::settings::{Settings, gb};
use crate::signals::{self, Arrived, Signals};
use crate::system::{Identity, MARK, Mark, Real, System};
use crate::variables::{self, Machine};
use crate::waiter::{Asked, Turn, Waiter, too_much};
use crate::watch::Awake;
use crate::{clock, journal, nested};
use std::collections::BTreeMap;
use std::env;
use std::ffi::{CStr, OsStr, OsString, c_int};
use std::fs::{self, File};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// Why nothing was run, and the exit code for it.
#[derive(Debug)]
pub struct Failed(pub i32, pub String);

impl From<io::Error> for Failed {
    fn from(error: io::Error) -> Failed {
        Failed(exit::INTERNAL, error.to_string())
    }
}

pub fn say(text: &str) {
    use std::io::Write;
    // The caller may have closed it.
    let _ = writeln!(io::stderr(), "heavy: {text}");
}

/// Of the account, whatever `HOME` says: with another folder, a caller would get a queue of its own.
fn home() -> io::Result<PathBuf> {
    const ROOM: usize = 16 << 10;
    let mut buffer = vec![0; ROOM];
    let mut found = std::mem::MaybeUninit::<libc::passwd>::zeroed();
    let mut result = std::ptr::null_mut();
    // SAFETY: the buffer has so much room, and the entry is read only if the call says that it is there.
    unsafe {
        let error = libc::getpwuid_r(
            libc::geteuid(),
            found.as_mut_ptr(),
            buffer.as_mut_ptr(),
            ROOM,
            &mut result,
        );
        if error != 0 || result.is_null() {
            return Err(io::Error::other("this account has no home folder"));
        }
        let folder = CStr::from_ptr((*result).pw_dir);
        Ok(PathBuf::from(OsStr::from_bytes(folder.to_bytes())))
    }
}

/// Where the queue and its settings are.
#[derive(Clone, Debug)]
pub struct Places {
    pub state: PathBuf,
    pub settings: PathBuf,
}

impl Places {
    /// A folder of its own is for tests, and has its settings inside.
    pub fn new(state: Option<PathBuf>) -> io::Result<Places> {
        if let Some(state) = state {
            let state = std::path::absolute(state)?;
            let settings = state.join("settings.json");
            return Ok(Places { state, settings });
        }
        let home = home()?;
        Ok(Places {
            state: home.join(".local/state/heavy"),
            settings: home.join(".config/heavy/settings.json"),
        })
    }
}

/// Returns the exit code.
pub fn run(request: &Request) -> Result<i32, Failed> {
    let places = Places::new(request.state.clone())?;
    let folder = Folder::open(places.state.clone()).map_err(|error| {
        let place = places.state.display();
        Failed(exit::INTERNAL, format!("cannot use {place}: {error}"))
    })?;
    let mut system = Real::new();
    let own = system.own()?;
    if let Some(outer) = nested::outer(&folder, &mut system, own)? {
        nested::is_looked_after(&folder, &outer).map_err(|why| Failed(exit::INTERNAL, why))?;
        return Ok(become_the_command(&request.command));
    }
    let refused = |why: String| Failed(exit::REFUSED, format!("refused: {why}"));
    let settings = Settings::read(&places.settings).map_err(|error| refused(error.to_string()))?;
    let need = request
        .need(&settings, |name| env::var(name).ok())
        .map_err(refused)?;
    if let Some(why) = too_much(need, &settings) {
        return Err(refused(why));
    }
    let asked = Asked {
        need,
        command: request
            .command
            .iter()
            .map(|word| word.to_string_lossy().into_owned())
            .collect(),
        folder: env::current_dir()?,
    };
    let waiter = {
        let _held = folder.queue.take(tell_of_the_holder)?;
        Waiter::ask(&folder, own.id, asked)?
    };
    let file = wait(waiter, &places, &folder, &mut system)?;
    let id = file.id;
    match Runner::new(&folder, system, file, &request.command, &settings) {
        Ok(runner) => runner.run(),
        Err(error) => {
            // Nothing has been started.
            folder.remove(id)?;
            Err(error.into())
        }
    }
}

fn tell_of_the_holder(holder: i32) {
    say(&format!(
        "waiting for process {holder}, which holds the lock of the queue. If it is halted, continue or end it"
    ));
}

fn become_the_command(command: &[OsString]) -> i32 {
    let Some((program, arguments)) = command.split_first() else {
        return exit::NOT_FOUND;
    };
    let error = std::process::Command::new(program).args(arguments).exec();
    say(&format!("{}: {error}", program.display()));
    if error.kind() == io::ErrorKind::NotFound {
        exit::NOT_FOUND
    } else {
        exit::CANNOT_RUN
    }
}

fn wait(
    mut waiter: Waiter,
    places: &Places,
    folder: &Folder,
    system: &mut Real,
) -> Result<JobFile, Failed> {
    const PAUSE: Duration = Duration::from_millis(500);
    let mut others = Others::new(waiter.file.front);
    let mut told = false;
    loop {
        let settings = Settings::read(&places.settings);
        let turn = {
            let _held = folder.queue.take(tell_of_the_holder)?;
            match settings {
                Ok(settings) => waiter.look(folder, system, &settings, clock::now())?,
                Err(error) => {
                    folder.remove(waiter.file.id)?;
                    Turn::Refused(error.to_string())
                }
            }
        };
        match turn {
            Turn::Start => return Ok(waiter.file),
            Turn::Refused(why) => {
                return Err(Failed(exit::REFUSED, format!("refused: {why}")));
            }
            Turn::Wait(why) => {
                if !told {
                    let need = waiter.file.need;
                    let (id, memory, cores) = (waiter.file.id, gb(need.memory), need.cores);
                    say(&format!(
                        "job {id} waits to reserve {memory} and {cores} cores: {why}"
                    ));
                    told = true;
                }
            }
        }
        let jobs = folder.jobs()?;
        let is_busy = others.look(&jobs, folder, system, clock::now())?;
        std::thread::sleep(if is_busy { PAUSE / 10 } else { PAUSE });
    }
}

/// A file that only this job has open, and its device and number.
fn marked_file(folder: &Folder, id: u64) -> io::Result<(OwnedFd, (u64, u64))> {
    const MOST: usize = 100;
    for _ in 0..MOST {
        let mark = open_and_delete(&folder.root().join(format!("{id}.mark")))?;
        let about = File::from(mark.try_clone()?).metadata()?;
        // The kernel gives the device as 32 bits elsewhere.
        let file = (about.dev() & u64::from(u32::MAX), about.ino());
        // A program that reads every new file can have opened it before it was deleted. It would be stopped with the job.
        if !another_has_open(file)? {
            return Ok((mark, file));
        }
    }
    Err(io::Error::other(
        "another program opens every file of its folder at once",
    ))
}

fn another_has_open(file: (u64, u64)) -> io::Result<bool> {
    let mut system = Real::new();
    let own = system.own()?.id;
    let mark = Mark {
        // That nobody has.
        word: crate::files::random_word()?,
        file: Some(file),
    };
    let all = system.processes()?;
    Ok(all
        .iter()
        .any(|process| process.id != own && system.shows(process, &mark)))
}

/// Nothing can open it any more once this returns.
fn open_and_delete(path: &Path) -> io::Result<OwnedFd> {
    /// Above those that programs give out themselves.
    const FROM: c_int = 200;
    let file = File::create(path)?;
    fs::remove_file(path)?;
    // The command and the guard are to have it, and nothing else is started.
    // SAFETY: the file is open, and what comes back is a new handle that nothing else has.
    unsafe {
        let mut high = libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, FROM);
        if high < 0 {
            high = libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 3);
        }
        if high < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedFd::from_raw_fd(high))
    }
}

/// How the command ended.
#[derive(Clone, Copy, Debug)]
enum End {
    Code(c_int),
    Signal(c_int),
}

struct Runner<'a> {
    folder: &'a Folder,
    system: Real,
    front: Front,
    children: Programs,
    signals: Signals,
}

struct Programs {
    state: PathBuf,
    mark: Option<OwnedFd>,
    command: Command,
    /// Process IDs of children that nobody has waited for yet, so nothing else can have them.
    guard: Option<c_int>,
    guard_refused: bool,
    main: Option<c_int>,
    end: Option<End>,
    /// It never became the command. Linux says so only once it has ended.
    failure: Option<NotStarted>,
    held_back: Vec<c_int>,
    /// By the terminal, or by itself.
    halted: bool,
    runs: bool,
}

impl<'a> Runner<'a> {
    fn new(
        folder: &'a Folder,
        system: Real,
        mut file: JobFile,
        command: &[OsString],
        settings: &Settings,
    ) -> io::Result<Runner<'a>> {
        let signals = Signals::catch()?;
        let mark = if cfg!(target_os = "macos") {
            let (mark, number) = marked_file(folder, file.id)?;
            file.mark.file = Some(number);
            Some(mark)
        } else {
            adopt_orphans(&file)?;
            None
        };
        let command = Command::new(command, variables_of(&file, settings)?)?;
        let children = Programs {
            state: folder.root().to_owned(),
            mark,
            command,
            guard: None,
            guard_refused: false,
            main: None,
            end: None,
            failure: None,
            held_back: Vec::new(),
            halted: false,
            runs: false,
        };
        Ok(Runner {
            folder,
            system,
            front: Front::new(file),
            children,
            signals,
        })
    }

    fn run(mut self) -> Result<i32, Failed> {
        const PATIENCE: Duration = Duration::from_secs(5);
        let mut fails_since = None;
        let mut awake = Awake::default();
        let (told, job) = loop {
            self.children.reap();
            let now = clock::now();
            let step = self
                .front
                .step(self.folder, &mut self.system, &mut self.children, now);
            match step {
                Ok(Step::Leave(told, job)) => break (told, job),
                Ok(Step::GoOn) => fails_since = None,
                Err(error) => {
                    let now = awake.at(now);
                    let since = *fails_since.get_or_insert(now);
                    if now.saturating_sub(since) > PATIENCE {
                        self.children.kill_command();
                        return Err(Failed(
                            exit::INTERNAL,
                            format!("ended its command, because its files cannot be used: {error}"),
                        ));
                    }
                }
            }
            self.children.follow_a_halt();
            let is_steady = self.front.command_runs();
            let pause = Duration::from_millis(if is_steady { 100 } else { 10 });
            for arrived in self.signals.wait(pause) {
                self.children.pass_on(arrived);
            }
        };
        let told = match (told, self.children.failure) {
            (Told::ItsOwnEnd, Some(NotStarted(code))) => Told::NotStarted(code),
            _ => told,
        };
        self.tell(told, job.as_deref());
        Ok(match told {
            Told::ItsOwnEnd => match self.children.end {
                Some(End::Code(code)) => code,
                Some(End::Signal(signal)) => signals::end_by(signal),
                None => exit::INTERNAL,
            },
            Told::NotStarted(code) => code,
            Told::Stopped(Reason::OverBudget(_)) => exit::OVER_BUDGET,
            Told::Stopped(Reason::MemoryIsLow) => exit::MEMORY_IS_LOW,
            Told::Stopped(Reason::NoGuardLives) | Told::CannotGuard | Told::Lost => exit::INTERNAL,
        })
    }

    fn tell(&self, told: Told, job: Option<&Job>) {
        const MOST: usize = 10;
        match told {
            Told::CannotGuard => {
                say("refused: no guard can work here. The log of the queue says why");
            }
            Told::Lost => say("its files are gone, so its job was stopped"),
            Told::NotStarted(code) => {
                let program = self.front.file.command.first().map_or("", String::as_str);
                say(&format!(
                    "{program}: {}",
                    if code == exit::NOT_FOUND {
                        "not found"
                    } else {
                        "cannot be run"
                    }
                ));
            }
            Told::Stopped(reason) => {
                let why = job.map(|job| journal::reason(job, reason));
                say(&format!("stopped the job: {}", why.unwrap_or_default()));
            }
            Told::ItsOwnEnd => {}
        }
        let Some(job) = job else { return };
        let by_guards = job.guards.iter().flat_map(|guard| &guard.stopped);
        let stopped: Vec<_> = by_guards.chain(&self.front.stopped).collect();
        let is_left = matches!(told, Told::ItsOwnEnd);
        for one in stopped.iter().take(MOST) {
            let why = if is_left {
                ": the command had left it behind"
            } else {
                ""
            };
            say(&(journal::stopped(one) + why));
        }
        if stopped.len() > MOST {
            say(&format!("and {} more", stopped.len() - MOST));
        }
        if !matches!(told, Told::NotStarted(_) | Told::CannotGuard) {
            self.tell_of_its_use(job);
        }
    }

    fn tell_of_its_use(&self, job: &Job) {
        let (peak, reserved) = (job.peak(), job.file.need.memory);
        let text = format!("used at most {} of {}", gb(peak), gb(reserved));
        journal::note(self.folder, &format!("{}: {text}", journal::title(job)));
        let others_wait = self
            .folder
            .jobs()
            .is_ok_and(|jobs| jobs.iter().any(|job| job.file.stage == Stage::Waiting));
        if peak < reserved / 2 && others_wait {
            say(&format!(
                "it {text} while others waited. --memory or HEAVY_GB can reserve less"
            ));
        }
    }
}

/// The variables of the caller, and what the job is told of its reservation.
fn variables_of(file: &JobFile, settings: &Settings) -> io::Result<BTreeMap<OsString, OsString>> {
    let machine = Machine {
        memory: processes::total_memory()?,
        cores: std::thread::available_parallelism()?
            .get()
            .try_into()
            .unwrap_or(settings.limits.cores),
    };
    let (values, lowered) = variables::for_job(file.need, machine, |name| env::var(name).ok());
    if !lowered.is_empty() {
        say(&format!(
            "lowered {} to what the job reserved",
            lowered.join(", ")
        ));
    }
    let mut all: BTreeMap<OsString, OsString> = env::vars_os().collect();
    all.extend(
        values
            .into_iter()
            .map(|(name, value)| (name.into(), value.into())),
    );
    all.insert(MARK.into(), file.mark.word.clone().into());
    Ok(all)
}

/// On Linux, orphans of the job become children of the front. Not if it already has children, because theirs would come too.
#[cfg(target_os = "linux")]
fn adopt_orphans(file: &JobFile) -> io::Result<()> {
    const ON: libc::c_ulong = 1;
    let mut system = Real::new();
    let own = file.front.unique;
    if system
        .processes()?
        .iter()
        .any(|process| process.parent == own)
    {
        return Err(io::Error::other(
            "it was started by exec from a shell that still has other children. Start it without exec",
        ));
    }
    // SAFETY: it takes numbers only.
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, ON) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn adopt_orphans(_file: &JobFile) -> io::Result<()> {
    Ok(())
}

impl Programs {
    /// Hears how its children are. On Linux, orphans of the job are among them.
    fn reap(&mut self) {
        loop {
            let mut status = 0;
            // SAFETY: it writes one number.
            let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG | libc::WUNTRACED) };
            if pid <= 0 {
                return;
            }
            if libc::WIFSTOPPED(status) {
                // SIGSTOP comes from a guard or a debugger, and is not for the front.
                self.halted |=
                    Some(pid) == self.main && self.runs && libc::WSTOPSIG(status) != libc::SIGSTOP;
            } else if Some(pid) == self.main {
                self.main = None;
                self.end = Some(self.how(status));
            } else if Some(pid) == self.guard {
                self.guard = None;
                self.guard_refused =
                    libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == exit::INTERNAL;
            }
        }
    }

    fn how(&mut self, status: c_int) -> End {
        self.failure = self.command.failure();
        if let Some(NotStarted(code)) = self.failure {
            End::Code(code)
        } else if libc::WIFSIGNALED(status) {
            End::Signal(libc::WTERMSIG(status))
        } else {
            End::Code(libc::WEXITSTATUS(status))
        }
    }

    /// The command cannot hear before it runs, and may not be there yet.
    fn pass_on(&mut self, arrived: Arrived) {
        if !self.runs {
            self.held_back.push(arrived.signal);
        } else if !arrived.from_terminal {
            // The terminal has sent the others to the command too.
            self.signal_command(arrived.signal);
        }
    }

    fn signal_command(&self, signal: c_int) {
        if let Some(pid) = self.main {
            // SAFETY: it takes numbers only, and nobody has waited for this child yet.
            unsafe { libc::kill(pid, signal) };
        }
    }

    fn kill_command(&mut self) {
        self.signal_command(libc::SIGKILL);
        while self.main.is_some() {
            self.reap();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// After Ctrl-Z, the shell waits for this process to halt too, and continues both.
    fn follow_a_halt(&mut self) {
        let is_halted = |pid| processes::about(pid).is_some_and(|about| about.is_halted);
        // Both may have been continued already.
        if std::mem::take(&mut self.halted) && self.main.is_some_and(is_halted) {
            // SAFETY: it takes numbers only.
            unsafe { libc::raise(libc::SIGSTOP) };
            self.signal_command(libc::SIGCONT);
        }
    }
}

impl Children for Programs {
    fn start_guard(&mut self, job: &JobFile) -> io::Result<Identity> {
        self.guard_refused = false;
        let mut command = std::process::Command::new(env::current_exe()?);
        command
            .arg("guard")
            .arg(&self.state)
            .args([job.id.to_string(), job.guard.to_string()])
            .arg(
                self.mark
                    .as_ref()
                    .map_or(-1, AsRawFd::as_raw_fd)
                    .to_string(),
            )
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: setsid may be called there.
        unsafe {
            command.pre_exec(|| {
                // Nothing that is sent to the terminal's programs reaches it.
                libc::setsid();
                Ok(())
            });
        }
        let child = command.spawn()?;
        let pid = c_int::try_from(child.id()).map_err(io::Error::other)?;
        self.guard = Some(pid);
        let found = Real::new().process(pid);
        found
            .map(|found| found.id)
            .ok_or_else(|| io::Error::other("the guard ended at once"))
    }

    fn guard(&mut self) -> Child<bool> {
        self.reap();
        match self.guard {
            Some(_) => Child::Runs,
            None => Child::Ended(self.guard_refused),
        }
    }

    fn end_guard(&mut self) {
        // One that is done ends by itself.
        for round in 0.. {
            self.reap();
            let Some(pid) = self.guard else { return };
            if round == 25 {
                // SAFETY: it takes numbers only, and nobody has waited for this child yet.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn start_command(&mut self) -> Result<Member, NotStarted> {
        let pid = self.command.start_halted()?;
        self.main = Some(pid);
        let Some(found) = Real::new().process(pid) else {
            // It would stay halted for ever.
            self.kill_command();
            return Err(NotStarted(exit::INTERNAL));
        };
        Ok(Member::from(found))
    }

    fn let_command_go(&mut self) {
        // While it is halted, it gets each of them once, also if the terminal has sent it one already.
        for signal in std::mem::take(&mut self.held_back) {
            self.signal_command(signal);
        }
        self.signal_command(libc::SIGCONT);
        self.runs = true;
    }

    fn command(&mut self) -> Child<()> {
        self.reap();
        if self.main.is_some() {
            Child::Runs
        } else {
            Child::Ended(())
        }
    }
}

/// Takes what `start_guard` gives. Returns the exit code.
pub fn guard(arguments: &[OsString]) -> i32 {
    let numbers: Vec<Option<i64>> = arguments
        .iter()
        .map(|argument| argument.to_str()?.parse().ok())
        .collect();
    let ([state, ..], [_, Some(id), Some(number), Some(mark)]) = (arguments, &numbers[..]) else {
        return exit::REFUSED;
    };
    let (Ok(id), Ok(number)) = (u64::try_from(*id), u32::try_from(*number)) else {
        return exit::REFUSED;
    };
    close_all_but(*mark);
    let state = state.clone();
    let work = move || match guard_job(Path::new(&state), id, number) {
        Ok(()) => 0,
        Err(Failed(code, _)) => code,
    };
    // With a small stack, all of which stays in memory.
    let thread = std::thread::Builder::new().stack_size(1 << 20).spawn(work);
    thread
        .ok()
        .and_then(|thread| thread.join().ok())
        .unwrap_or(1)
}

/// The caller's files are not the guard's. Somebody may wait for the other end of a pipe to be closed.
fn close_all_but(mark: i64) {
    // SAFETY: nothing of this process has been opened yet.
    unsafe {
        let most = libc::sysconf(libc::_SC_OPEN_MAX).clamp(256, 10_240);
        for number in (3..most).filter(|number| *number != mark) {
            if let Ok(number) = c_int::try_from(number) {
                libc::close(number);
            }
        }
    }
}

fn guard_job(state: &Path, id: u64, number: u32) -> Result<(), Failed> {
    const PAUSE: Duration = Duration::from_millis(150);
    const SHORT: Duration = Duration::from_millis(20);
    // It works without that too.
    let _ = processes::keep_stack_in_ram();
    let folder = Folder::open(state.to_owned())?;
    let mut system = Real::new();
    system.check().map_err(|error| {
        journal::note(&folder, &format!("job {id}: refused: {error}"));
        Failed(exit::INTERNAL, error.to_string())
    })?;
    let fails = |error: io::Error| {
        journal::note(&folder, &format!("job {id}: guard {number} ends: {error}"));
        Failed(1, error.to_string())
    };
    system.listen().map_err(fails)?;
    let own = system.own().map_err(fails)?;
    let guard = Guard::new(&folder, id, number, own.id, &mut system);
    let Some(mut guard) = guard.map_err(fails)? else {
        return Ok(());
    };
    let is_real = Places::new(None).is_ok_and(|places| places.state == state);
    let places = Places::new((!is_real).then(|| state.to_owned()))?;
    let mut settings = Settings::read(&places.settings).map_err(fails)?;
    loop {
        // If it makes no sense any more, what it said before still holds.
        settings = Settings::read(&places.settings).unwrap_or(settings);
        let next = guard.look(&folder, &mut system, &settings, clock::now());
        match next.map_err(fails)? {
            Next::Done => return Ok(()),
            Next::Look => std::thread::sleep(PAUSE),
            Next::LookSoon => std::thread::sleep(SHORT),
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_another_program_has_opened_is_no_mark() {
        let path = env::temp_dir().join(format!("heavy-mark-{}", std::process::id()));
        let file = File::from(open_and_delete(&path).unwrap());
        let about = file.metadata().unwrap();
        let number = (about.dev() & u64::from(u32::MAX), about.ino());
        assert!(!another_has_open(number).unwrap());
        let mut reader = std::process::Command::new("/bin/sleep")
            .arg("300")
            .stdin(file.try_clone().unwrap())
            .spawn()
            .unwrap();
        let has_open = another_has_open(number);
        reader.kill().unwrap();
        reader.wait().unwrap();
        assert!(has_open.unwrap());
    }
}
