//! A queue of its own for each test, with limits of a few hundred MB. The memory of the machine is read from a file.
#![allow(dead_code)]

use heavy::files::{Folder, Job};
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

pub const LONG: Duration = Duration::from_secs(60);

pub fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < LONG, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn wait_for(what: &str, mut is_so: impl FnMut() -> bool) {
    until(what, || is_so().then_some(()));
}

pub fn runs(pid: i32) -> bool {
    processes::about(pid).is_some()
}

pub fn signal(pid: i32, signal: i32) {
    assert!(pid > 1);
    assert_eq!(
        unsafe { libc::kill(pid, signal) },
        0,
        "signal {signal} to {pid}"
    );
}

/// Are killed with the test, also if nothing else of the job is left to do it.
pub struct Ends(pub Vec<heavy::system::Identity>);

impl Drop for Ends {
    fn drop(&mut self) {
        use heavy::system::{Real, System};
        for one in &self.0 {
            let _ = Real::new().signal(*one, libc::SIGKILL);
        }
    }
}

/// A shell command that keeps so many MB, and then waits.
pub fn eat(mb: u32) -> String {
    format!("perl -e 'my $x = \"\"; $x .= \"a\" x (1 << 20) for 1..{mb}; sleep 300'")
}

pub struct Place {
    root: PathBuf,
}

impl Drop for Place {
    fn drop(&mut self) {
        // Guards stop what a test has left, unless it has killed them too.
        let start = Instant::now();
        let is_busy = |job: &Job| {
            let guard = job.file.guard_is.map(|guard| guard.pid);
            job.is_running() && guard.is_some_and(runs)
        };
        while start.elapsed() < Duration::from_secs(10)
            && self
                .folder()
                .jobs()
                .is_ok_and(|jobs| jobs.iter().any(is_busy))
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Ok(jobs) = self.folder().jobs() {
            for job in jobs {
                let programs = [Some(job.file.front), job.file.guard_is];
                let known: Vec<_> = job.known().map(|member| member.id).collect();
                for one in programs.into_iter().flatten().chain(known) {
                    use heavy::system::{Real, System};
                    let _ = Real::new().signal(one, libc::SIGKILL);
                }
            }
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Place {
    /// 600 MB, 8 cores and 6 jobs. A job reserves 200 MB and one core.
    pub fn new() -> Place {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("heavy-test-{}-{number}", std::process::id());
        let root = fs::canonicalize(std::env::temp_dir()).unwrap().join(name);
        fs::create_dir_all(root.join("state")).unwrap();
        fs::create_dir_all(root.join("work")).unwrap();
        let place = Place { root };
        place.set("");
        place.set_memory(50);
        place
    }

    pub fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    pub fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    /// The usual settings, with these in place of some: `"jobs": 2`.
    pub fn set(&self, changed: &str) {
        let mut all: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
            r#"{"memory_gb": 0.6, "cores": 8, "jobs": 6, "job_memory_gb": 0.2, "cargo_memory_gb": 0.1, "job_cores": 1,
                "spare_below_gb": 0.05}"#,
        )
        .unwrap();
        all.insert(
            "memory_file".into(),
            self.root.join("memory").to_str().into(),
        );
        let changed: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&format!("{{{changed}}}")).unwrap();
        all.extend(changed);
        self.write_settings(&serde_json::to_string(&all).unwrap());
    }

    pub fn write_settings(&self, text: &str) {
        fs::write(self.root.join("new"), text).unwrap();
        fs::rename(self.root.join("new"), self.state().join("settings.json")).unwrap();
    }

    /// In percent.
    pub fn set_memory(&self, available: u32) {
        fs::write(self.root.join("new-memory"), available.to_string()).unwrap();
        fs::rename(self.root.join("new-memory"), self.root.join("memory")).unwrap();
    }

    pub fn heavy(&self, word: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_heavy"));
        command.arg(word).arg("--state").arg(self.state());
        command.current_dir(self.work()).stdin(Stdio::null());
        for name in [
            "HEAVY_GB",
            "HEAVY_CPUS",
            "HEAVY_JOB",
            "JOBS",
            "CARGO_BUILD_JOBS",
            "LEAN_NUM_THREADS",
            "SPOCK_MAX_MEMORY",
        ] {
            command.env_remove(name);
        }
        command
    }

    /// `heavy run` with these options, for a shell script.
    pub fn job(&self, options: &[&str], script: &str) -> Command {
        let mut command = self.heavy("run");
        command.args(options).args(["--", "sh", "-c", script]);
        command
    }

    /// Until it has ended.
    pub fn run(&self, options: &[&str], script: &str) -> Output {
        self.job(options, script).output().unwrap()
    }

    pub fn start(&self, options: &[&str], script: &str) -> Running {
        let mut command = self.job(options, script);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        Running(Some(command.spawn().unwrap()))
    }

    pub fn folder(&self) -> Folder {
        Folder::open(self.state()).unwrap()
    }

    pub fn jobs(&self) -> Vec<Job> {
        self.folder().jobs().unwrap()
    }

    /// The only job, once its guard has seen the command.
    pub fn guarded(&self) -> Job {
        until("a guard knows the command", || {
            let job = self.jobs().into_iter().next()?;
            let main = job.file.main.as_ref()?.id;
            let knows = job.guard()?.known.iter().any(|member| member.id == main);
            knows.then_some(job)
        })
    }

    /// The first of several.
    pub fn guarded_first(&self) -> Job {
        self.guarded()
    }

    /// The process ID that the job writes there.
    pub fn pid(&self, name: &str) -> i32 {
        until(name, || {
            fs::read_to_string(self.work().join(name))
                .ok()?
                .strip_suffix('\n')?
                .trim()
                .parse()
                .ok()
        })
    }

    pub fn has(&self, name: &str) -> bool {
        self.work().join(name).exists()
    }

    pub fn log(&self) -> String {
        fs::read_to_string(self.state().join("log")).unwrap_or_default()
    }

    /// Nothing is reserved any more, and no file of a job is left.
    pub fn is_empty(&self) -> bool {
        self.jobs().is_empty()
    }
}

/// Is killed with the test.
pub struct Running(Option<Child>);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl From<Child> for Running {
    fn from(child: Child) -> Running {
        Running(Some(child))
    }
}

impl Running {
    pub fn pid(&self) -> i32 {
        i32::try_from(self.0.as_ref().unwrap().id()).unwrap()
    }

    pub fn has_ended(&mut self) -> bool {
        self.0.as_mut().unwrap().try_wait().unwrap().is_some()
    }

    pub fn end(mut self) -> Output {
        wait_for("heavy ends", || self.has_ended());
        self.0.take().unwrap().wait_with_output().unwrap()
    }
}

pub fn errors(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
