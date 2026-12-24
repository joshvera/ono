//! A program that launchd starts now and at every login, and again whenever it ends.
use crate::config;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Slightly above launchd's default 20 s ExitTimeOut.
const BOOTOUT_WAIT: Duration = Duration::from_secs(25);
const BOOTOUT_POLL: Duration = Duration::from_millis(100);

/// A LaunchAgent of this user.
pub struct Service {
    pub label: String,
    pub arguments: Vec<String>,
    pub stdout: Option<PathBuf>,
    pub stderr: PathBuf,
    /// How long it may take to end before launchd kills it, if not the default.
    pub exit_seconds: Option<u32>,
}

impl Service {
    /// Replaces an older one, which would keep its old arguments.
    pub fn install(&self) -> Result<(), String> {
        only_on_apple()?;
        let path = self.plist_path()?;
        let write = || -> io::Result<()> {
            if let Some(directory) = path.parent() {
                fs::create_dir_all(directory)?;
            }
            fs::write(&path, self.plist())
        };
        write().map_err(|e| format!("{}: {e}", path.display()))?;
        self.unload()?;
        launchctl(&["bootstrap", &domain()?, &path.to_string_lossy()])
    }

    pub fn restart(&self) -> Result<(), String> {
        launchctl(&["kickstart", "-k", &self.target()?])
    }

    /// It does not start at the next login either. False if there was nothing to remove.
    pub fn remove(&self) -> Result<bool, String> {
        let was_loaded = self.unload()?;
        let path = self.plist_path()?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(was_loaded),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn is_loaded(&self) -> Result<bool, String> {
        only_on_apple()?;
        let status = Command::new("/bin/launchctl")
            .args(["print", &self.target()?])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("launchctl: {e}"))?;
        Ok(status.success())
    }

    /// Whether launchd has read what `install` would write now.
    pub fn is_current(&self) -> Result<bool, String> {
        let written = fs::read_to_string(self.plist_path()?).unwrap_or_default();
        Ok(self.is_loaded()? && written == self.plist())
    }

    /// Returns once launchd has finished, since it loads nothing with this label before.
    fn unload(&self) -> Result<bool, String> {
        let target = self.target()?;
        if let Err(error) = launchctl(&["bootout", &target]) {
            return if self.is_loaded()? {
                Err(error)
            } else {
                Ok(false)
            };
        }
        let deadline = Instant::now() + BOOTOUT_WAIT;
        while self.is_loaded()? {
            if Instant::now() >= deadline {
                let seconds = BOOTOUT_WAIT.as_secs();
                return Err(format!(
                    "timed out after {seconds}s waiting for launchd to unload {target}"
                ));
            }
            thread::sleep(BOOTOUT_POLL);
        }
        Ok(true)
    }

    fn plist_path(&self) -> Result<PathBuf, String> {
        Ok(config::home()?.join(format!("Library/LaunchAgents/{}.plist", self.label)))
    }

    fn target(&self) -> Result<String, String> {
        Ok(format!("{}/{}", domain()?, self.label))
    }

    pub fn plist(&self) -> String {
        let label = escaped(&self.label);
        let arguments: String = self
            .arguments
            .iter()
            .map(|word| format!("    <string>{}</string>\n", escaped(word)))
            .collect();
        let path = |key: &str, path: &Path| {
            let path = escaped(&path.to_string_lossy());
            format!("  <key>{key}</key>\n  <string>{path}</string>\n")
        };
        let stdout = self.stdout.as_deref();
        let stdout = stdout.map_or_else(String::new, |file| path("StandardOutPath", file));
        let stderr = path("StandardErrorPath", &self.stderr);
        let exit = self.exit_seconds.map_or_else(String::new, |seconds| {
            format!("  <key>ExitTimeOut</key>\n  <integer>{seconds}</integer>\n")
        });
        // launchd throttles any other type than Interactive.
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>
{arguments}  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
{stdout}{stderr}{exit}</dict>
</plist>
"#
        )
    }
}

/// This program with these arguments, by its whole path.
pub fn own(arguments: &[&str], state: &Path) -> Result<Vec<String>, String> {
    let ono = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut words = vec![ono.to_string_lossy().into_owned()];
    words.extend(arguments.iter().map(|word| (*word).to_owned()));
    words.extend(["--state".into(), state.to_string_lossy().into_owned()]);
    Ok(words)
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn only_on_apple() -> Result<(), String> {
    if cfg!(target_vendor = "apple") {
        return Ok(());
    }
    Err("there is no launchd here; let your own run `ono daemon run` and `ono local run`".into())
}

fn domain() -> Result<String, String> {
    let output = Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .map_err(|e| format!("id: {e}"))?;
    Ok(format!(
        "gui/{}",
        String::from_utf8_lossy(&output.stdout).trim()
    ))
}

fn launchctl(args: &[&str]) -> Result<(), String> {
    only_on_apple()?;
    let output = Command::new("/bin/launchctl")
        .args(args)
        .output()
        .map_err(|e| format!("launchctl: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(format!("launchctl {}: {}", args.join(" "), error.trim()))
}

#[cfg(test)]
#[cfg(target_vendor = "apple")]
mod tests {
    use super::*;

    fn service(label: &str) -> Service {
        Service {
            label: label.into(),
            arguments: ["/a & b/ono", "daemon", "--state", "/Support/<x>"]
                .map(str::to_owned)
                .into(),
            stdout: None,
            stderr: "/Support/<x>/log".into(),
            exit_seconds: None,
        }
    }

    /// The property list as launchd reads it.
    fn read(service: &Service) -> serde_json::Value {
        let _turn = crate::alone();
        let file = std::env::temp_dir().join(format!("{}-{}", service.label, std::process::id()));
        fs::write(&file, service.plist()).unwrap();
        let output = Command::new("/usr/bin/plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(&file)
            .output()
            .unwrap();
        fs::remove_file(file).unwrap();
        serde_json::from_slice(&output.stdout).unwrap()
    }

    #[test]
    fn the_plist_is_valid_whatever_the_paths_hold() {
        let mut service = service("ono-plist");
        let plist = read(&service);
        let arguments = ["/a & b/ono", "daemon", "--state", "/Support/<x>"];
        assert_eq!(plist["ProgramArguments"], serde_json::json!(arguments));
        assert_eq!(plist["StandardErrorPath"], "/Support/<x>/log");
        assert!(plist["StandardOutPath"].is_null() && plist["ExitTimeOut"].is_null());

        service.stdout = Some("/out".into());
        service.exit_seconds = Some(2);
        let plist = read(&service);
        assert_eq!(plist["StandardOutPath"], "/out");
        assert_eq!(plist["ExitTimeOut"], 2);
    }

    /// launchd throttles any other type. On a busy machine that is enough for onod to miss
    /// the time it has to check a tab between the paste and Enter.
    #[test]
    fn launchd_does_not_throttle_it() {
        assert_eq!(read(&service("ono-type"))["ProcessType"], "Interactive");
    }

    /// With a label of its own, so it leaves the person's services alone.
    #[test]
    #[ignore = "loads a LaunchAgent for some seconds"]
    fn launchd_starts_replaces_restarts_and_removes_it() {
        let _turn = crate::alone();
        let directory = std::env::temp_dir().join(format!("ono-launchd-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let log = directory.join("log");
        // Does not end on SIGTERM, as workerd does not.
        let script =
            |word: &str| format!("trap '' TERM; echo {word} $$; while :; do sleep 0.1; done");
        let mut service = Service {
            label: format!("dev.ono-sendai.test-{}", std::process::id()),
            arguments: ["/bin/sh", "-c", &script("first")]
                .map(str::to_owned)
                .into(),
            stdout: Some(log.clone()),
            stderr: directory.join("errors"),
            exit_seconds: Some(1),
        };
        let lines = |count: usize| {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                let text = fs::read_to_string(&log).unwrap_or_default();
                if text.lines().count() >= count || Instant::now() > deadline {
                    return text.lines().map(str::to_owned).collect::<Vec<_>>();
                }
                thread::sleep(BOOTOUT_POLL);
            }
        };
        assert!(!service.is_current().unwrap());
        service.install().unwrap();
        assert_eq!(lines(1).len(), 1);
        assert!(service.is_current().unwrap());
        service.restart().unwrap();
        assert_eq!(lines(2).len(), 2);
        service.arguments[2] = script("second");
        assert!(service.is_loaded().unwrap() && !service.is_current().unwrap());
        service.install().unwrap();
        assert!(lines(3)[2].starts_with("second"));
        assert!(service.remove().unwrap());
        assert!(!service.is_loaded().unwrap() && !service.remove().unwrap());
        fs::remove_dir_all(directory).unwrap();
    }
}
