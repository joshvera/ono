//! Whether the real harnesses heed what onod writes for `ono trust`: an agent in a
//! linked worktree of a trusted repository starts without a question, and one in any
//! other folder still asks.
//!
//! Needs what `first_idle` needs:
//!
//!     cargo test -p ono --test trust_live -- --ignored
mod support;

use ono_harnesses::event::{BusyState, Harness};
use std::{fs, path::Path, process::Command};
use support::{Rig, name};

fn git(folder: &Path, args: &[&str]) {
    let output = Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .arg("-C")
        .arg(folder)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

fn asks_only_where_nobody_trusts_the_repository(harness: Harness) {
    let rig = Rig::start(harness);
    let [trusted, other, linked] =
        ["../trusted", "../other", "../linked"].map(|folder| rig.file(folder));
    for folder in [&trusted, &other] {
        fs::create_dir(folder).unwrap();
        git(folder, &["init", "--quiet"]);
        git(folder, &["commit", "--quiet", "--allow-empty", "-m", "a"]);
    }
    let linked_path = linked.to_str().unwrap();
    git(&trusted, &["worktree", "add", "--quiet", linked_path]);
    rig.ono_ok(&["trust", "add", trusted.to_str().unwrap()]);

    let open = |folder: &Path| {
        let folder = folder.to_str().unwrap();
        rig.ono_ok(&["open", "--harness", name(harness), "--cwd", folder])
    };
    let asking = open(&other);
    rig.wait(&asking, "the question about the folder", || {
        let blocked = rig.session(&asking, |s| s.waiting_for()) == Some(BusyState::Blocked);
        (blocked && rig.screen(&asking).to_lowercase().contains("trust")).then_some(())
    });
    let id = open(&linked);
    rig.until_ready(&id);
    assert!(rig.journal().contains("linked as trusted in "));
    assert!(!rig.journal().contains("other as trusted in "));
}

#[test]
#[ignore = "needs rex, node and claude"]
fn claude_starts_in_a_worktree_of_a_trusted_repository() {
    asks_only_where_nobody_trusts_the_repository(Harness::Claude);
}
#[test]
#[ignore = "needs rex, node and codex"]
fn codex_starts_in_a_worktree_of_a_trusted_repository() {
    asks_only_where_nobody_trusts_the_repository(Harness::Codex);
}
#[test]
#[ignore = "needs rex, node and agy"]
fn agy_starts_in_a_worktree_of_a_trusted_repository() {
    asks_only_where_nobody_trusts_the_repository(Harness::Agy);
}
