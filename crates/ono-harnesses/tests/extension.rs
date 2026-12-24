//! Runs Pi's extension under Node, which Pi needs as well.
use std::process::Command;

#[test]
fn pi_reports_why_a_run_failed_and_waits_for_nothing() {
    let output = Command::new("node")
        .args(["--test", "tests/extension.test.mjs"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("node 24");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
}
