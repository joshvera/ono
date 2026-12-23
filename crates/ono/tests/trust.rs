//! `ono trust`, which needs no daemon.
use onod::config::Config;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU32, Ordering},
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "ono-trust-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        for folder in ["a", "b", "state", "home"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        Self(root)
    }

    fn trust(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ono"))
            .arg("trust")
            .args(args)
            .env("ONO_STATE", self.path("state"))
            .env("HOME", self.path("home"))
            .current_dir(&self.0)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.trust(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn error(&self, args: &[&str]) -> String {
        let output = self.trust(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    fn roots(&self) -> Vec<PathBuf> {
        Config::load(&self.path("state")).unwrap().trusted_roots
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn roots_are_real_paths_in_order_and_only_once() {
    let fixture = Fixture::new();
    assert_eq!(fixture.ok(&["list"]), "");
    std::os::unix::fs::symlink(fixture.path("a"), fixture.path("alias")).unwrap();
    fixture.ok(&["add", "b", "alias", "./b/../a"]);
    fixture.ok(&["add", text(&fixture.path("a"))]);
    let (a, b) = (fixture.path("a"), fixture.path("b"));
    assert_eq!(fixture.roots(), [a.clone(), b.clone()]);
    assert_eq!(
        fixture.ok(&["list"]),
        format!("{}\n{}\n", a.display(), b.display())
    );
    fixture.ok(&["remove", "alias"]);
    assert_eq!(fixture.roots(), [b]);
}

#[test]
fn a_root_that_is_gone_can_still_be_removed() {
    let fixture = Fixture::new();
    fixture.ok(&["add", "a", "b"]);
    fs::remove_dir(fixture.path("a")).unwrap();
    fixture.ok(&["remove", "a"]);
    assert_eq!(fixture.roots(), [fixture.path("b")]);
}

#[test]
fn a_command_with_a_bad_path_changes_nothing() {
    let fixture = Fixture::new();
    fixture.ok(&["add", "a"]);
    fs::write(fixture.path("file"), "").unwrap();
    let before = fs::read(fixture.path("state/config.json")).unwrap();
    for (args, expected) in [
        (&["add", "b", "missing"][..], "missing: "),
        (&["add", "b", "file"], "file is not a directory"),
        (&["add"], "usage: ono trust"),
        (&["remove", "a", "b"], "b is not in"),
        (&["remove"], "usage: ono trust"),
        (&["list", "a"], "unexpected argument a"),
        (&["what"], "usage: ono trust"),
        (&[], "usage: ono trust"),
    ] {
        let error = fixture.error(args);
        assert!(error.contains(expected), "{args:?}: {error}");
        let after = fs::read(fixture.path("state/config.json")).unwrap();
        assert_eq!(after, before, "{args:?}");
    }
}
