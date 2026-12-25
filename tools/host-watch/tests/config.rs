use host_watch::config::Config;
use host_watch::rule::Rule;
use std::path::PathBuf;

#[test]
fn only_the_disk_is_told_unless_the_configuration_says_more() {
    let config =
        Config::parse(r#"{"workerUrl":"https://worker.example","projectId":"host.project.0"}"#)
            .unwrap();
    assert_eq!(config.endpoint, "https://worker.example/mcp");
    assert_eq!(config.tell, [Rule::DiskLow, Rule::DiskUrgent]);
    assert_eq!(config.rex, PathBuf::from("rex"));
    assert!(config.token_file.is_absolute());
    let more = r#"{"workerUrl":"http://127.0.0.1:47800/","projectId":"p","tell":["rex","swap-fast"],"projectRoots":["/"]}"#;
    let config = Config::parse(more).unwrap();
    assert_eq!(config.tell, [Rule::Rex, Rule::SwapFast]);
    assert_eq!(config.endpoint, "http://127.0.0.1:47800/mcp");
}

#[test]
fn the_token_is_only_sent_over_https_or_on_this_machine() {
    for url in [
        "http://worker.example",
        "http://localhost.example",
        "http://127.0.0.1.example",
        "https://user@worker.example",
        "https://worker.example/elsewhere",
        "ftp://worker.example",
        "worker.example",
        "https://",
    ] {
        assert!(
            Config::parse(&format!(r#"{{"workerUrl":"{url}","projectId":"p"}}"#)).is_err(),
            "{url}"
        );
    }
}

#[test]
fn a_wrong_configuration_is_refused() {
    for wrong in [
        r#"{"workerUrl":"https://w.example"}"#,
        r#"{"workerUrl":"https://w.example","projectId":""}"#,
        r#"{"workerUrl":"https://w.example","projectId":"a b"}"#,
        r#"{"workerUrl":"https://w.example","projectId":"p","tell":["disk"]}"#,
        r#"{"workerUrl":"https://w.example","projectId":"p","interval":3}"#,
        "",
    ] {
        assert!(Config::parse(wrong).is_err(), "{wrong}");
    }
}
