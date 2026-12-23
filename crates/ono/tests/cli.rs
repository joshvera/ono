//! What `ono` does without a daemon.
use std::{
    path::Path,
    process::{Command, Output, Stdio},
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
    ] {
        let output = ono(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains("onod does not answer"), "{args:?}: {error}");
    }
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
