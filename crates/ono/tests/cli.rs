//! What `ono` does without a daemon.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU32, Ordering},
};

fn ono(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ono"))
        .args(args)
        .env("ONO_STATE", "/nonexistent/ono")
        .env_remove("ONO_SOCKET")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

struct TempEnv {
    root: PathBuf,
    home: PathBuf,
    state: PathBuf,
}

impl TempEnv {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "ono-cli-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let home = root.join("home");
        let state = root.join("state");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&state).unwrap();
        Self { root, home, state }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ono"))
            .args(args)
            .env("HOME", &self.home)
            .env("ONO_STATE", &self.state)
            .env_remove("ONO_SOCKET")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn default_rex_socket(&self) -> PathBuf {
        let default = if cfg!(target_vendor = "apple") {
            "Library/Application Support/rex/server.sock"
        } else {
            ".local/state/rex/server.sock"
        };
        self.home.join(default)
    }
}

impl Drop for TempEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_hook_without_onod_stays_silent_and_only_pi_is_told() {
    for (harness, code) in [("claude", 0), ("codex", 0), ("agy", 0), ("pi", 1)] {
        let output = ono(&["hook", "--harness", harness, "--event", "SessionStart"]);
        assert_eq!(output.status.code(), Some(code), "{harness}");
        assert_eq!(
            (output.stdout, output.stderr),
            (vec![], vec![]),
            "{harness}"
        );
    }
    assert!(ono(&["hook", "--help"]).status.success());
}

#[test]
fn commands_that_need_onod_say_that_it_is_missing() {
    for args in [
        &["ls"][..],
        &["watch"],
        &["open", "some-session"],
        &["settle", "some-session", "--no-tab"],
        &["settle", "some-session", "--read"],
        &["settle", "some-session", "--retry", "--attempt", "a"],
        &["settle", "some-session", "--release", "--no-sudo"],
    ] {
        let output = ono(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains("onod does not answer"), "{args:?}: {error}");
    }
}

#[test]
fn a_settle_needs_one_session_and_one_decision() {
    for args in [
        &["settle"][..],
        &["settle", "s"],
        &["settle", "--read"],
        &["settle", "s", "t", "--read"],
        &["settle", "s", "--read", "--release"],
        &["settle", "s", "--read", "--no-tab"],
        &["settle", "s", "--no-tab", "--attempt", "a"],
        &["settle", "s", "--no-tab", "--no-sudo"],
        &["settle", "s", "--attempt", "a"],
    ] {
        let output = ono(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.starts_with("usage: ono settle"), "{args:?}: {error}");
    }
    // Nothing skips the password, and nothing discards a prompt.
    for (args, unknown) in [
        (&["settle", "s", "--read", "--yes"][..], "--yes"),
        (&["settle", "s", "--drop"], "--drop"),
    ] {
        let output = ono(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains(&format!("unknown option {unknown}")),
            "{error}"
        );
    }
}

/// None of these gets as far as the password, or to the files of this machine.
#[test]
fn a_passkey_that_was_not_copied_whole_is_refused() {
    let env = TempEnv::new();
    for (args, expected) in [
        (&["laptop", "47800:ES256:abc"][..], "Copy the whole line"),
        (&["laptop", "47800:ES256:YWJj:YWJj"], "Copy the whole line"),
        (&["lap top", "47800:ES256:YWJj:YWJj"], "a name is up to 64"),
        (&["laptop"], "usage: ono local allow NAME PASSKEY"),
    ] {
        let output = env.run(&[&["local", "allow"], args].concat());
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(expected), "{args:?}: {error}");
    }
    assert!(!env.state.join("local").exists());
}

#[test]
fn the_default_rex_server_is_refused() {
    let home = std::env::home_dir().unwrap();
    let default = if cfg!(target_vendor = "apple") {
        "Library/Application Support/rex/server.sock"
    } else {
        ".local/state/rex/server.sock"
    };
    let socket = format!("unix://{}", home.join(Path::new(default)).display());
    let output = ono(&["daemon", "run", "--rex", &socket]);
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("default Rex server"), "{error}");
}

#[test]
fn remembered_default_rex_without_opt_in_is_refused() {
    let env = TempEnv::new();
    let socket = env.default_rex_socket();
    let config = serde_json::json!({ "rex": socket });
    fs::write(
        env.state.join("config.json"),
        serde_json::to_vec_pretty(&config).unwrap(),
    )
    .unwrap();

    let output = env.run(&["daemon", "run"]);
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("default Rex server"), "{error}");
}

#[test]
fn conflicting_default_flags_are_refused() {
    let env = TempEnv::new();

    let output = env.run(&[
        "daemon",
        "run",
        "--default-rex",
        "--rex",
        "/tmp/custom.sock",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("not both"), "{error}");

    let output = env.run(&[
        "hooks",
        "install",
        "--harness",
        "claude",
        "--default",
        "--config-dir",
        "/tmp/claude",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("not both"), "{error}");
}

#[test]
fn rejected_daemon_command_leaves_config_unchanged() {
    let env = TempEnv::new();
    let config_path = env.state.join("config.json");

    for args in [
        &["daemon", "run", "--default-rex", "--bogus"][..],
        &["daemon", "run", "--rex", "/tmp/custom.sock", "--bogus"],
    ] {
        let output = env.run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(
            !config_path.exists(),
            "rejected command {args:?} should not create config.json"
        );
    }
}

#[test]
fn hooks_install_default_and_remove_round_trip() {
    let env = TempEnv::new();

    let install = env.run(&["hooks", "install", "--harness", "claude", "--default"]);
    assert!(
        install.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&install.stderr)
    );
    assert!(env.home.join(".claude/settings.json").exists());

    let remove = env.run(&["hooks", "remove", "--harness", "claude"]);
    assert!(
        remove.status.success(),
        "remove failed: {}",
        String::from_utf8_lossy(&remove.stderr)
    );
}
